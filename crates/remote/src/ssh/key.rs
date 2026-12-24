use std::io::ErrorKind;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::Duration;

use system::error::{anyhow, bail, Context as _, Result};
use system::process::{sh_quote, tokio_command};

use super::prepared::{self, Prepared};
use super::{mux_supported, over_socket, sharing, sign_in_marker, SshTarget, LOGIN_REFUSED};
use crate::gateway::{SshKeyResult, SshKeySetUp, SshKeyStep};

const HOST_KEY_SETTINGS: [&str; 4] = [
    "hostkeyalias",
    "userknownhostsfile",
    "globalknownhostsfile",
    "stricthostkeychecking",
];

const ADD_LINE: &str = concat!(
    "K=${L#* }; K=${K% *}; umask 077; cd || exit 1; ",
    "if [ -d .ssh ]; then :; else mkdir .ssh || exit 1; PATH=$PATH:/usr/sbin:/sbin; ",
    "if command -v restorecon >/dev/null; then restorecon -F .ssh; fi; fi; ",
    r#"f=.ssh/authorized_keys; true >> "$f" || exit 1; "#,
    r#"grep -qF "$K" "$f"; case $? in 0) exit 0;; 1) ;; *) exit 1;; esac; "#,
    r#"printf '\n%s\n' "$L" >> "$f" || exit 2"#,
);

struct Account<'a> {
    settings: &'a str,
    user: &'a str,
    hostname: &'a str,
    port: &'a str,
}

impl<'a> Account<'a> {
    fn of(route: &'a Prepared) -> Option<Self> {
        let settings = route.publication.queries[0].output.as_str();
        let setting = |name| {
            settings
                .lines()
                .filter_map(|line| line.split_once(' '))
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value)
        };
        let direct = ["proxyjump", "proxycommand"]
            .into_iter()
            .all(|proxy| setting(proxy).is_none_or(|value| value == "none"));
        if !direct {
            return None;
        }
        Some(Self {
            settings,
            user: setting("user")?,
            hostname: setting("hostname")?,
            port: setting("port")?,
        })
    }

    fn name(&self) -> String {
        format!("{}@{}:{}", self.user, self.hostname, self.port)
    }
}

pub fn account(target: &SshTarget) -> Option<String> {
    if !mux_supported() {
        return None;
    }
    let route = prepared::cached(target)?;
    Account::of(&route).map(|account| account.name())
}

pub fn login_args(target: &SshTarget, host: &str) -> Result<Vec<String>> {
    let Some(account) = account(target) else {
        return Ok(Vec::new());
    };
    if system::settings::read()?.uses_ssh_key(host, &account) != Some(true) {
        return Ok(Vec::new());
    }
    Ok(vec![
        "-i".into(),
        key_file()?.to_string_lossy().into_owned(),
        "-oIdentitiesOnly=yes".into(),
        "-oAddKeysToAgent=no".into(),
        "-oPubkeyAuthentication=yes".into(),
        "-oPreferredAuthentications=publickey,gssapi-with-mic,hostbased".into(),
    ])
}

fn key_file() -> Result<PathBuf> {
    let home = sharing::home().ok_or_else(|| anyhow!("Could not find your home folder"))?;
    Ok(home.join(".ssh").join("openresearch_ed25519"))
}

async fn answer(command: &mut tokio::process::Command) -> Result<Output> {
    let output = command.stdin(Stdio::null()).kill_on_drop(true).output();
    let limit = system::clock::paced(Duration::from_secs(20));
    tokio::time::timeout(limit, output)
        .await
        .map_err(|_| anyhow!("No answer after 20 seconds."))?
        .context("Could not start OpenSSH")
}

fn complaint(output: &Output) -> String {
    let said = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    if said.is_empty() {
        output.status.to_string()
    } else {
        said
    }
}

async fn keygen(args: &[&str], file: &Path) -> Result<String> {
    let output = answer(tokio_command("ssh-keygen").args(args).arg("-f").arg(file)).await?;
    if !output.status.success() {
        bail!("{}", complaint(&output));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

async fn create(file: &Path) -> Result<()> {
    let folder = file.with_file_name(format!(".openresearch-{}", uuid::Uuid::new_v4()));
    let parent = file.with_file_name("");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&parent)
        .with_context(|| format!("Could not create {}", parent.display()))?;
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&folder)
        .with_context(|| format!("Could not create {}", folder.display()))?;

    let made = folder.join("key");
    let created = async {
        let ed25519 = ["-q", "-t", "ed25519", "-N", "", "-C", "openresearch"];
        keygen(&ed25519, &made).await?;
        match std::fs::hard_link(&made, file) {
            Err(error) if error.kind() != ErrorKind::AlreadyExists => {
                Err(error).with_context(|| format!("Could not create {}", file.display()))
            }
            _ => Ok(()),
        }
    }
    .await;
    if let Err(error) = std::fs::remove_dir_all(&folder) {
        eprintln!("orx: could not delete {}: {error}", folder.display());
    }
    created
}

async fn public_line(file: &Path) -> Result<String> {
    let printed = keygen(&["-y", "-P", ""], file).await?;
    let mut fields = printed.split_whitespace();
    let (Some(kind), Some(key)) = (fields.next(), fields.next()) else {
        bail!("ssh-keygen printed no public key for {}", file.display());
    };
    Ok(format!("{kind} {key} openresearch"))
}

pub async fn public_key() -> Result<Option<String>> {
    let file = key_file()?;
    if !file.try_exists()? {
        return Ok(None);
    }
    public_line(&file).await.map(Some)
}

async fn make() -> Result<(PathBuf, String)> {
    let file = key_file()?;
    if !file.try_exists()? {
        create(&file).await?;
    }
    let line = public_line(&file).await?;
    Ok((file, line))
}

enum Login {
    Works,
    WantsMore,
    Refused,
    Unknown(String),
}

async fn check(account: &Account<'_>, file: &Path) -> Login {
    let marker = uuid::Uuid::new_v4().simple().to_string();
    let host_keys = account.settings.lines().filter_map(|line| {
        let (name, value) = line.split_once(' ')?;
        HOST_KEY_SETTINGS
            .contains(&name)
            .then(|| format!("-o{name}={value}"))
    });
    let mut command = tokio_command("ssh");
    command
        .args(["-v", "-T", "-F", "none", "-i"])
        .arg(file)
        .args([
            "-oIdentitiesOnly=yes",
            "-oIdentityAgent=none",
            "-oBatchMode=yes",
            "-oPreferredAuthentications=publickey",
            "-oConnectTimeout=10",
        ])
        .args(host_keys)
        .args(["-p", account.port, "--"])
        .arg(format!("{}@{}", account.user, account.hostname))
        .arg(format!("echo {marker}"));

    let output = match answer(&mut command).await {
        Ok(output) => output,
        Err(error) => return Login::Unknown(format!("{error:#}")),
    };
    let said = String::from_utf8_lossy(&output.stderr);
    if said.contains("with partial success") {
        return Login::WantsMore;
    }
    let answered = String::from_utf8_lossy(&output.stdout)
        .lines()
        .any(|line| line.trim() == marker);
    if output.status.success() && answered {
        return Login::Works;
    }

    let mut own = said.lines().filter(|line| !line.starts_with("debug1:"));
    if own.clone().any(|line| line.contains(LOGIN_REFUSED)) {
        return Login::Refused;
    }
    let reason = own.rfind(|line| {
        !line.trim().is_empty()
            && !line.starts_with("Transferred:")
            && !line.starts_with("Bytes per second:")
    });
    Login::Unknown(reason.map_or_else(|| output.status.to_string(), |line| line.trim().to_owned()))
}

async fn add(route: &Prepared, dest: &str, line: &str) -> std::result::Result<(), (String, bool)> {
    let script = format!("L={}; {ADD_LINE}", sh_quote(line));
    let mut command = over_socket(&route.path);
    command
        .args(["--", dest])
        .arg(format!("exec sh -c {}", sh_quote(&script)));

    let output = answer(&mut command)
        .await
        .map_err(|error| (format!("{error:#}"), true))?;
    match output.status.code() {
        Some(0) => Ok(()),
        code => Err((complaint(&output), code != Some(1))),
    }
}

pub async fn set_up(target: &SshTarget, host: &str, account: &str) -> Option<SshKeySetUp> {
    let route = prepared::cached(target)?;
    let to = Account::of(&route).filter(|to| to.name() == account)?;

    let failed = |step, reason, public_key, may_remain| SshKeySetUp {
        result: SshKeyResult::Failed,
        step: Some(step),
        reason: Some(reason),
        public_key,
        may_remain,
    };
    let (file, line) = match make().await {
        Ok(made) => made,
        Err(error) => return Some(failed(SshKeyStep::Make, format!("{error:#}"), None, false)),
    };

    let mut login = check(&to, &file).await;
    let adding = matches!(login, Login::Refused);
    if adding {
        if let Err((reason, may_remain)) = add(&route, &target.dest, &line).await {
            return Some(failed(SshKeyStep::Add, reason, Some(line), may_remain));
        }
        login = check(&to, &file).await;
    }

    let result = match login {
        Login::Works => SshKeyResult::Done,
        Login::WantsMore => SshKeyResult::WantsMore,
        Login::Refused => SshKeyResult::Refused,
        Login::Unknown(reason) => {
            return Some(failed(SshKeyStep::Check, reason, Some(line), adding));
        }
    };

    let works = result == SshKeyResult::Done;
    if works {
        let saved = system::settings::update(|settings| {
            settings.ssh_keys.insert(host.into(), account.into());
        });
        if let Err(error) = saved {
            let reason = format!("{error:#}");
            return Some(failed(SshKeyStep::Save, reason, Some(line), true));
        }
        match std::fs::remove_file(sign_in_marker(&route.path)) {
            Err(error) if error.kind() != ErrorKind::NotFound => {
                eprintln!("orx: could not forget the typed login to {host}: {error}");
            }
            _ => {}
        }
    } else if let Err(error) =
        system::settings::update(|settings| settings.decline_ssh_key(host, account, true))
    {
        eprintln!("orx: could not save that {host} doesn't use the key: {error:#}");
    }

    Some(SshKeySetUp {
        result,
        step: None,
        reason: None,
        public_key: Some(line),
        may_remain: !works,
    })
}
