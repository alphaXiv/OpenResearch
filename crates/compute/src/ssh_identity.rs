use std::collections::HashSet;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use account::credentials::Credentials;
use account::openresearch::{OpenResearch, SshKey};

pub fn fingerprint(line: &str) -> Option<String> {
    let mut parts = line.split_whitespace();
    let key_type = parts.next()?;
    let blob = parts.next()?;
    if !key_type.starts_with("ssh-")
        && !key_type.starts_with("ecdsa-")
        && !key_type.starts_with("sk-")
    {
        return None;
    }
    Some(format!("{key_type} {blob}"))
}

pub fn sha256_fingerprint(line: &str) -> Option<String> {
    use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
    use base64::Engine as _;
    use sha2::Digest as _;

    let key = fingerprint(line)?;
    let (_, blob) = key.split_once(' ')?;
    let digest = sha2::Sha256::digest(STANDARD.decode(blob).ok()?);
    Some(format!("SHA256:{}", STANDARD_NO_PAD.encode(digest)))
}

pub fn key_comment(line: &str) -> Option<String> {
    let rest = line
        .split_whitespace()
        .skip(2)
        .collect::<Vec<_>>()
        .join(" ");
    (!rest.is_empty()).then_some(rest)
}

#[derive(Debug, Clone)]
pub struct LocalKey {
    pub fingerprint: String,
    pub line: String,
    pub path: Option<PathBuf>,
    pub agent: Option<bool>,
}

#[derive(Debug, Clone)]
pub enum KeyStatus {
    Matched {
        matched: Vec<LocalKey>,
    },
    NoLocalMatch {
        registered: Vec<String>,
        local: Vec<LocalKey>,
    },
    NoneRegistered {
        local: Vec<LocalKey>,
    },
    Unknown {
        reason: String,
    },
}

pub async fn local_keys() -> Vec<LocalKey> {
    let mut seen = HashSet::new();
    let mut keys = Vec::new();
    let mut add = |body: &str, path: Option<PathBuf>| {
        for line in body.lines() {
            let Some(fp) = fingerprint(line.trim()) else {
                continue;
            };
            if seen.insert((fp.clone(), path.clone())) {
                keys.push(LocalKey {
                    fingerprint: fp,
                    line: line.trim().to_string(),
                    path: path.clone(),
                    agent: None,
                });
            }
        }
    };

    if let Some(dir) = system::config::home_dir().map(|h| h.join(".ssh")) {
        if let Ok(mut entries) = tokio::fs::read_dir(&dir).await {
            while let Ok(Some(entry)) = entries.next_entry().await {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("pub") {
                    continue;
                }
                if let Ok(body) = tokio::fs::read_to_string(&path).await {
                    add(&body, Some(path));
                }
            }
        }
    }
    for private in offered_identities().await.0 {
        let mut public = private.clone().into_os_string();
        public.push(".pub");
        let public = PathBuf::from(public);
        if let Ok(body) = tokio::fs::read_to_string(&public).await {
            add(&body, Some(public));
        } else if let Some(body) = unlocked_public_key(&private).await {
            add(&body, None);
        }
    }

    // A wedged SSH_AUTH_SOCK makes `ssh-add -L` hang.
    let listed = tokio::time::timeout(
        system::config::paced(Duration::from_secs(5)),
        system::process::tokio_command("ssh-add")
            .arg("-L")
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await;
    let held = match listed {
        Ok(Ok(out)) if out.status.success() => {
            Some(String::from_utf8_lossy(&out.stdout).into_owned())
        }
        Ok(Ok(out))
            if out.status.code() == Some(1)
                || system::shell_env::var("SSH_AUTH_SOCK").is_none() =>
        {
            Some(String::new())
        }
        _ => None,
    };
    let held: Option<Vec<LocalKey>> = held.map(|held| {
        held.lines()
            .filter_map(|line| {
                Some(LocalKey {
                    fingerprint: fingerprint(line.trim())?,
                    line: line.trim().to_string(),
                    path: None,
                    agent: Some(true),
                })
            })
            .collect()
    });
    for key in &mut keys {
        key.agent = held.as_ref().map(|held| {
            held.iter()
                .any(|agent_key| agent_key.fingerprint == key.fingerprint)
        });
    }
    for agent_key in held.into_iter().flatten() {
        if !keys
            .iter()
            .any(|key| key.fingerprint == agent_key.fingerprint)
        {
            keys.push(agent_key);
        }
    }

    keys
}

const CHECK_TIMEOUT: Duration = Duration::from_secs(10);

pub async fn check(creds: &Credentials) -> KeyStatus {
    match tokio::time::timeout(CHECK_TIMEOUT, OpenResearch::new(creds).ssh_keys()).await {
        Ok(Ok(k)) => compare(&k.ssh_keys, local_keys().await),
        Ok(Err(err)) => KeyStatus::Unknown {
            reason: err.to_string(),
        },
        Err(_) => KeyStatus::Unknown {
            reason: "timed out".to_string(),
        },
    }
}

pub fn is_local(local: &[LocalKey], public_key: &str) -> bool {
    fingerprint(public_key).is_some_and(|fp| local.iter().any(|k| k.fingerprint == fp))
}

fn compare(registered: &[SshKey], local: Vec<LocalKey>) -> KeyStatus {
    if registered.is_empty() {
        return KeyStatus::NoneRegistered { local };
    }

    let unreadable = registered
        .iter()
        .any(|key| fingerprint(&key.public_key).is_none());
    let matched: Vec<LocalKey> = local
        .iter()
        .filter(|key| {
            registered
                .iter()
                .any(|registered| is_local(std::slice::from_ref(key), &registered.public_key))
        })
        .cloned()
        .collect();
    if !matched.is_empty() {
        return KeyStatus::Matched { matched };
    }

    if unreadable {
        return KeyStatus::Unknown {
            reason: "a registered key is in an unrecognized format".to_string(),
        };
    }

    KeyStatus::NoLocalMatch {
        registered: registered.iter().map(|k| k.name.clone()).collect(),
        local,
    }
}

pub fn preferred_local(local: &[LocalKey]) -> Option<&LocalKey> {
    local
        .iter()
        .find(|k| k.path.is_some() && k.fingerprint.starts_with("ssh-ed25519"))
        .or_else(|| local.iter().find(|k| k.path.is_some()))
}

pub fn diagnosis(registered: &[String]) -> String {
    if registered.is_empty() {
        return "No SSH key is registered on your account.".to_string();
    }
    format!(
        "None of your registered SSH keys are on this computer.\n  Registered: {}",
        registered.join(", ")
    )
}

pub fn remediation(registered: &[String], local: &[LocalKey]) -> String {
    if let (Some(key), true) = (preferred_local(local), registered.is_empty()) {
        let pub_path = key.path.as_deref().map(tilde).unwrap_or_default();
        return format!("Register this computer:  orx ssh-key add {pub_path}\n");
    }
    let mut out = String::from("To fix:\n");
    match preferred_local(local) {
        Some(key) => {
            let pub_path = key.path.as_deref().map(tilde).unwrap_or_default();
            out.push_str(&format!(
                "  • Register this computer:   orx ssh-key add {pub_path}\n"
            ));
            if !registered.is_empty() {
                out.push_str("  • Or load a registered key: ssh-add <its private key>\n");
            }
        }
        None if !registered.is_empty() => out.push_str(
            "  • Load a registered key:    ssh-add <its private key>\n  • Or make a new one:        ssh-keygen -t ed25519 -f ~/.ssh/id_ed25519\n                              orx ssh-key add ~/.ssh/id_ed25519.pub\n",
        ),
        None => out.push_str(
            "  • Create a key:             ssh-keygen -t ed25519 -f ~/.ssh/id_ed25519\n  • Then register it:         orx ssh-key add ~/.ssh/id_ed25519.pub\n",
        ),
    }
    out
}

pub fn tilde(path: &std::path::Path) -> String {
    system::config::home_dir()
        .and_then(|home| path.strip_prefix(&home).ok())
        .map(|rel| format!("~/{}", rel.display()))
        .unwrap_or_else(|| path.display().to_string())
}

pub async fn offered_identities() -> (Vec<PathBuf>, bool) {
    let Some(home) = system::config::home_dir() else {
        return (Vec::new(), false);
    };
    let config = home.join(".ssh").join("config");
    let resolved = tokio::time::timeout(
        Duration::from_secs(5),
        system::process::tokio_command("ssh")
            .args(["-G", "-vv", "-F"])
            .arg(if config.is_file() {
                config.as_os_str()
            } else {
                "none".as_ref()
            })
            .arg("orx-box-preflight")
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await;
    let Ok(Ok(output)) = resolved else {
        return (Vec::new(), false);
    };
    if !output.status.success() {
        return (Vec::new(), false);
    }

    let stderr = String::from_utf8_lossy(&output.stderr);
    let mut checked = stderr.lines().filter_map(|line| {
        let (_, rest) = line.split_once("checking match for '")?;
        Some(rest.rsplit_once("' host ")?.0)
    });
    let mut complete = !checked.any(|criteria| {
        criteria
            .split_whitespace()
            .map(|word| word.trim_start_matches('!').to_ascii_lowercase())
            .any(|word| ["host", "originalhost", "user", "exec"].contains(&word.as_str()))
    });

    let mut files = Vec::new();
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let Some((option, value)) = line.split_once(' ') else {
            continue;
        };
        match option {
            "identityfile" => {
                let mut path = String::new();
                let mut chars = value.chars();
                let mut resolved = true;
                while let Some(char) = chars.next() {
                    if char != '%' {
                        path.push(char);
                        continue;
                    }
                    match chars.next() {
                        Some('%') => path.push('%'),
                        Some('d') => path.push_str(&home.to_string_lossy()),
                        _ => resolved = false,
                    }
                }
                if !resolved {
                    complete = false;
                    continue;
                }
                files.push(match path.strip_prefix("~/") {
                    Some(relative) => home.join(relative),
                    None => PathBuf::from(path),
                });
            }
            "identityagent" if value != "SSH_AUTH_SOCK" => complete = false,
            "pkcs11provider" if value != "none" => complete = false,
            _ => {}
        }
    }
    (files, complete)
}

async fn unlocked_public_key(private: &std::path::Path) -> Option<String> {
    let output = probe_private_key(private).await?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

async fn probe_private_key(private: &std::path::Path) -> Option<std::process::Output> {
    tokio::time::timeout(
        Duration::from_secs(5),
        system::process::tokio_command("ssh-keygen")
            .args(["-y", "-P", "", "-f"])
            .arg(private)
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .ok()?
    .ok()
}

pub async fn locked(matched: &[LocalKey]) -> Option<PathBuf> {
    let mut locked = None;
    for key in matched {
        let public = key.path.as_deref().filter(|_| key.agent == Some(false))?;
        let private = public.with_extension("");
        let output = probe_private_key(&private).await?;
        if output.status.success()
            || !String::from_utf8_lossy(&output.stderr).contains("incorrect passphrase")
        {
            return None;
        }
        locked.get_or_insert(private);
    }
    locked
}

pub fn unlock_hint(private: &std::path::Path) -> String {
    if cfg!(windows) {
        format!(
            "Start the ssh-agent service (in an administrator PowerShell: `Get-Service ssh-agent | Set-Service -StartupType Automatic; Start-Service ssh-agent`), then load the key with `ssh-add {}`",
            private.display()
        )
    } else if cfg!(target_os = "macos") {
        format!(
            "Load it into your SSH agent with `ssh-add --apple-use-keychain {}`",
            tilde(private)
        )
    } else {
        format!(
            "Load it into your SSH agent with `ssh-add {}`",
            tilde(private)
        )
    }
}

pub async fn explain_refusal(creds: &Credentials, sandbox_id: &str) -> String {
    let cause = match check(creds).await {
        KeyStatus::Matched { matched } => match locked(&matched).await {
            Some(private) => format!(
                "{} needs its passphrase, and no SSH agent holds it. {}, then relaunch.",
                tilde(&private),
                unlock_hint(&private)
            ),
            None => format!(
                "the box never accepted {}, which is registered on your account. Relaunch the run; if a box refuses it again, pass a different `--provider`.",
                matched
                    .iter()
                    .filter_map(|key| {
                        key.path
                            .as_deref()
                            .map(tilde)
                            .or_else(|| sha256_fingerprint(&key.line))
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        },
        KeyStatus::NoLocalMatch { registered, .. } => format!(
            "none of your registered keys ({}) are on this computer. Register this computer's key with `orx ssh-key add`, then relaunch.",
            registered.join(", ")
        ),
        KeyStatus::NoneRegistered { .. } => "no SSH key is registered on your account. Register this computer's key with `orx ssh-key add`, then relaunch.".into(),
        KeyStatus::Unknown { .. } => "run `orx ssh-key list` to see which key to register, then relaunch.".into(),
    };
    format!("Box {sandbox_id} refused this computer's SSH key: {cause}")
}
