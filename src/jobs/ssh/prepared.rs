#![expect(
    clippy::await_holding_invalid_type,
    reason = "tokio guards held across awaits, not yet reworked (ORX-872)"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, RwLock};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{control_dir, hosts::config_quote, route_configuration, sh_quote, SshTarget};
use crate::error::{anyhow, Result};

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
    pub snapshot: PathBuf,
    pub path: PathBuf,
}

type Key = (PathBuf, String, Option<String>);
static CONNECTIONS: LazyLock<RwLock<BTreeMap<Key, Prepared>>> =
    LazyLock::new(|| RwLock::new(BTreeMap::new()));
static PREPARATION: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub(super) fn cached(target: &SshTarget) -> Option<Prepared> {
    CONNECTIONS
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&(
            control_dir(),
            target.dest.clone(),
            target.auth_agent.clone(),
        ))
        .cloned()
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

async fn unresolved(key: &str) -> crate::error::Error {
    let version = ssh_version("ssh").await;
    anyhow!(unresolved_message(
        key,
        crate::local::shell_env::find("ssh").as_deref(),
        version.as_deref()
    ))
}

async fn ssh_version(program: &str) -> Option<String> {
    let version = crate::process::tokio_command(program)
        .arg("-V")
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    tokio::time::timeout(std::time::Duration::from_secs(10), version)
        .await
        .ok()
        .and_then(Result::ok)
        .and_then(|output| {
            // OpenSSH prints its version to stderr; a wrapper may use stdout instead.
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

fn host(query: &Query) -> Result<&str> {
    query
        .args
        .last()
        .and_then(|dest| dest.rsplit('@').next())
        .ok_or_else(|| anyhow!("Missing SSH destination"))
}

async fn configuration(args: &[String], verbose: bool) -> Result<std::process::Output> {
    let mut command = crate::process::tokio_command("ssh");
    if verbose {
        command.arg("-vv");
    }
    command
        .args(probe_args())
        .args(args)
        .env("ORX_SSH_PROBE", "1")
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let output = tokio::time::timeout(std::time::Duration::from_secs(10), command.output())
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
    Ok(output)
}

async fn query(args: Vec<String>) -> Result<Query> {
    let output = configuration(&args, false).await?;
    Ok(Query {
        args,
        output: route_configuration(&String::from_utf8(output.stdout)?),
    })
}

fn persistent_proxy(command: &str) -> String {
    // Closing the login PTY must not hang up the persistent proxy transport.
    let command = sh_quote(&format!("exec {command}"));
    format!(
        "/bin/sh -c {}",
        sh_quote(&format!(
            "trap '' HUP; exec \"${{SHELL:-/bin/sh}}\" -c {command}"
        ))
    )
}

fn snapshot_contents(
    queries: &[Query],
    proxies: &[Option<String>],
    config: &std::path::Path,
) -> Result<String> {
    let mut contents = String::new();
    for (query, proxy) in queries.iter().zip(proxies) {
        contents.push_str(&format!("Host {}\n", config_quote(host(query)?)));
        for key in ["hostname", "user", "port"] {
            contents.push_str(&format!(
                "  {key} {}\n",
                config_quote(value(&query.output, key)?)
            ));
        }
        for line in query.output.lines() {
            if let Some((key, value)) = line.split_once(' ') {
                // ssh -G loses filename-list quoting; let the included config preserve it.
                if !matches!(
                    key,
                    "hostname"
                        | "user"
                        | "port"
                        | "controlpath"
                        | "proxyjump"
                        | "proxycommand"
                        | "userknownhostsfile"
                        | "globalknownhostsfile"
                ) {
                    let value = if matches!(
                        key,
                        "identityfile"
                            | "certificatefile"
                            | "identityagent"
                            | "hostkeyalias"
                            | "bindaddress"
                            | "bindinterface"
                    ) {
                        config_quote(value)
                    } else {
                        value.to_owned()
                    };
                    contents.push_str(&format!("  {key} {value}\n"));
                }
            }
        }
        let jump = value(&query.output, "proxyjump").unwrap_or("none");
        if let Some(command) = proxy {
            contents.push_str(&format!("  ProxyCommand {}\n", persistent_proxy(command)));
        } else if jump != "none" {
            contents.push_str(&format!("  ProxyJump {}\n", config_quote(jump)));
        } else {
            contents.push_str("  ProxyCommand none\n");
        }
    }
    contents.push_str(&format!(
        "Host *\nInclude {}\n",
        config_quote(&config.to_string_lossy())
    ));
    Ok(contents)
}

fn jump_args(jump: &str) -> Result<Vec<String>> {
    let url = reqwest::Url::parse(&format!("ssh://{jump}"))?;
    let host = url
        .host_str()
        .ok_or_else(|| anyhow!("Invalid ProxyJump destination: {jump}"))?;
    let mut args = Vec::new();
    if !url.username().is_empty() {
        args.extend(["-l".into(), url.username().into()]);
    }
    if let Some(port) = url.port() {
        args.extend(["-p".into(), port.to_string()]);
    }
    args.extend(["--".into(), host.into()]);
    Ok(args)
}

pub(super) async fn prepare(target: &SshTarget, refresh: bool) -> Result<Prepared> {
    if !refresh {
        if let Some(connection) = cached(target) {
            return Ok(connection);
        }
    }
    let _guard = PREPARATION.lock().await;
    if !refresh {
        if let Some(connection) = cached(target) {
            return Ok(connection);
        }
    }
    let config = crate::config::ssh_config();
    let connection = resolve_with_agent(
        &target.dest,
        Some(&config),
        query,
        target.auth_agent.as_deref(),
    )
    .await?;
    CONNECTIONS
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(
            (
                control_dir(),
                target.dest.clone(),
                target.auth_agent.clone(),
            ),
            connection.clone(),
        );
    Ok(connection)
}

pub(super) async fn resolve(dest: &str, config: Option<&std::path::Path>) -> Result<Prepared> {
    resolve_with(dest, config, query).await
}

async fn resolve_with<F, Fut>(
    dest: &str,
    config: Option<&std::path::Path>,
    query: F,
) -> Result<Prepared>
where
    F: Fn(Vec<String>) -> Fut,
    Fut: std::future::Future<Output = Result<Query>>,
{
    let agent = crate::local::shell_env::var("SSH_AUTH_SOCK")
        .map(|value| value.to_string_lossy().into_owned());
    resolve_with_agent(dest, config, query, agent.as_deref()).await
}

async fn resolve_with_agent<F, Fut>(
    dest: &str,
    config: Option<&std::path::Path>,
    query: F,
    agent: Option<&str>,
) -> Result<Prepared>
where
    F: Fn(Vec<String>) -> Fut,
    Fut: std::future::Future<Output = Result<Query>>,
{
    super::prepare_control_dir()?;
    let config = config.map_or_else(crate::config::ssh_config, Path::to_path_buf);
    let prefix_for = |config: &Path| vec!["-F".to_owned(), config.to_string_lossy().into_owned()];
    let mut prefix = prefix_for(&config);
    let mut args = prefix.clone();
    args.extend(["--".into(), dest.into()]);
    let mut config = config;
    // Inside a user namespace (bwrap, managed agent sandboxes) root-owned
    // /etc/ssh files look nobody-owned and fail OpenSSH's owner check; retry
    // without the system configuration, as `ssh -F ~/.ssh/config` would.
    let first = match query(args).await {
        Ok(first) => first,
        Err(error) if error.to_string().contains("Bad owner or permissions") => {
            let Some(fallback) = super::hosts::without_system(&config) else {
                return Err(error);
            };
            let fallback = fallback?;
            prefix = prefix_for(&fallback);
            let mut retry = prefix.clone();
            retry.extend(["--".into(), dest.into()]);
            match query(retry).await {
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
    let mut seen = BTreeSet::new();
    let mut index = 0;
    while index < queries.len() {
        let jumps = value(&queries[index].output, "proxyjump")
            .unwrap_or("none")
            .to_owned();
        if jumps != "none" {
            for jump in jumps.split(',') {
                let mut args = prefix.clone();
                args.extend(jump_args(jump)?);
                if seen.insert(args.clone()) {
                    queries.push(query(args).await?);
                }
            }
        }
        index += 1;
    }
    let encoded = serde_json::to_vec(
        &queries
            .iter()
            .map(|query| &query.output)
            .collect::<Vec<_>>(),
    )?;
    let mut digest = Sha256::new();
    digest.update(&encoded);
    digest.update(serde_json::to_vec(&agent)?);
    let digest = format!("{:x}", digest.finalize());
    let socket_name = digest[..40].to_owned();
    let file_digest = format!("{:x}", Sha256::digest(serde_json::to_vec(&queries)?));
    let snapshot = control_dir().join(format!("{file_digest}.config"));
    let mut proxies: Vec<Option<String>> = queries
        .iter()
        .map(|query| {
            value(&query.output, "proxycommand")
                .ok()
                .filter(|command| *command != "none")
                .map(str::to_owned)
        })
        .collect();
    let contents = snapshot_contents(&queries, &proxies, &config)?;
    crate::local::git::atomic_write_with_mode(&snapshot, contents.as_bytes(), Some(0o600))?;
    for (index, query) in queries.iter().enumerate() {
        if value(&query.output, "proxyjump").unwrap_or("none") == "none" {
            continue;
        }
        let args = vec![
            "-F".into(),
            snapshot.to_string_lossy().into_owned(),
            "-l".into(),
            value(&query.output, "user")?.into(),
            "-p".into(),
            value(&query.output, "port")?.into(),
            self::host(query)?.into(),
        ];
        let output = configuration(&args, true).await?;
        let debug = String::from_utf8_lossy(&output.stderr);
        let command = debug
            .lines()
            .find_map(|line| {
                line.strip_prefix("debug1: Setting implicit ProxyCommand from ProxyJump: ")
            })
            .ok_or_else(|| {
                anyhow!(
                    "OpenSSH did not expose the ProxyJump transport for {}",
                    self::host(query).unwrap_or("target")
                )
            })?;
        proxies[index] = Some(command.to_owned());
    }
    let contents = snapshot_contents(&queries, &proxies, &config)?;
    crate::local::git::atomic_write_with_mode(&snapshot, contents.as_bytes(), Some(0o600))?;
    let path = control_dir().join(&socket_name);
    let connection = Prepared {
        publication: Publication {
            host,
            native_id,
            socket_name,
            queries,
        },
        snapshot,
        path,
    };
    Ok(connection)
}
