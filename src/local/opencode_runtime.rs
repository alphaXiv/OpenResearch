use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use base64::Engine;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};

use crate::error::{anyhow, Result};
use crate::keep::{self, KeptHandle};
use crate::local::native_store::opencode_database::DatabaseLease;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ResolvedBinary {
    pub path: PathBuf,
    pub version: String,
    modified: std::time::SystemTime,
    size: u64,
}

impl ResolvedBinary {
    pub fn check_unchanged(&self) -> Result<()> {
        let metadata = std::fs::metadata(&self.path)?;
        if metadata.modified()? != self.modified || metadata.len() != self.size {
            return Err(anyhow!(
                "OpenCode changed during startup. Retry with the newly installed version."
            ));
        }
        Ok(())
    }
}

pub(crate) struct ProbeEnvironment(crate::local::git::TemporaryDirectory);

impl ProbeEnvironment {
    pub fn new() -> Result<Self> {
        Ok(Self(crate::local::git::TemporaryDirectory::new(
            "orx-opencode-probe",
        )?))
    }

    pub fn configure(&self, cmd: &mut Command) {
        for (key, dir) in [
            ("HOME", "home"),
            ("USERPROFILE", "home"),
            ("XDG_DATA_HOME", "data"),
            ("XDG_CONFIG_HOME", "config"),
            ("XDG_STATE_HOME", "state"),
            ("XDG_CACHE_HOME", "cache"),
            ("OPENCODE_CONFIG_DIR", "config/opencode"),
        ] {
            cmd.env(key, self.0.path().join(dir));
        }
        cmd.current_dir(self.0.path())
            .env("OPENCODE_DB", ":memory:")
            .env_remove("OPENCODE_CONFIG")
            .env_remove("OPENCODE_CONFIG_CONTENT")
            .env("OPENCODE_DISABLE_PROJECT_CONFIG", "1")
            .env("OPENCODE_CONFIG_PROJECT_DISABLE", "1")
            .env("OPENCODE_DISABLE_AUTOUPDATE", "1")
            .env("OPENCODE_DISABLE_MODELS_FETCH", "1")
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .kill_on_drop(true);
    }
}

/// The user's opencode, unless orx's own copy is newer. Only OpenCode 2 resolves,
/// so a user's 1.x is stood in for by orx's copy.
pub(crate) async fn resolve_binary() -> Result<ResolvedBinary> {
    let user = user_binary().await;
    let Some((path, version)) = crate::local::harness::managed::installed("opencode") else {
        return user;
    };
    let current = user.as_ref().is_ok_and(|binary| {
        crate::local::harness::managed::parse(&binary.version).is_some_and(|own| own >= version)
    });
    if current {
        return user;
    }
    match resolve_binary_at(path).await {
        Ok(binary) => Ok(binary),
        Err(error) => user.or(Err(error)),
    }
}

/// First opencode that resolves, in discovery order. The `--version` probes run
/// in parallel (a cold node start can take seconds); only the pick stays
/// discovery-ordered.
pub(crate) async fn user_binary() -> Result<ResolvedBinary> {
    let candidates = super::opencode_candidates();
    let results = futures::future::join_all(candidates.into_iter().map(resolve_binary_at)).await;
    let mut first_error = None;
    for result in results {
        match result {
            Ok(binary) => return Ok(binary),
            Err(error) => {
                first_error.get_or_insert(error);
            }
        }
    }
    Err(first_error.unwrap_or_else(super::not_found))
}

pub(crate) async fn resolve_binary_at(path: PathBuf) -> Result<ResolvedBinary> {
    let path = crate::paths::canonicalize(path)?;
    // The installer's layout pins the matching plugin release in
    // `<install>/package.json` next to `bin/` — when that pin is at least as
    // fresh as the binary it stands in for the multi-second `--version`
    // child (one costs ~4s on Windows).
    if let Some(binary) = resolve_binary_from_pin(&path) {
        return Ok(binary);
    }
    let metadata = std::fs::metadata(&path)?;
    let probe = ProbeEnvironment::new()?;
    let mut cmd = crate::process::tokio_command(&path);
    crate::local::chat::prepare_env(&mut cmd);
    probe.configure(&mut cmd);
    cmd.arg("--version");
    let output = crate::local::harness::detect_spawn_output_timed(cmd, Duration::from_secs(15))
        .await
        .ok_or_else(|| anyhow!("OpenCode version check timed out"))??;
    if !output.status.success() {
        return Err(anyhow!(
            "OpenCode version check failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let version = String::from_utf8_lossy(&output.stdout).trim().to_string();
    ensure_supported(&version)?;
    let binary = ResolvedBinary {
        path,
        version,
        modified: metadata.modified()?,
        size: metadata.len(),
    };
    binary.check_unchanged()?;
    Ok(binary)
}

/// The opencode version pinned by the installer's own layout:
/// `<install>/{package.json,bin/opencode.exe}` carries
/// `dependencies."@opencode-ai/plugin"` written at install/upgrade time.
/// A binary whose mtime sits outside the manifest's install burst was
/// replaced without the pin following — distrust it and let the caller spawn
/// `--version` instead. Any other layout returns `None` the same way.
fn resolve_binary_from_pin(path: &Path) -> Option<ResolvedBinary> {
    let install = path.parent()?.parent()?;
    if !install
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.to_ascii_lowercase().contains("opencode"))
    {
        return None;
    }
    let metadata = std::fs::metadata(path).ok()?;
    let pin_path = install.join("package.json");
    let pin_modified = std::fs::metadata(&pin_path).ok()?.modified().ok()?;
    // The installer writes the manifest then extracts the binary, so a fresh
    // install legitimately has the binary a few seconds newer; a *replaced*
    // binary differs by days, and a manifest newer than the binary describes
    // a different install. Five minutes separates the two, either direction.
    let gap = match metadata.modified().ok()?.duration_since(pin_modified) {
        Ok(gap) => gap,
        Err(earlier) => earlier.duration(),
    };
    if gap > Duration::from_secs(300) {
        return None;
    }
    let pkg: serde_json::Value = serde_json::from_slice(&std::fs::read(pin_path).ok()?).ok()?;
    let deps = &pkg["dependencies"];
    let version = deps["@opencode-ai/plugin"]
        .as_str()
        .or_else(|| deps["opencode-ai"].as_str())?
        .trim_start_matches(['^', '~', 'v'])
        .to_string();
    ensure_supported(&version).ok()?;
    Some(ResolvedBinary {
        path: path.to_path_buf(),
        version,
        modified: metadata.modified().ok()?,
        size: metadata.len(),
    })
}

fn ensure_supported(version: &str) -> Result<()> {
    let semver = version
        .split_whitespace()
        .find_map(|part| semver::Version::parse(part.trim_start_matches('v')).ok())
        .ok_or_else(|| anyhow!("Unrecognized OpenCode version: {version}"))?;
    if semver.major != 2 {
        return Err(anyhow!(
            "OpenCode {version} is unsupported. Use Update on OpenCode in Settings to install OpenCode 2."
        ));
    }
    Ok(())
}

#[derive(Clone)]
pub(crate) struct AgentEndpoint {
    pub base_url: String,
    pub client: reqwest::Client,
    pub legacy_v2_api: bool,
}

impl AgentEndpoint {
    /// Whether the server answers as OpenCode 2; on a busy machine each request may take seconds, up to `deadline`.
    pub(crate) async fn check_health(&mut self, deadline: tokio::time::Instant) -> Result<bool> {
        // The readiness route moved: /api/health (<=2.0.3) -> /api/status
        // (2.0.4-2.0.5) -> /api/info (2.0.6+). Unknown routes can serve SPA
        // HTML with a 200, so require JSON `version`; /api/health answering
        // marks the pre-2.0.4 layout (export/generate off /api/experimental).
        for path in ["/api/info", "/api/status", "/api/health"] {
            let response = self.get(path, deadline).send().await?;
            if response.status() == reqwest::StatusCode::NOT_FOUND {
                continue;
            }
            if !response.status().is_success() {
                return Ok(false);
            }
            let Ok(body) = response.json::<serde_json::Value>().await else {
                continue;
            };
            if body["version"].is_string() {
                self.legacy_v2_api = path == "/api/health";
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether OpenCode's plugins have activated. Until then its integration list lacks the sign-ins plugins add,
    /// such as GitHub Copilot's, and shows generic API keys instead. A version with no plugin list counts as active.
    /// The first request boots the server's location, which takes seconds on a busy machine, so only `deadline`
    /// bounds the wait; no answer by then counts as not yet active.
    pub async fn plugins_active(&self, deadline: tokio::time::Instant) -> Result<bool> {
        let answer = async {
            let response = self.get("/api/plugin", deadline).send().await?;
            let status = response.status();
            if status == reqwest::StatusCode::NOT_FOUND {
                return Ok(true);
            }
            if status == reqwest::StatusCode::SERVICE_UNAVAILABLE {
                return Ok(false);
            }
            let body: serde_json::Value = response.error_for_status()?.json().await?;
            Ok::<_, reqwest::Error>(
                body["data"]
                    .as_array()
                    .is_some_and(|plugins| !plugins.is_empty()),
            )
        }
        .await;
        match answer {
            Err(error) if error.is_timeout() => Ok(false),
            answer => Ok(answer?),
        }
    }

    fn get(&self, path: &str, deadline: tokio::time::Instant) -> reqwest::RequestBuilder {
        self.client
            .get(format!("{}{path}", self.base_url))
            .timeout(deadline.saturating_duration_since(tokio::time::Instant::now()))
    }

    pub fn v2_export_path(&self, session: &str) -> String {
        let prefix = if self.legacy_v2_api {
            "/api"
        } else {
            "/api/experimental"
        };
        format!("{prefix}/session/{session}/export")
    }

    pub fn v2_generate_path(&self) -> &'static str {
        if self.legacy_v2_api {
            "/api/generate"
        } else {
            "/api/experimental/generate"
        }
    }

    pub fn port(&self) -> Result<u16> {
        reqwest::Url::parse(&self.base_url)?
            .port()
            .ok_or_else(|| anyhow!("OpenCode readiness URL has no port"))
    }
}

const TERMINATION_TIMEOUT: Duration = Duration::from_secs(2);

/// Owns a spawned `opencode serve` process and its process group. Stopping or
/// dropping it kills the process group and any MCP/tool children it started.
pub(crate) struct ServerChild {
    child: Child,
    id: Option<u32>,
}

impl ServerChild {
    pub(crate) fn new(child: Child) -> Self {
        let id = child.id();
        Self { child, id }
    }

    pub(crate) fn id(&self) -> Option<u32> {
        self.id
    }

    /// Polls the server. Once its exit is observed, the surviving process group
    /// is killed immediately and the saved PID is forgotten: after reaping, the
    /// kernel may hand that PID to an unrelated process, so it must never be
    /// signalled later.
    pub(crate) fn try_wait(&mut self) -> std::io::Result<Option<std::process::ExitStatus>> {
        let status = self.child.try_wait()?;
        if status.is_some() {
            crate::local::chat::kill_shell_group(self.id.take());
        }
        Ok(status)
    }

    pub(crate) async fn kill(&mut self) -> std::io::Result<()> {
        if self.try_wait()?.is_none() {
            // Not yet reaped, so the PID still belongs to our server.
            crate::local::chat::kill_agent_tree(self.id.take()).await;
            if let Err(error) = self.child.start_kill() {
                if self.child.try_wait()?.is_none() {
                    return Err(error);
                }
            }
            match tokio::time::timeout(TERMINATION_TIMEOUT, self.child.wait()).await {
                Ok(result) => {
                    result?;
                }
                Err(_) => {
                    let error = std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "timed out reaping OpenCode server",
                    );
                    eprintln!("orx up: {error}");
                    return Err(error);
                }
            }
        }
        Ok(())
    }
}

impl Drop for ServerChild {
    fn drop(&mut self) {
        crate::local::chat::kill_shell_group(self.id.take());
    }
}

/// Sets up `cmd` as an `opencode serve` that reports its port on stdout and takes the returned
/// password.
fn serve_command(cmd: &mut Command) -> String {
    let password = uuid::Uuid::new_v4().to_string();
    cmd.env("OPENCODE_DISABLE_AUTOUPDATE", "1")
        .arg("serve")
        .args(["--stdio", "--port", "0"])
        .env("OPENCODE_PASSWORD", &password);
    password
}

/// A client for one server, carrying its password.
pub(crate) fn server_client(password: &str) -> Result<reqwest::Client> {
    let auth = base64::engine::general_purpose::STANDARD.encode(format!("opencode:{password}"));
    let mut value = reqwest::header::HeaderValue::from_str(&format!("Basic {auth}"))?;
    value.set_sensitive(true);
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(reqwest::header::AUTHORIZATION, value);
    Ok(crate::net::loopback_client()
        .default_headers(headers)
        .build()?)
}

/// Waits for a started server to answer: its first stdout line names its URL, then it must pass
/// a health check before `exited` reports it gone.
async fn await_ready(
    password: &str,
    first_line: impl std::future::Future<Output = Result<Option<String>>>,
    mut exited: impl FnMut() -> Result<Option<String>>,
) -> Result<AgentEndpoint> {
    let first = tokio::time::timeout(super::HEALTH_TIMEOUT, first_line)
        .await??
        .ok_or_else(|| anyhow!("OpenCode exited before reporting readiness"))?;
    let ready: serde_json::Value = serde_json::from_str(&first)?;
    let url = ready["url"]
        .as_str()
        .ok_or_else(|| anyhow!("Invalid OpenCode readiness response"))?
        .to_string();
    let parsed = reqwest::Url::parse(&url)?;
    if parsed.scheme() != "http"
        || !matches!(parsed.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))
    {
        return Err(anyhow!("OpenCode returned a non-loopback server URL"));
    }
    let mut endpoint = AgentEndpoint {
        base_url: url.trim_end_matches('/').to_string(),
        client: server_client(password)?,
        legacy_v2_api: false,
    };
    let deadline = tokio::time::Instant::now() + super::HEALTH_TIMEOUT;
    loop {
        if let Some(status) = exited()? {
            return Err(anyhow!("OpenCode exited during startup ({status})"));
        }
        if endpoint.check_health(deadline).await.unwrap_or(false) {
            return Ok(endpoint);
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(anyhow!(
                "OpenCode health check timed out; see {}",
                super::agent_log_path().display()
            ));
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// Starts a short-lived server orx's own process holds: discovery, generation, migration and
/// sign-in, none of which outlive this server.
pub(crate) async fn start_server(
    binary: &ResolvedBinary,
    mut cmd: Command,
) -> Result<(ServerChild, AgentEndpoint)> {
    if let Some(parent) = super::agent_log_path().parent() {
        std::fs::create_dir_all(parent)?;
    }
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(super::agent_log_path())?;
    let password = serve_command(&mut cmd);
    cmd.kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::from(log));
    #[cfg(unix)]
    cmd.process_group(0);
    #[cfg(target_os = "linux")]
    {
        // SAFETY: getpid takes no arguments, cannot fail and touches no memory.
        let parent_pid = unsafe { libc::getpid() };
        // SAFETY: async-signal-safe syscalls after fork; terminates the server if orx dies abruptly.
        unsafe {
            cmd.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::getppid() != parent_pid {
                    libc::raise(libc::SIGTERM);
                }
                Ok(())
            });
        }
    }
    binary.check_unchanged()?;
    let mut child = ServerChild::new(crate::local::harness::spawn_retrying_busy(|| cmd.spawn())?);
    let stdout = child.child.stdout.take();
    let first_line = async move {
        let stdout = stdout.ok_or_else(|| anyhow!("OpenCode readiness pipe missing"))?;
        let mut lines = BufReader::new(stdout).lines();
        let first = lines.next_line().await?;
        tokio::spawn(async move { while let Ok(Some(_)) = lines.next_line().await {} });
        Ok(first)
    };
    let ready = await_ready(&password, first_line, || {
        Ok(child.try_wait()?.map(|status| status.to_string()))
    })
    .await;
    match ready {
        Ok(endpoint) => Ok((child, endpoint)),
        Err(error) => {
            if let Err(kill_error) = child.kill().await {
                eprintln!("orx up: failed to stop OpenCode after startup error: {kill_error}");
            }
            Err(error)
        }
    }
}

/// A chat's resident server, kept so it outlives this server ([`crate::keep`]). Its stdout
/// carries nothing a turn reads past its readiness line, so the keeper only tails it.
pub(crate) async fn start_kept_server(
    binary: &ResolvedBinary,
    mut cmd: Command,
    owner: &keep::Owner,
) -> Result<(KeptHandle, AgentEndpoint, String)> {
    if let Some(parent) = super::agent_log_path().parent() {
        std::fs::create_dir_all(parent)?;
    }
    let password = serve_command(&mut cmd);
    binary.check_unchanged()?;
    let mut kept = keep::spawn(keep::Keep {
        command: cmd.as_std(),
        io: keep::Io::Pipes {
            stderr: Some(super::agent_log_path()),
        },
        retain: keep::Retain::Tail { bytes: 64 << 10 },
        owner: owner.to_value(),
    })
    .await
    .map_err(|error| anyhow!("Could not start OpenCode: {error}"))?;
    let keeper = kept.handle();
    let stdout = kept.take_stdout();
    let first_line = async move {
        let mut lines = stdout
            .ok_or_else(|| anyhow!("OpenCode readiness pipe missing"))?
            .lines();
        Ok(lines.next_line().await?.map(|(line, _)| line))
    };
    let ready = await_ready(&password, first_line, || {
        Ok(keeper.try_wait().as_ref().map(keep::describe_exit))
    })
    .await;
    match ready {
        Ok(endpoint) => Ok((keeper, endpoint, password)),
        Err(error) => {
            if let Err(stop_error) = stop_kept(&keeper).await {
                eprintln!("orx up: failed to stop OpenCode after startup error: {stop_error}");
            }
            Err(error)
        }
    }
}

/// Ends a kept server and everything it started, unless this server hands it to the next.
pub(crate) async fn stop_kept(keeper: &KeptHandle) -> Result<()> {
    if keeper.stop(TERMINATION_TIMEOUT).await.is_none() && !keep::handing_off() {
        return Err(anyhow!(
            "OpenCode (pid {}) did not stop within {}s",
            keeper.pid(),
            TERMINATION_TIMEOUT.as_secs()
        ));
    }
    Ok(())
}

pub(crate) async fn prepare_database(binary: &ResolvedBinary, db: &Path) -> Result<DatabaseLease> {
    prepare_database_waiting(binary, db, Duration::from_secs(3), |_| {}).await
}

pub(super) async fn prepare_database_with_progress(
    binary: &ResolvedBinary,
    db: &Path,
    progress: impl FnMut(&str) + Send,
) -> Result<DatabaseLease> {
    prepare_database_waiting(binary, db, Duration::from_secs(600), progress).await
}

async fn prepare_database_waiting(
    binary: &ResolvedBinary,
    db: &Path,
    busy_timeout: Duration,
    mut progress: impl FnMut(&str) + Send,
) -> Result<DatabaseLease> {
    let deadline = tokio::time::Instant::now() + busy_timeout;
    let lease = loop {
        let path = db.to_path_buf();
        match tokio::task::spawn_blocking(move || DatabaseLease::acquire(&path, 2)).await? {
            Ok(lease) => break lease,
            Err(error)
                if error
                    .downcast_ref::<crate::local::native_store::opencode_database::DatabaseBusy>()
                    .is_some()
                    && tokio::time::Instant::now() < deadline =>
            {
                progress("Waiting for other OpenCode work or database migration to finish");
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            Err(error) => return Err(error),
        }
    };
    if !lease.requires_migration() {
        copy_user_credentials(&lease).await;
        return Ok(lease);
    }
    progress("Backing up and preparing the OpenCode database");
    let (mut lease, backup) = tokio::task::spawn_blocking(move || {
        let backup = lease.prepare_migration()?;
        Ok::<_, anyhow::Error>((lease, backup))
    })
    .await??;
    if let Some(backup) = &backup {
        progress(&format!(
            "Backup saved to {}. Upgrading OpenCode history",
            backup.display()
        ));
    }
    let mut cmd = crate::process::tokio_command(&binary.path);
    crate::local::local_models::prepare_env(&mut cmd, None)?;
    cmd.current_dir(
        lease
            .path()
            .parent()
            .ok_or_else(|| anyhow!("OpenCode database has no parent"))?,
    )
    .env("OPENCODE_DB", lease.path())
    .env("OPENCODE_CONFIG_PROJECT_DISABLE", "1");
    let result = async {
        let (mut child, endpoint) = start_server(binary, cmd).await?;
        let migrated = wait_migration(&mut child, &endpoint, &mut progress).await;
        let stopped = child.kill().await;
        migrated?;
        stopped?;
        progress("Validating OpenCode conversation history");
        lease.complete_migration()
    }
    .await;
    if let Err(error) = result {
        let _ = lease.fail_migration(&error.to_string());
        if let Some(backup) = backup {
            return Err(anyhow!(
                "{error}. Database backup retained at {}",
                backup.display()
            ));
        }
        return Err(error);
    }
    copy_user_credentials(&lease).await;
    Ok(lease)
}

/// Brings the user's OpenCode sign-ins into orx's own database. Best effort: orx's own sign-ins
/// still work without them.
async fn copy_user_credentials(lease: &DatabaseLease) {
    use crate::local::native_store::{opencode_database, opencode_db, NativeStore};
    let user = match crate::paths::canonicalize(opencode_db(NativeStore::Legacy)) {
        Ok(user) => user,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
        Err(error) => {
            let path = opencode_db(NativeStore::Legacy);
            eprintln!(
                "orx up: could not read OpenCode database {}: {error}",
                path.display()
            );
            return;
        }
    };
    let orx = lease.path().to_path_buf();
    if user == orx {
        return;
    }
    let copied =
        tokio::task::spawn_blocking(move || opencode_database::copy_credentials(&user, &orx)).await;
    match copied {
        Ok(Ok(_)) => {}
        Ok(Err(error)) => eprintln!("orx up: could not copy OpenCode sign-ins: {error:#}"),
        Err(error) => eprintln!("orx up: OpenCode sign-in copy task failed: {error}"),
    }
}

async fn wait_migration(
    child: &mut ServerChild,
    endpoint: &AgentEndpoint,
    progress: &mut (impl FnMut(&str) + Send),
) -> Result<()> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(600);
    loop {
        if let Some(status) = child.try_wait()? {
            return Err(anyhow!("OpenCode exited during migration ({status})"));
        }
        let status: serde_json::Value = endpoint
            .client
            .get(format!(
                "{}/api/experimental/migration/v1",
                endpoint.base_url
            ))
            .timeout(Duration::from_secs(5))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        match status["status"].as_str() {
            Some("completed") => return Ok(()),
            Some("error") => return Err(anyhow!("OpenCode migration failed: {}", status["error"])),
            Some("required" | "running") => {
                let label = status
                    .pointer("/progress/label")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("Upgrading OpenCode history");
                if let (Some(done), Some(total)) = (
                    status
                        .pointer("/progress/numerator")
                        .and_then(serde_json::Value::as_u64),
                    status
                        .pointer("/progress/denominator")
                        .and_then(serde_json::Value::as_u64),
                ) {
                    progress(&format!("{label} ({done}/{total})"));
                } else {
                    progress(label);
                }
            }
            _ => {
                return Err(anyhow!(
                    "OpenCode returned an unknown migration status: {status}"
                ))
            }
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(anyhow!(
                "OpenCode migration is taking longer than ten minutes. Retry to resume."
            ));
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
}
