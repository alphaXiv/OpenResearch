use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, RwLock};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{
    control_dir, hosts::config_quote, route_configuration, SshTarget, CONNECT_SECONDS, KEEPALIVES,
    KEEPALIVE_SECONDS, SIGN_IN_SECONDS,
};
use system::error::{anyhow, Result};

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Query {
    pub args: Vec<String>,
    pub output: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Publication {
    pub host: String,
    pub native_id: String,
    pub socket_name: String,
    pub queries: Vec<Query>,
}

#[derive(Clone)]
pub(super) struct Prepared {
    pub publication: Publication,
    pub config: PathBuf,
    pub sign_in_config: PathBuf,
    pub path: PathBuf,
    own_jumps: bool,
}

type Key = (PathBuf, String, Vec<String>, Option<String>);
static CONNECTIONS: LazyLock<RwLock<BTreeMap<Key, Prepared>>> =
    LazyLock::new(|| RwLock::new(BTreeMap::new()));

fn key(target: &SshTarget) -> Key {
    (
        control_dir(),
        target.dest.clone(),
        target.extra_opts.clone(),
        target.auth_agent.clone(),
    )
}

pub(super) fn cached(target: &SshTarget) -> Option<Prepared> {
    CONNECTIONS
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&key(target))
        .cloned()
}

pub(super) fn forget(target: &SshTarget) {
    CONNECTIONS
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&key(target));
}

pub(super) fn set_own_jumps(target: &SshTarget, own_jumps: bool) {
    let mut connections = CONNECTIONS
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(connection) = connections.get_mut(&key(target)) {
        connection.own_jumps = own_jumps;
    }
}

fn value<'a>(output: &'a str, key: &str) -> Result<&'a str> {
    output
        .lines()
        .find_map(|line| {
            line.strip_prefix(key)
                .and_then(|rest| rest.strip_prefix(' '))
        })
        .ok_or_else(|| anyhow!("OpenSSH did not resolve {key}"))
}

fn unresolved_message(key: &str, ssh: Option<&Path>, version: Option<&str>) -> String {
    let mut message = format!(
        "OpenSSH did not resolve {key} (ssh: {}, version: {})",
        ssh.map_or("not found on PATH".into(), |path| path
            .display()
            .to_string()),
        version.unwrap_or("unknown")
    );
    if !version.is_some_and(|version| version.starts_with("OpenSSH_")) {
        message.push_str("; a non-OpenSSH `ssh` earlier on PATH is the likely cause");
    }
    message
}

async fn unresolved(key: &str) -> system::error::Error {
    let version = ssh_version("ssh").await;
    anyhow!(unresolved_message(
        key,
        system::shell_env::find("ssh").as_deref(),
        version.as_deref()
    ))
}

async fn ssh_version(program: &str) -> Option<String> {
    let version = system::process::tokio_command(program)
        .arg("-V")
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    tokio::time::timeout(std::time::Duration::from_secs(10), version)
        .await
        .ok()
        .and_then(Result::ok)
        .and_then(|output| {
            [output.stderr, output.stdout]
                .into_iter()
                .find_map(|stream| {
                    String::from_utf8_lossy(&stream)
                        .lines()
                        .map(str::trim)
                        .find(|line| !line.is_empty())
                        .map(str::to_owned)
                })
        })
}

pub(super) fn probe_args() -> Vec<String> {
    [
        "-G",
        "-oControlPath=/tmp/orx-ssh-probe-%C",
        "-oControlMaster=no",
        "-oControlPersist=no",
    ]
    .into_iter()
    .map(String::from)
    .collect()
}

fn proxy<'a>(query: &'a Query, key: &str) -> Option<&'a str> {
    value(&query.output, key)
        .ok()
        .filter(|proxy| *proxy != "none")
}

fn host(query: &Query) -> Result<&str> {
    query
        .args
        .iter()
        .skip_while(|arg| *arg != "--")
        .nth(1)
        .and_then(|dest| dest.rsplit('@').next())
        .ok_or_else(|| anyhow!("Missing SSH destination"))
}

async fn query(args: Vec<String>) -> Result<Query> {
    let mut command = system::process::tokio_command("ssh");
    command
        .args(probe_args())
        .args(&args)
        .env("ORX_SSH_PROBE", "1")
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let output = tokio::time::timeout(std::time::Duration::from_secs(30), command.output())
        .await
        .map_err(|_| {
            anyhow!("Timed out resolving SSH configuration; check your Match exec commands")
        })??;
    if !output.status.success() {
        return Err(anyhow!(
            "Could not resolve SSH configuration: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(Query {
        args,
        output: route_configuration(&String::from_utf8(output.stdout)?),
    })
}

async fn as_typed(args: Vec<String>, used: &Query) -> Result<Query> {
    let plain = query(args.clone()).await?;
    let mut account = Vec::new();
    for (key, flag) in [("user", "-l"), ("port", "-p")] {
        let wanted = value(&used.output, key)?;
        if value(&plain.output, key)? != wanted {
            account.extend([flag.to_owned(), wanted.to_owned()]);
        }
    }
    if account.is_empty() {
        return Ok(plain);
    }
    account.extend(args);
    query(account).await
}

pub(super) async fn for_terminals(mut publication: Publication) -> Result<Publication> {
    if publication
        .queries
        .iter()
        .filter_map(|query| proxy(query, "proxyjump"))
        .any(|jump| jump.contains([',', ':', '[']))
    {
        return Err(anyhow!(
            "`ssh` in your terminal can't tell the jump hosts of {} from others with the same name",
            publication.host
        ));
    }
    let used = &publication.queries[0];
    let host = &publication.host;
    let command = ["-oRemoteCommand=none", "--", host, "true"].map(String::from);

    let mut queries = vec![as_typed(vec!["--".into(), host.clone()], used).await?];
    for jump in &publication.queries[1..] {
        queries.push(query(jump.args[2..].to_vec()).await?);
    }
    queries.push(as_typed(command.into(), used).await?);

    let routes = publication.queries.iter().chain([used]);
    if queries
        .iter()
        .zip(routes)
        .any(|(terminal, route)| terminal.output != route.output)
    {
        return Err(anyhow!(
            "`ssh {}` in your terminal takes another route than OpenResearch does",
            publication.host
        ));
    }
    publication.queries = queries;
    Ok(publication)
}

fn jump_args(jump: &str) -> Vec<String> {
    let (user, address) = match jump.rsplit_once('@') {
        Some((user, address)) => (Some(user), address),
        None => (None, jump),
    };
    let bracketed = address
        .strip_prefix('[')
        .and_then(|rest| rest.split_once(']'));
    let (host, port) = match bracketed {
        Some((host, port)) => (host, port.strip_prefix(':')),
        None => match address.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (address, None),
        },
    };

    let mut args = Vec::new();
    if let Some(user) = user {
        args.extend(["-l".into(), user.into()]);
    }
    if let Some(port) = port {
        args.extend(["-p".into(), port.into()]);
    }
    args.extend(["-N".into(), "--".into(), host.into()]);
    args
}

pub(super) async fn prepare(target: &SshTarget) -> Result<Prepared> {
    if let Some(previous) = cached(target).filter(|previous| previous.config.exists()) {
        match tokio::net::UnixStream::connect(&previous.path).await {
            Err(error) if error.kind() != std::io::ErrorKind::WouldBlock => {}
            _ => {
                set_own_jumps(target, false);
                return Ok(previous);
            }
        }
    }
    prepare_afresh(target).await
}

pub(super) async fn prepare_afresh(target: &SshTarget) -> Result<Prepared> {
    let own_jumps = cached(target).is_some_and(|previous| previous.own_jumps);
    let connection = resolve(target, &super::hosts::ssh_config(), own_jumps).await?;
    CONNECTIONS
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(key(target), connection.clone());
    Ok(connection)
}

pub(super) async fn resolve(
    target: &SshTarget,
    config: &Path,
    own_jumps: bool,
) -> Result<Prepared> {
    super::prepare_control_dir()?;
    let prefix_for = |config: &Path| vec!["-F".to_owned(), config.to_string_lossy().into_owned()];
    let mut prefix = prefix_for(config);
    let command_session = |prefix: &[String]| {
        let mut args = prefix.to_vec();
        args.extend_from_slice(&target.extra_opts);
        args.extend(["-oRemoteCommand=none", "--", &target.dest, "true"].map(String::from));
        args
    };
    let mut config = config.to_path_buf();
    // Inside a user namespace (bwrap, managed agent sandboxes) root-owned
    // /etc/ssh files look nobody-owned and fail OpenSSH's owner check; retry
    // without the system configuration, as `ssh -F ~/.ssh/config` would.
    let first = match query(command_session(&prefix)).await {
        Ok(first) => first,
        Err(error) if error.to_string().contains("Bad owner or permissions") => {
            let Some(fallback) = super::hosts::without_system(&config) else {
                return Err(error);
            };
            let fallback = fallback?;
            prefix = prefix_for(&fallback);
            match query(command_session(&prefix)).await {
                Ok(first) => {
                    config = fallback;
                    first
                }
                Err(_) => return Err(error),
            }
        }
        Err(error) => return Err(error),
    };
    let host = host(&first)?.to_owned();
    if host.is_empty()
        || host.chars().any(|character| {
            character.is_control() || character.is_whitespace() || "*?,!".contains(character)
        })
    {
        return Err(anyhow!(
            "Cannot safely prepare SSH alias {host}; use a plain host alias"
        ));
    }
    let Ok(native_id) = value(&first.output, "controlpath") else {
        return Err(unresolved("controlpath").await);
    };
    let native_id = native_id
        .strip_prefix("/tmp/orx-ssh-probe-")
        .filter(|name| name.len() == 40 && name.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .ok_or_else(|| anyhow!("OpenSSH did not expand the connection identifier for {host}"))?
        .to_owned();
    let mut queries = vec![first];
    while let Some(jumps) = proxy(&queries[queries.len() - 1], "proxyjump") {
        let (before, nearest) = match jumps.rsplit_once(',') {
            Some((before, nearest)) => (Some(before), nearest),
            None => (None, jumps),
        };
        let mut args = prefix.clone();
        if let Some(before) = before {
            args.extend(["-J".into(), before.into()]);
        }
        args.extend(jump_args(nearest));
        if queries.iter().any(|query| query.args == args) {
            break;
        }
        let next = query(args).await?;
        queries.push(next);
    }

    let outputs: Vec<_> = queries.iter().map(|query| &query.output).collect();
    let mut digest = Sha256::new();
    digest.update(serde_json::to_vec(&(&host, &outputs))?);
    digest.update(serde_json::to_vec(&target.auth_agent)?);
    if !target.extra_opts.is_empty() {
        digest.update(serde_json::to_vec(&target.extra_opts)?);
    }
    let digest = format!("{:x}", digest.finalize());
    let socket_name = digest[..40].to_owned();
    let file_digest = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&(&queries, own_jumps))?)
    );

    let nearest = &queries[queries.len() - 1];
    let mut sign_in = String::new();
    if proxy(nearest, "proxyjump")
        .or(proxy(nearest, "proxycommand"))
        .is_none()
    {
        let host = config_quote(self::host(nearest)?);
        sign_in = format!("Host {host}\n  ConnectTimeout {CONNECT_SECONDS}\n");
    }
    let sharing = if own_jumps {
        "  ControlPath none\n"
    } else {
        ""
    };
    let every_host = |patience: u16| {
        let config = config_quote(&config.to_string_lossy());
        format!(
            "Host *\n{sharing}  ConnectTimeout {patience}\n  LogLevel INFO\n  ServerAliveInterval {KEEPALIVE_SECONDS}\n  ServerAliveCountMax {KEEPALIVES}\n  Include {config}\n"
        )
    };
    let write = |kind: &str, contents: String| -> Result<PathBuf> {
        let path = control_dir().join(format!("{file_digest}.{kind}"));
        system::paths::atomic_write_with_mode(&path, contents.as_bytes(), Some(0o600))?;
        Ok(path)
    };
    let config = write(
        "config",
        format!("BatchMode yes\n{}", every_host(CONNECT_SECONDS)),
    )?;
    let sign_in_config = write("sign-in", sign_in + &every_host(SIGN_IN_SECONDS))?;

    let path = control_dir().join(&socket_name);
    Ok(Prepared {
        publication: Publication {
            host,
            native_id,
            socket_name,
            queries,
        },
        config,
        sign_in_config,
        path,
        own_jumps,
    })
}
