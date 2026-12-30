use std::time::Duration;

use super::discover::{remote_orx_exec, validated_storage_roots, RemoteInstallPaths};
use super::session::{Record, Session};
use crate::host::{ControlResponse, HostDescriptor, HOST_MARKER, HOST_NOT_RESPONDING};
use system::error::{anyhow, Result};
use system::process::sh_quote;

pub(super) const REMOTE_ORX_PATH: &str = "${CARGO_HOME:-$HOME/.cargo}/bin:$HOME/.local/bin";

pub(super) fn remote_host_cmd(
    path: &str,
    paths: &RemoteInstallPaths,
    operation: &str,
) -> Result<String> {
    let (data, cache) = validated_storage_roots(paths)?;
    let invoke = remote_orx_exec(path);
    Ok(format!(
        "export ORX_DATA_DIR={} ORX_CACHE_DIR={}; exec {invoke} remote-host {operation}",
        system::process::sh_quote(&data),
        system::process::sh_quote(&cache),
    ))
}

pub(super) async fn remote_host_status(
    ssh: &mut Session,
    path: &str,
    paths: &RemoteInstallPaths,
) -> Result<Option<HostDescriptor>> {
    Ok(remote_host_control_status(ssh, path, paths)
        .await?
        .map(|(descriptor, _)| descriptor))
}

fn invalid_status(host: &str) -> system::error::Error {
    anyhow!("Couldn't read OpenResearch's status on '{host}'. Reconnect to try again.")
}

fn valid_descriptor(descriptor: &HostDescriptor) -> bool {
    !descriptor.instance_id.is_empty()
        && !descriptor
            .instance_id
            .bytes()
            .chain(descriptor.hostname.bytes())
            .any(|b| b.is_ascii_control())
}

pub(super) async fn remote_host_control_status(
    ssh: &mut Session,
    path: &str,
    paths: &RemoteInstallPaths,
) -> Result<Option<(HostDescriptor, crate::host::StopPreview)>> {
    let output = ssh
        .run(Record::Status, &remote_host_cmd(path, paths, "status")?)
        .await?;
    if output.status != 0 && !output.stdout.contains(HOST_MARKER) {
        return Ok(None);
    }
    match parse_control_response(&output.stdout) {
        Some(ControlResponse::Status {
            descriptor,
            preview,
        }) if output.status == 0 && valid_descriptor(&descriptor) => {
            Ok(Some((descriptor, preview)))
        }
        Some(ControlResponse::Stopping { .. }) if output.status == 0 => Ok(None),
        _ => Err(invalid_status(&ssh.host)),
    }
}

pub(super) async fn ensure_remote_host(
    ssh: &mut Session,
    path: &str,
    paths: &RemoteInstallPaths,
    expected_instance: Option<&str>,
) -> Result<HostDescriptor> {
    let operation = expected_instance.map_or_else(
        || "ensure".to_string(),
        |instance| format!("ensure --expected-instance {}", sh_quote(instance)),
    );
    let command = remote_host_cmd(path, paths, &operation)?;
    let mut retries = 2;
    let output = loop {
        let output = ssh.run(Record::Ensure, &command).await?;
        if output.status == 0 {
            break output;
        }
        if retries == 0 || !output.stderr.contains(HOST_NOT_RESPONDING) {
            return Err(anyhow!(
                ssh.failure(Some(output.status.into()), &output.stderr)
            ));
        }
        retries -= 1;
        tokio::time::sleep(system::clock::paced(Duration::from_secs(2))).await;
    };
    output
        .stdout
        .lines()
        .find_map(|line| line.strip_prefix(HOST_MARKER))
        .and_then(|json| serde_json::from_str(json).ok())
        .filter(valid_descriptor)
        .ok_or_else(|| invalid_status(&ssh.host))
}

pub(super) fn parse_control_response(output: &str) -> Option<ControlResponse> {
    output
        .lines()
        .find_map(|line| line.strip_prefix(HOST_MARKER))
        .and_then(|json| serde_json::from_str(json).ok())
}

pub(super) fn remote_orx_cmd(cmd: &str) -> String {
    let body = format!(r#"set +evx; export PATH="{REMOTE_ORX_PATH}:$PATH"; {cmd}"#);
    // `sh -c '<body>'`: the login shell sees three plain words and execs /bin/sh,
    // which parses the POSIX body. sh_quote wraps the body so its own quotes,
    // `$…`, and `;` reach `sh` intact rather than being eaten by the login shell.
    format!("sh -c {}", system::process::sh_quote(&body))
}

pub(super) fn ssh_spawn_error(error: std::io::Error, purpose: &str) -> system::error::Error {
    if error.kind() == std::io::ErrorKind::NotFound {
        anyhow!("`ssh` not found on PATH — {purpose} needs the OpenSSH client.")
    } else {
        anyhow!("Could not run ssh: {error}")
    }
}
