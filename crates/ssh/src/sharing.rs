use super::prepared::{for_terminals, probe_args, Publication};
use super::ROUTE_FIELDS;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::os::unix::fs::FileTypeExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use super::hosts::config_quote;
use super::{control_dir, control_dir_for, control_path, SshTarget};
use system::error::{anyhow, Result};
use system::process::sh_quote;

pub fn home() -> Option<PathBuf> {
    system::shell_env::dev_config_dir().or_else(system::paths::home_dir)
}

fn supports_sharing(version: &str) -> bool {
    let Some(version) = version.trim().strip_prefix("OpenSSH_") else {
        return false;
    };
    let Some((major, rest)) = version.split_once('.') else {
        return false;
    };
    let minor: String = rest.chars().take_while(char::is_ascii_digit).collect();
    match (major.parse::<u32>(), minor.parse::<u32>()) {
        (Ok(major), Ok(minor)) => (major, minor) >= (8, 4),
        _ => false,
    }
}

fn entry_id(entry: &Publication) -> String {
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(entry).expect("SSH publication contains only strings"))
    )
}

fn fragment(default_dir: &Path, entries: &BTreeMap<String, Publication>) -> String {
    let mut contents = "# Managed by OpenResearch. Reuse existing connections only.\n".to_owned();
    for entry in entries.values().filter(|entry| !entry.host.contains('\'')) {
        let id = entry_id(entry);
        let scoped = format!("${{ORX_SSH_CONTROL_DIR}}/{}", entry.socket_name);
        let ordinary = default_dir.join(&entry.socket_name);
        for (mode, path) in [
            ("scoped", scoped),
            ("default", ordinary.to_string_lossy().into_owned()),
        ] {
            contents.push_str(&format!(
                "Match final originalhost {} exec \"/bin/sh ~/.ssh/openresearch_match {id} {mode} %C '%n'\"\n  ControlPath {}\n",
                config_quote(&entry.host), config_quote(&path)
            ));
        }
    }
    contents.push_str("Host *\n");
    contents
}

fn predicate(default_dir: &Path, entries: &BTreeMap<String, Publication>) -> String {
    let mut contents = format!(
        "test \"${{ORX_SSH_PROBE:-}}\" != 1 || exit 1\ncase \"$2\" in\n  scoped) test -n \"${{ORX_SSH_CONTROL_DIR:-}}\" || exit 1; directory=$ORX_SSH_CONTROL_DIR ;;\n  default) test -z \"${{ORX_SSH_CONTROL_DIR:-}}\" || exit 1; directory={} ;;\n  *) exit 1 ;;\nesac\ncase \"$1\" in\n",
        sh_quote(&default_dir.to_string_lossy())
    );
    for entry in entries.values() {
        contents.push_str(&format!(
            "  {})\n    test \"$3\" = {} || exit 1\n    test \"$4\" = {} || exit 1\n    test -S \"$directory/{}\" || exit 1\n",
            entry_id(entry),
            sh_quote(&entry.native_id),
            sh_quote(&entry.host),
            if entry.socket_name == "%C" {
                "$3"
            } else {
                &entry.socket_name
            }
        ));
        for query in &entry.queries {
            let args = probe_args()
                .into_iter()
                .chain(query.args.iter().cloned())
                .map(|arg| sh_quote(&arg))
                .collect::<Vec<_>>()
                .join(" ");
            contents.push_str(&format!("    actual=$(ORX_SSH_PROBE=1 ssh {args} 2>/dev/null) || exit 1\n    actual=$(printf '%s\\n' \"$actual\" | /usr/bin/awk '/^({ROUTE_FIELDS}) /')\n    test \"$actual\" = {} || exit 1\n", sh_quote(&query.output)));
        }
        contents.push_str("    ;;\n");
    }
    contents.push_str("  *) exit 1 ;;\nesac\n");
    contents
}

fn update(
    ssh_dir: &Path,
    default_dir: &Path,
    change: impl FnOnce(&mut BTreeMap<String, Publication>) -> Result<()>,
) -> Result<()> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true).mode(0o700).create(ssh_dir)?;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(ssh_dir.join(".orx-config.lock"))?;
    let mut lock = fd_lock::RwLock::new(file);
    let started = std::time::Instant::now();
    let _guard = loop {
        match lock.try_write() {
            Ok(guard) => break guard,
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock
                    && started.elapsed() < std::time::Duration::from_secs(5) =>
            {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(error) => {
                return Err(anyhow!(
                    "Could not acquire the SSH configuration lock: {error}"
                ))
            }
        }
    };
    let managed_config = ssh_dir.join("openresearch_config");
    let managed_predicate = ssh_dir.join("openresearch_match");
    let registry = ssh_dir.join("openresearch_connections.json");
    for path in [&managed_config, &managed_predicate, &registry] {
        if std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_symlink()) {
            return Err(anyhow!(
                "{} is a symlink; automatic setup will not replace it",
                path.display()
            ));
        }
    }
    let mut entries: BTreeMap<String, Publication> = match std::fs::read(&registry) {
        Ok(bytes) => serde_json::from_slice(&bytes)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
        Err(error) => return Err(error.into()),
    };
    change(&mut entries)?;
    let contents = fragment(default_dir, &entries);
    let predicate = predicate(default_dir, &entries);
    let registry_contents = serde_json::to_vec(&entries)?;
    for (path, contents) in [
        (&managed_predicate, predicate.as_bytes()),
        (&managed_config, contents.as_bytes()),
        (&registry, registry_contents.as_slice()),
    ] {
        if !std::fs::read(path).is_ok_and(|bytes| bytes == contents) {
            system::paths::atomic_write_with_mode(path, contents, Some(0o600))?;
        }
    }
    Ok(())
}

fn included(ssh_dir: &Path) -> Result<bool> {
    let path = ssh_dir.join("config");
    let config = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(anyhow!("Could not read {}: {error}", path.display())),
    };
    Ok(config.split(|&byte| byte == b'\n').any(|line| {
        let mut fields = line
            .split(|byte| byte.is_ascii_whitespace() || *byte == b'=')
            .filter(|field| !field.is_empty());
        fields
            .next()
            .is_some_and(|key| key.eq_ignore_ascii_case(b"include"))
            && fields
                .take_while(|field| !field.starts_with(b"#"))
                .any(|path| {
                    matches!(
                        path,
                        b"openresearch_config"
                            | b"\"openresearch_config\""
                            | b"'openresearch_config'"
                    )
                })
    }))
}

async fn require_sharing() -> Result<()> {
    let version = system::process::tokio_command("ssh")
        .arg("-V")
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await?;
    if !version.status.success() || !supports_sharing(&String::from_utf8_lossy(&version.stderr)) {
        return Err(anyhow!(
            "automatic sharing requires OpenSSH 8.4 or newer; your SSH config was not changed"
        ));
    }
    Ok(())
}

pub fn retire_legacy(home: &Path) -> Result<()> {
    let ssh_dir = home.join(".ssh");
    if !ssh_dir.join("openresearch_connections.json").exists() {
        return Ok(());
    }
    let default_dir = control_dir_for(&home.join(".config/openresearch"));
    update(&ssh_dir, &default_dir, |entries| {
        entries.retain(|key, _| {
            key.strip_prefix("engine:").is_none_or(|path| {
                let path = Path::new(path);
                !path.is_absolute() || path.exists()
            })
        });
        Ok(())
    })
}

pub(crate) async fn publish_engine(
    home: &Path,
    alias: &str,
    config: Option<&Path>,
    path: &Path,
    route: &str,
) -> Result<()> {
    if !included(&home.join(".ssh"))? {
        return Ok(());
    }
    require_sharing().await?;
    let own = super::hosts::ssh_config();
    let connection =
        super::prepared::resolve(&SshTarget::alias(alias), config.unwrap_or(&own), false).await?;
    let publication = for_terminals(connection.publication).await?;
    let actual = publication.queries[0]
        .output
        .lines()
        .filter(|line| !line.starts_with("controlpath "))
        .collect::<Vec<_>>();
    let pinned = route
        .lines()
        .filter(|line| !line.starts_with("canonicalizehostname "))
        .collect::<Vec<_>>();
    if actual != pinned {
        return Err(anyhow!(
            "SSH route changed while publishing connection sharing"
        ));
    }
    let Some(_master_lock) = super::try_lock_master(&connection.path)? else {
        return Err(anyhow!("a sign-in to '{alias}' is still open"));
    };
    let path = path.to_path_buf();
    super::prepare_control_dir()?;
    let home = home.to_path_buf();
    let default_dir = control_dir_for(&home.join(".config/openresearch"));
    tokio::task::spawn_blocking(move || {
        update(&home.join(".ssh"), &default_dir, |entries| {
            let link = control_dir().join(&publication.socket_name);
            if link
                .symlink_metadata()
                .is_ok_and(|metadata| metadata.is_symlink())
                && !link.exists()
            {
                std::fs::remove_file(&link)?;
            }
            match std::os::unix::fs::symlink(&path, &link) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    if !std::fs::metadata(&link)?.file_type().is_socket() {
                        return Err(anyhow!(
                            "SSH sharing path {} is not a socket",
                            link.display()
                        ));
                    }
                }
                Err(error) => return Err(error.into()),
            }
            entries.insert(format!("engine:{}", path.display()), publication);
            Ok(())
        })
    })
    .await??;
    Ok(())
}

pub(crate) async fn withdraw_engine(home: &Path, path: &Path) -> Result<()> {
    let key = format!("engine:{}", path.display());
    let path = path.to_path_buf();
    let home = home.to_path_buf();
    let default_dir = control_dir_for(&home.join(".config/openresearch"));
    tokio::task::spawn_blocking(move || {
        let ssh_dir = home.join(".ssh");
        if !ssh_dir.join("openresearch_connections.json").exists() {
            return Ok(());
        }
        update(&ssh_dir, &default_dir, |entries| {
            let Some(publication) = entries.remove(&key) else {
                return Ok(());
            };
            let link = control_dir().join(&publication.socket_name);
            if std::fs::read_link(&link).ok().as_ref() == Some(&path) {
                std::fs::remove_file(&link)?;
                if let Some(other) = entries.iter().find_map(|(key, entry)| {
                    let path = Path::new(key.strip_prefix("engine:")?);
                    (entry.socket_name == publication.socket_name
                        && std::fs::metadata(path)
                            .is_ok_and(|metadata| metadata.file_type().is_socket()))
                    .then_some(path)
                }) {
                    std::os::unix::fs::symlink(other, &link)?;
                }
            }
            Ok(())
        })
    })
    .await?
}

pub async fn setup(target: &SshTarget) -> Result<()> {
    let home = home().ok_or_else(|| anyhow!("could not locate your home directory"))?;
    let ssh_dir = home.join(".ssh");
    if !included(&ssh_dir)? {
        return Ok(());
    }
    require_sharing().await?;
    let default_dir = control_dir_for(&home.join(".config/openresearch"));
    let publication = for_terminals(super::prepared::prepare(target).await?.publication).await?;
    let shell = publication.queries[0].args.clone();
    tokio::task::spawn_blocking(move || {
        update(&ssh_dir, &default_dir, |entries| {
            entries.insert(
                format!("{}:{}", publication.host, publication.native_id),
                publication,
            );
            Ok(())
        })
    })
    .await??;

    let mut command = system::process::tokio_command("ssh");
    command
        .arg("-G")
        .args(shell)
        .env("ORX_SSH_CONTROL_DIR", control_dir())
        .stdin(Stdio::null())
        .kill_on_drop(true);
    let output = tokio::time::timeout(std::time::Duration::from_secs(10), command.output())
        .await
        .map_err(|_| anyhow!("Timed out verifying SSH connection sharing"))??;
    if !output.status.success() {
        return Err(anyhow!(
            "could not verify connection sharing: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let expected = control_path(target);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let selected = stdout
        .lines()
        .find_map(|line| line.strip_prefix("controlpath "));
    if selected != expected.to_str() {
        return Err(anyhow!("your existing SSH settings do not select OpenResearch's connection for {}; reconnect if the master expired, or adjust your ControlPath manually", target.dest));
    }
    Ok(())
}
