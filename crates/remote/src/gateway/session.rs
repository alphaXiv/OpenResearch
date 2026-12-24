use std::collections::HashMap;
use std::io::{self, Read};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde::de::{IgnoredAny, MapAccess, Visitor};
use serde::Deserializer as _;
use system::error::{anyhow, Error, Result};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStderr, ChildStdout};
use tokio::sync::mpsc;

use super::{remote_orx_cmd, NeedsUser, SshTarget, REMOTE_ORX_PATH};
use crate::ssh::{Forward, LOGIN_REFUSED};
use system::process::sh_quote;

fn fields(nonce: &str) -> String {
    format!(
        r#"N={nonce}; NL=$(printf '\n_'); NL=${{NL%_}}; field() {{ case $2 in *"$NL"*) printf '%s%s%s\n' "$N" V "$1";; *) printf '%s%s%s=%s\n' "$N" K "$1" "$2";; esac; }}"#
    )
}

pub(super) const LOGIN_PATH_LIMIT: usize = 8192;
const FRAME_LIMIT: usize = 4 * LOGIN_PATH_LIMIT + 1024;

const LOOP: &str = concat!(
    r#"exec 3>&1; run() { (eval "${l#R }") </dev/null 3>&-; s=$?; printf '%s%s\n' "$N" D; }; "#,
    r#"last() { tail -c 4096; }; last </dev/null >/dev/null 2>&1 || "#,
    r#"last() ( LC_ALL=C; a=; b=; while IFS= read -r x; do "#,
    r#"[ ${#x} -le 2048 ] || x=$(printf %.2048s "$x"); b=$b$x$NL; "#,
    r#"[ ${#b} -le 2048 ] || { a=$b; b=; }; done; printf %s "$a$b" ); "#,
    r#"printf '%s%s\n' "$N" R; r=0; "#,
    r#"while IFS= read -r l; do case $l in '') continue;; Q) exit 0;; "#,
    r#"X\ *) exec 3>&-; eval "${l#X }"; exit 127;; "#,
    r#"R\ *) r=$((r+1)); printf '%s%s%s\n' "$N" B "$r"; "#,
    r#"( run; printf '\n%s%s%s\n' "$N" E "$s" >&2 ) 2>&1 >&3 | last; "#,
    r#"printf '%s%s%s\n' "$N" F "$r";; *) exit 126;; esac; done; exit 0"#,
);

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Record {
    Login,
    Settings,
    Probe,
    Status,
    Ensure,
    Restart,
    SettingsWrite,
    SettingsCreate,
    Uname,
    Install,
    Canary,
    Desktop,
    Stop,
}

impl Record {
    fn step(self) -> &'static str {
        match self {
            Self::Login => "resolving paths",
            Self::Settings => "reading settings",
            Self::Probe => "checking the installed version",
            Self::Status => "checking the running host",
            Self::Ensure => "starting the host",
            Self::Restart => "restarting the host",
            Self::SettingsWrite | Self::SettingsCreate => "saving settings",
            Self::Uname => "checking the platform",
            Self::Install | Self::Canary => "installing OpenResearch",
            Self::Desktop => "updating the desktop app",
            Self::Stop => "stopping the host",
        }
    }

    fn keys(self) -> &'static [&'static str] {
        match self {
            Self::Login => &[
                "user",
                "cargo",
                "data",
                "cache",
                "config",
                "candidate",
                "path",
            ],
            Self::Probe => &[
                "path",
                "version",
                "build",
                "protocol",
                "rejected",
                "not_owned",
                "writable_bin",
                "writable_dir",
            ],
            Self::SettingsWrite => &["python"],
            Self::SettingsCreate => &["exists"],
            Self::Uname => &["uname"],
            Self::Install => &["install"],
            Self::Canary => &["canary"],
            _ => &[],
        }
    }
}

#[derive(Default)]
pub(super) struct Reply {
    pub fields: HashMap<String, String>,
    pub stdout: String,
    pub stderr: String,
    pub status: u16,
}

#[derive(Default)]
pub(super) struct Settings {
    pub paths: HashMap<String, serde_json::Value>,
    pub empty: bool,
}

struct SettingsReader {
    chunks: mpsc::Receiver<Vec<u8>>,
    current: io::Cursor<Vec<u8>>,
}

impl Read for SettingsReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.current.position() == self.current.get_ref().len() as u64 {
            let Some(chunk) = self.chunks.blocking_recv() else {
                return Ok(0);
            };
            self.current = io::Cursor::new(chunk);
        }
        Read::read(&mut self.current, buf)
    }
}

struct PathsOnly;

impl<'de> Visitor<'de> for PathsOnly {
    type Value = Settings;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a settings object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Settings, A::Error> {
        let mut settings = Settings {
            empty: true,
            ..Settings::default()
        };
        while let Some(key) = map.next_key::<String>()? {
            settings.empty = false;
            if matches!(key.as_str(), "dataDir" | "cacheDir" | "orxBinaryPath") {
                settings.paths.insert(key, map.next_value()?);
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(settings)
    }
}

const HOST_KEY_REFUSED: &str = "Host key verification failed";
const HOST_KEY_CHANGED: &str = "@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @";
const TOO_MANY_TRIES: &str = "Too many authentication failures";
const SSH_REFUSALS: &[&str] = &[
    LOGIN_REFUSED,
    HOST_KEY_REFUSED,
    HOST_KEY_CHANGED,
    "No matching host key",
    "no matching host key",
    TOO_MANY_TRIES,
];

#[derive(Debug)]
pub(super) struct Refused {
    pub needs_user: Option<NeedsUser>,
    message: String,
}

impl Refused {
    pub fn new(message: String) -> Self {
        let needs_user = if message.contains(HOST_KEY_CHANGED) {
            Some(NeedsUser::HostKeyChanged)
        } else if message.contains(HOST_KEY_REFUSED)
            || message.contains(LOGIN_REFUSED) && crate::ssh::mux_supported()
        {
            Some(NeedsUser::SignIn)
        } else {
            None
        };
        Self {
            needs_user,
            message,
        }
    }

    fn is_login(&self) -> bool {
        self.message.contains(LOGIN_REFUSED) || self.message.contains(TOO_MANY_TRIES)
    }
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Refused {}

#[derive(Debug)]
pub(super) struct LinkFailure(String);

impl std::fmt::Display for LinkFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LinkFailure {}

const TAIL_LIMIT: usize = 16384;

#[derive(Default)]
struct Diagnostics {
    tail: Vec<u8>,
    refusal: Option<String>,
}

impl Diagnostics {
    async fn drain(mut pipe: ChildStderr, attached: Arc<AtomicBool>) -> io::Result<Self> {
        let mut log = Self::default();
        let mut chunk = [0; 8192];
        loop {
            let n = pipe.read(&mut chunk).await?;
            if n == 0 {
                return Ok(log);
            }
            if attached.load(Ordering::Relaxed) {
                eprint!("{}", String::from_utf8_lossy(&chunk[..n]));
                continue;
            }
            log.add(&chunk[..n]);
        }
    }

    fn add(&mut self, bytes: &[u8]) {
        let line = self
            .tail
            .iter()
            .rposition(|&b| b == b'\n')
            .map_or(0, |at| at + 1);
        self.tail.extend_from_slice(bytes);

        let changed = |refusal: &String| refusal.contains(HOST_KEY_CHANGED);
        for line in String::from_utf8_lossy(&self.tail[line..]).split(['\n', '\r']) {
            let refused = SSH_REFUSALS.iter().any(|refusal| line.contains(refusal));
            if refused && !self.refusal.as_ref().is_some_and(changed) {
                self.refusal = Some(line.to_owned());
            }
        }

        self.tail
            .drain(..self.tail.len().saturating_sub(TAIL_LIMIT));
    }

    fn detail(&self, nonce: &str) -> String {
        let mut raw = self.tail.as_slice();
        if raw.len() > 4096 {
            raw = &raw[raw.len() - 4096..];
            if let Some(index) = raw
                .iter()
                .position(|&b| b == b'\n')
                .filter(|&i| i + 1 < raw.len())
            {
                raw = &raw[index + 1..];
            }
        }
        let text = detail(raw, nonce);
        match &self.refusal {
            Some(refusal) if text.contains(refusal.trim()) => text,
            Some(refusal) if refusal.contains(HOST_KEY_CHANGED) => {
                format!("{}\n{text}", refusal.trim())
            }
            Some(refusal) => refusal.clone(),
            None => text,
        }
    }
}

fn detail(raw: &[u8], nonce: &str) -> String {
    String::from_utf8_lossy(raw)
        .lines()
        .filter(|line| !line.contains(nonce))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_owned()
}

#[cfg(unix)]
struct ProxyLog(std::path::PathBuf);

#[cfg(unix)]
impl ProxyLog {
    fn tail(&self) -> io::Result<Vec<u8>> {
        use std::io::Seek as _;

        let mut file = match std::fs::File::open(&self.0) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            opened => opened?,
        };
        let limit = TAIL_LIMIT as u64;
        let skipped = file.metadata()?.len().saturating_sub(limit);
        file.seek(io::SeekFrom::Start(skipped))?;

        let mut said = Vec::new();
        file.take(limit).read_to_end(&mut said)?;
        if !said.ends_with(b"\n") {
            said.push(b'\n');
        }
        Ok(said)
    }
}

#[cfg(unix)]
impl Drop for ProxyLog {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

pub(super) struct Session {
    child: Child,
    stdout: ChildStdout,
    nonce: String,
    dest: String,
    pub host: String,
    pub login_path: Option<String>,
    pending: Vec<u8>,
    number: u32,
    diagnostics: tokio::task::JoinHandle<io::Result<Diagnostics>>,
    #[cfg(unix)]
    proxy_log: ProxyLog,
    attached: Arc<AtomicBool>,
    ready: bool,
}

impl Session {
    pub async fn open(
        target: &SshTarget,
        host: &str,
        forward: Option<Forward<'_>>,
        deadline: Duration,
    ) -> Result<Self> {
        let nonce = uuid::Uuid::new_v4().simple().to_string();
        let cmd = remote_orx_cmd(&format!("{}; {LOOP}", fields(&nonce)));
        let (key, args) = crate::ssh::session_args(target, host, forward, &cmd)
            .await
            .map_err(|error| {
                if error.is::<system::settings::Unreadable>() {
                    error
                } else {
                    Error::new(LinkFailure(error.to_string()))
                }
            })?;
        if key.is_empty() {
            return Self::start(target, host, nonce, &args, deadline).await;
        }

        let with_key = [key.as_slice(), &args].concat();
        let first = match Self::start(target, host, nonce.clone(), &with_key, deadline).await {
            Err(error) => error,
            Ok(session) => {
                if !crate::ssh::login_args(target, host)?.is_empty() {
                    return Ok(session);
                }
                drop(session);
                crate::ssh::stop_own_login(target).await?;
                return Self::start(target, host, nonce, &args, deadline).await;
            }
        };
        let Some(refused) = first
            .downcast_ref::<Refused>()
            .filter(|refused| refused.is_login())
        else {
            return Err(first);
        };
        eprintln!(
            "orx: the login to {host} with the key was refused; logging in without it: {refused}"
        );

        let second = Self::start(target, host, nonce, &args, deadline).await;
        let again = second
            .as_ref()
            .err()
            .and_then(|error| error.downcast_ref::<Refused>());
        if refused.needs_user == Some(NeedsUser::SignIn)
            && again.is_some_and(|refused| refused.is_login() && refused.needs_user.is_none())
        {
            return Err(first);
        }
        second
    }

    async fn start(
        target: &SshTarget,
        host: &str,
        nonce: String,
        args: &[String],
        deadline: Duration,
    ) -> Result<Self> {
        let mut command = system::process::tokio_command("ssh");
        command
            .env("ORX_SSH_PROBE", "1")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        let proxy_log = ProxyLog(system::paths::ssh_control_dir().join(format!("{nonce}.log")));
        #[cfg(unix)]
        command.envs(crate::ssh::shell::environment(&proxy_log.0)?);
        let mut child = command
            .spawn()
            .map_err(|error| super::ssh_spawn_error(error, "remote access"))?;
        let attached = Arc::new(AtomicBool::new(false));
        let diagnostics = tokio::spawn(Diagnostics::drain(
            child.stderr.take().unwrap(),
            attached.clone(),
        ));
        let mut session = Self {
            stdout: child.stdout.take().unwrap(),
            child,
            nonce,
            host: host.to_owned(),
            dest: target.dest.clone(),
            pending: Vec::with_capacity(8192),
            number: 0,
            login_path: None,
            diagnostics,
            #[cfg(unix)]
            proxy_log,
            attached,
            ready: false,
        };
        let step = "opening the connection";
        let banner = async {
            session.write(b"\n", step).await?;
            session.frame(step, None, None).await
        };
        let Ok(banner) = tokio::time::timeout(system::clock::paced(deadline), banner).await else {
            let detail = format!("Timed out waiting for '{host}' to start the remote shell.");
            return Err(Error::new(LinkFailure(session.failure(Some(255), &detail))));
        };
        if banner? != "R" {
            return Err(session.invalid(step));
        }
        session.ready = true;
        Ok(session)
    }

    pub fn login(&self, cmd: &str) -> String {
        let body = format!(
            r#"set +evx; {}; export PATH="{REMOTE_ORX_PATH}:$PATH"; {cmd}"#,
            fields(&self.nonce)
        );
        let inner = format!("exec /bin/sh -c {}", sh_quote(&body));
        format!(r#"exec "${{SHELL:-/bin/sh}}" -ilc {}"#, sh_quote(&inner))
    }

    pub fn failure(&self, code: Option<i32>, detail: &str) -> String {
        let exit = code
            .map(|code| format!(" (exit {code})"))
            .unwrap_or_default();
        let detail = if detail.is_empty() {
            "no stderr"
        } else {
            detail
        };
        format!("ssh {} failed{exit}: {detail}", self.dest)
    }

    fn invalid(&mut self, step: &str) -> Error {
        let window = &self.pending[..self.pending.len().min(512)];
        eprintln!(
            "orx: unreadable reply from {} while {step}: {}",
            self.host,
            window.escape_ascii()
        );
        if let Err(error) = self.child.start_kill() {
            eprintln!("orx: could not stop ssh to {}: {error}", self.dest);
        }
        anyhow!(
            "Couldn't read the reply from '{}' while {step}. Reconnect to try again.",
            self.host
        )
    }

    async fn exited(&mut self) -> Result<()> {
        let status = self.child.wait().await?;
        let mut log = (&mut self.diagnostics).await??;
        if status.success() {
            return Ok(());
        }

        if self.ready {
            log.refusal = None;
        }
        #[cfg(unix)]
        if !self.ready {
            use system::error::Context as _;

            let own = std::mem::take(&mut log.tail);
            let said = self.proxy_log.tail().with_context(|| {
                format!(
                    "Couldn't read what ssh said about '{}' in {}",
                    self.host,
                    self.proxy_log.0.display()
                )
            })?;
            log.add(&said);
            log.add(&own);
        }
        let message = self.failure(status.code(), &log.detail(&self.nonce));
        if status.code() != Some(255) {
            return Err(anyhow!(message));
        }
        Err(match log.refusal {
            Some(_) => Error::new(Refused::new(message)),
            None => Error::new(LinkFailure(message)),
        })
    }

    async fn closed(&mut self, step: &str) -> Error {
        match self.exited().await {
            Ok(()) => self.invalid(step),
            Err(error) => error,
        }
    }

    async fn write(&mut self, bytes: &[u8], step: &str) -> Result<()> {
        if self
            .child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(bytes)
            .await
            .is_err()
        {
            return Err(self.closed(step).await);
        }
        Ok(())
    }

    async fn more(&mut self, step: &str) -> Result<()> {
        if self.stdout.read_buf(&mut self.pending).await? == 0 {
            return Err(self.closed(step).await);
        }
        Ok(())
    }

    async fn frame(
        &mut self,
        step: &str,
        mut retain: Option<(&mut Vec<u8>, usize)>,
        stream: Option<&mpsc::Sender<Vec<u8>>>,
    ) -> Result<String> {
        loop {
            let nonce = self.nonce.as_bytes();
            let mut i = 0;
            while i < self.pending.len() {
                let rest = &self.pending[i..];
                if rest.len() <= nonce.len() && nonce.starts_with(rest) {
                    break;
                }
                if rest.starts_with(nonce) && rest[nonce.len()].is_ascii_uppercase() {
                    break;
                }
                i += 1;
            }
            if i != 0 {
                if let Some((buf, limit)) = &mut retain {
                    if buf.len() + i > *limit {
                        return Err(self.invalid(step));
                    }
                    buf.extend_from_slice(&self.pending[..i]);
                }
                if let Some(tx) = stream {
                    let _ = tx.send(self.pending[..i].to_vec()).await;
                }
                self.pending.drain(..i);
            }
            if self.pending.len() > nonce.len() {
                break;
            }
            self.more(step).await?;
        }
        let start = self.nonce.len();
        loop {
            let body = &self.pending[start..];
            if let Some(n) = body.iter().position(|&b| b == b'\n') {
                let bytes = &body[..n];
                if n > FRAME_LIMIT || bytes.windows(start).any(|w| w == self.nonce.as_bytes()) {
                    return Err(self.invalid(step));
                }
                let line = String::from_utf8_lossy(bytes).into_owned();
                self.pending.drain(..start + n + 1);
                return Ok(line);
            }
            if body.len() > FRAME_LIMIT {
                return Err(self.invalid(step));
            }
            self.more(step).await?;
        }
    }

    async fn validate(&mut self, step: &str, cmd: &str) -> Result<()> {
        if self.pending.windows(self.nonce.len() + 1).any(|w| {
            w.starts_with(self.nonce.as_bytes()) && w[self.nonce.len()].is_ascii_uppercase()
        }) {
            return Err(self.invalid(step));
        }
        if cmd.len() > 65536
            || cmd.contains(['\r', '\n', '\0'])
            || cmd.match_indices(&self.nonce).any(|(at, _)| {
                cmd.as_bytes()
                    .get(at + self.nonce.len())
                    .is_some_and(u8::is_ascii_uppercase)
            })
        {
            eprintln!("orx: invalid remote command while {step}");
            self.quit().await?;
            return Err(anyhow!(
                "Couldn't build the command for '{}'. Reconnect to try again.",
                self.host
            ));
        }
        Ok(())
    }

    pub async fn quit(&mut self) -> Result<()> {
        self.write(b"Q\n", "closing the connection").await?;
        self.exited().await
    }

    pub async fn attach(mut self, cmd: &str, token: &str) -> Result<(Child, ChildStdout)> {
        let step = "attaching";
        self.validate(step, cmd).await?;
        self.attached.store(true, Ordering::Relaxed);
        self.write(format!("X {cmd}\n{token}\n").as_bytes(), step)
            .await?;
        Ok((self.child, self.stdout))
    }

    pub async fn run(&mut self, kind: Record, cmd: &str) -> Result<Reply> {
        self.validate(kind.step(), cmd).await?;
        self.write(format!("R {cmd}\n").as_bytes(), kind.step())
            .await?;
        self.reply(kind, None).await
    }

    pub async fn settings(
        &mut self,
        path: &str,
        probe: Option<&str>,
    ) -> Result<(Settings, Option<Reply>)> {
        let step = Record::Settings.step();
        let file = sh_quote(path);
        let cmd = format!("if [ -f {file} ]; then cat {file}; else printf '{{}}'; fi");
        self.validate(step, &cmd).await?;
        let mut batch = format!("R {cmd}\n");
        if let Some(cmd) = probe {
            self.validate(Record::Probe.step(), cmd).await?;
            batch.push_str(&format!("R {cmd}\n"));
        }
        self.write(batch.as_bytes(), step).await?;
        let (tx, chunks) = mpsc::channel(4);
        let parse = tokio::task::spawn_blocking(move || {
            let reader = SettingsReader {
                chunks,
                current: io::Cursor::default(),
            };
            let mut de = serde_json::Deserializer::from_reader(io::BufReader::new(reader));
            let settings = (&mut de).deserialize_map(PathsOnly)?;
            de.end()?;
            Ok::<_, serde_json::Error>(settings)
        });
        self.reply(Record::Settings, Some(tx)).await.map_err(|e| {
            anyhow!(
                "Could not read OpenResearch settings on '{}': {e}",
                self.host
            )
        })?;
        let settings = parse
            .await?
            .map_err(|e| anyhow!("OpenResearch settings on '{}' are invalid: {e}", self.host))?;
        let candidate = if probe.is_some() {
            Some(self.reply(Record::Probe, None).await?)
        } else {
            None
        };
        Ok((settings, candidate))
    }

    async fn reply(
        &mut self,
        kind: Record,
        stream: Option<mpsc::Sender<Vec<u8>>>,
    ) -> Result<Reply> {
        let step = kind.step();
        self.number += 1;
        if self.frame(step, None, None).await? != format!("B{}", self.number) {
            return Err(self.invalid(step));
        }
        let mut reply = Reply::default();
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        loop {
            let keep = kind.keys().is_empty() && stream.is_none();
            let line = self
                .frame(
                    step,
                    keep.then_some((&mut stdout, 256 * 1024)),
                    stream.as_ref(),
                )
                .await?;
            if line == "D" {
                break;
            }
            let (key, value) = match line.split_at(1) {
                ("K", pair) => pair.split_once('=').ok_or_else(|| self.invalid(step))?,
                ("V", key) => (key, "\n"),
                _ => return Err(self.invalid(step)),
            };
            let login_path = kind == Record::Login && key == "path";
            if !kind.keys().contains(&key)
                || value.len() > 4096 && !login_path
                || reply.fields.contains_key(key)
            {
                return Err(self.invalid(step));
            }
            if !login_path && value.bytes().any(|b| b.is_ascii_control()) {
                if kind != Record::Login {
                    return Err(self.invalid(step));
                }
                let variable = match key {
                    "cargo" => "CARGO_HOME",
                    "data" => "ORX_DATA_DIR",
                    "cache" => "ORX_CACHE_DIR",
                    "config" => "XDG_CONFIG_HOME",
                    _ => "PATH",
                };
                return Err(anyhow!("The login shell on '{}' reported a {key} with a line break or control character. Check {variable} in its shell profile, then reconnect.", self.host));
            }
            reply.fields.insert(key.to_owned(), value.to_owned());
        }
        drop(stream);
        let end = self.frame(step, Some((&mut stderr, 8192)), None).await?;
        let Some(code) = end
            .strip_prefix('E')
            .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|s| s.parse::<u16>().ok())
        else {
            return Err(self.invalid(step));
        };
        if stderr.pop() != Some(b'\n')
            || self.frame(step, None, None).await? != format!("F{}", self.number)
        {
            return Err(self.invalid(step));
        }
        reply.status = code;
        reply.stdout = String::from_utf8_lossy(&stdout).into_owned();
        reply.stderr = detail(&stderr, &self.nonce);
        if code != 0 && !matches!(kind, Record::Status | Record::Ensure) {
            return Err(anyhow!(self.failure(Some(code.into()), &reply.stderr)));
        }
        Ok(reply)
    }
}
