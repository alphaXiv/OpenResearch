mod container;
pub mod hosts;
#[cfg(unix)]
mod prepared;
pub mod service;
#[cfg(unix)]
pub mod sharing;
pub use container::{resolve as resolve_container, ContainerRun};

#[cfg(unix)]
use std::path::PathBuf;
use std::process::Stdio;
#[cfg(unix)]
use std::time::Duration;

use system::error::{anyhow, Result};

pub fn host_tests(store: &store::Store) -> Result<Vec<store::SshHostTest>> {
    crate::db::HostsDb(store).host_tests()
}

pub async fn record_host_test(test: &store::SshHostTest) {
    let record = test.clone();
    if let Err(e) = tokio::task::spawn_blocking(move || {
        crate::db::HostsDb(&store::Store::open()?).save_host_test(&record)
    })
    .await
    .map_err(|e| anyhow!("ssh task failed: {e}"))
    .and_then(|r| r)
    {
        eprintln!("orx up: could not record ssh test for {}: {e}", test.host);
    }
}

const ROUTE_FIELDS: &str = "hostname|user|port|controlpath|proxyjump|proxycommand|identityfile|certificatefile|identityagent|identitiesonly|pubkeyauthentication|passwordauthentication|kbdinteractiveauthentication|preferredauthentications|gssapiauthentication|hostbasedauthentication|hostkeyalias|stricthostkeychecking|userknownhostsfile|globalknownhostsfile|hostkeyalgorithms|pubkeyacceptedalgorithms|proxyusefdpass|bindaddress|bindinterface";

fn route_configuration(output: &str) -> String {
    output
        .lines()
        .filter(|line| {
            line.split_once(' ')
                .is_some_and(|(key, _)| ROUTE_FIELDS.split('|').any(|field| field == key))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(unix)]
use system::paths::{ssh_control_dir as control_dir, ssh_control_dir_for as control_dir_for};

#[cfg(unix)]
fn prepare_control_dir() -> Result<()> {
    let dir = control_dir();
    std::fs::create_dir_all(&dir).map_err(|e| {
        anyhow!(
            "Could not create SSH control directory {}: {e}",
            dir.display()
        )
    })?;
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};

    let metadata = std::fs::symlink_metadata(&dir)?;
    // SAFETY: geteuid takes no arguments, cannot fail and touches no memory.
    let uid = unsafe { libc::geteuid() };
    if !metadata.file_type().is_dir() || metadata.uid() != uid {
        return Err(anyhow!(
            "SSH control path {} is not an owner-controlled directory.",
            dir.display()
        ));
    }
    let mut permissions = metadata.permissions();
    permissions.set_mode(0o700);
    std::fs::set_permissions(&dir, permissions)?;
    Ok(())
}

#[cfg(not(unix))]
fn prepare_control_dir() -> Result<()> {
    Ok(())
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SshTarget {
    #[serde(skip)]
    pub transport: Option<std::sync::Arc<dyn Exec>>,
    pub dest: String,
    #[serde(default)]
    pub managed_generation: Option<String>,
    #[serde(default)]
    pub auth_agent: Option<String>,
    pub extra_opts: Vec<String>,
}

pub trait Exec: std::fmt::Debug + Send + Sync {
    fn execute<'a>(
        &'a self,
        command: &'a str,
        stdin: &'a [u8],
    ) -> crate::BoxFuture<'a, Result<String>>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostKeyPolicy {
    UserConfig,
    AcceptNew,
    Ephemeral,
}

impl SshTarget {
    pub fn alias(host: &str) -> Self {
        Self {
            dest: host.to_string(),
            managed_generation: None,
            auth_agent: system::shell_env::var("SSH_AUTH_SOCK")
                .map(|value| value.to_string_lossy().into_owned()),
            transport: None,
            extra_opts: Vec::new(),
        }
    }

    pub fn host_port(dest: String, port: u16, policy: HostKeyPolicy) -> Self {
        let mut extra_opts = vec!["-p".into(), port.to_string()];
        match policy {
            HostKeyPolicy::UserConfig => {}
            HostKeyPolicy::AcceptNew => {
                extra_opts.extend(["-o".into(), "StrictHostKeyChecking=accept-new".into()]);
            }
            HostKeyPolicy::Ephemeral => {
                extra_opts.extend([
                    "-o".into(),
                    "StrictHostKeyChecking=no".into(),
                    "-o".into(),
                    format!("UserKnownHostsFile={}", discarded_known_hosts().display()),
                    "-o".into(),
                    "LogLevel=ERROR".into(),
                ]);
            }
        }
        Self {
            dest,
            extra_opts,
            managed_generation: None,
            auth_agent: system::shell_env::var("SSH_AUTH_SOCK")
                .map(|value| value.to_string_lossy().into_owned()),
            transport: None,
        }
    }
}

#[cfg(unix)]
fn discarded_known_hosts() -> PathBuf {
    PathBuf::from("/dev/null")
}

/// Windows' OpenSSH has no `/dev/null`, and would create a `\dev\null` on the current drive.
#[cfg(not(unix))]
fn discarded_known_hosts() -> std::path::PathBuf {
    system::paths::config_dir().join("ephemeral-known-hosts")
}

#[cfg(unix)]
fn control_path(target: &SshTarget) -> PathBuf {
    if target.extra_opts.is_empty() {
        return prepared::cached(target)
            .map(|connection| control_dir().join(connection.publication.socket_name))
            .unwrap_or_else(|| control_dir().join("%C"));
    }
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    target.dest.hash(&mut h);
    target.extra_opts.hash(&mut h);
    target.auth_agent.hash(&mut h);
    control_dir().join(format!("{:016x}", h.finish()))
}

fn ssh_opts(target: &SshTarget, batch: bool) -> Vec<String> {
    #[cfg(unix)]
    if target.extra_opts.is_empty() {
        if let Some(connection) = prepared::cached(target) {
            return ssh_opts_prepared(target, batch, &connection);
        }
    }
    ssh_options(target, batch, multiplexing_opts(target), None)
}

#[cfg(unix)]
fn ssh_opts_prepared(
    target: &SshTarget,
    batch: bool,
    connection: &prepared::Prepared,
) -> Vec<String> {
    ssh_options(
        target,
        batch,
        multiplexing_opts_for(
            &connection
                .path
                .with_file_name(&connection.publication.socket_name),
        ),
        Some(&connection.snapshot),
    )
}

fn ssh_options(
    target: &SshTarget,
    batch: bool,
    multiplexing: Vec<String>,
    config: Option<&std::path::Path>,
) -> Vec<String> {
    let mut opts = vec![
        "-o".into(),
        format!("BatchMode={}", if batch { "yes" } else { "no" }),
        "-o".into(),
        "ConnectTimeout=10".into(),
        "-o".into(),
        "ServerAliveInterval=30".into(),
        "-o".into(),
        "ServerAliveCountMax=3".into(),
        "-o".into(),
        "TCPKeepAlive=yes".into(),
    ];
    opts.extend(multiplexing);
    opts.extend(target.extra_opts.iter().cloned());
    let config = config.map_or_else(hosts::ssh_config, std::path::Path::to_path_buf);
    opts.extend(["-F".into(), config.to_string_lossy().into_owned()]);
    opts
}

#[cfg(unix)]
fn multiplexing_opts(target: &SshTarget) -> Vec<String> {
    multiplexing_opts_for(&control_path(target))
}

#[cfg(unix)]
fn multiplexing_opts_for(path: &std::path::Path) -> Vec<String> {
    vec![
        "-o".into(),
        "ControlMaster=auto".into(),
        "-o".into(),
        format!("ControlPath={}", path.display()),
        "-o".into(),
        "ControlPersist=86400".into(),
    ]
}

/// Win32-OpenSSH cannot multiplex, and a ControlPath inherited from ssh_config fails the
/// connection ("getsockname failed: Not a socket"); only explicit opts override it.
#[cfg(not(unix))]
fn multiplexing_opts(_target: &SshTarget) -> Vec<String> {
    vec![
        "-o".into(),
        "ControlMaster=no".into(),
        "-o".into(),
        "ControlPath=none".into(),
    ]
}

pub(crate) fn forward_args(
    target: &SshTarget,
    forward: &str,
    remote_cmd: &str,
) -> Result<Vec<String>> {
    prepare_control_dir()?;
    let mut args = ssh_opts(target, true);
    #[cfg(not(unix))]
    args.insert(0, "-oServerAliveInterval=5".into());
    args.extend(["-o".into(), "ExitOnForwardFailure=yes".into()]);
    args.extend([
        // No PTY: the remote session bearer is delivered over stdin and must
        // never be echoed by terminal line discipline.
        "-T".into(),
        "-L".into(),
        forward.into(),
        "--".into(),
        target.dest.clone(),
        remote_cmd.into(),
    ]);
    Ok(args)
}

pub struct InteractiveConnection {
    pub args: Vec<String>,
    #[cfg(unix)]
    _lock: system::lock::FileLock,
}

pub async fn prepare_interactive_connection(
    target: &SshTarget,
    persist: Option<u64>,
    remote_command: Option<String>,
) -> Result<InteractiveConnection> {
    prepare_control_dir()?;
    #[cfg(unix)]
    let connection = if target.extra_opts.is_empty() {
        Some(prepared::prepare(target, true).await?)
    } else {
        None
    };
    #[cfg(unix)]
    let path = connection
        .as_ref()
        .map(|connection| connection.path.clone())
        .unwrap_or_else(|| control_path(target));
    #[cfg(unix)]
    let options = connection
        .as_ref()
        .map(|connection| ssh_opts_prepared(target, false, connection))
        .unwrap_or_else(|| ssh_opts(target, false));
    #[cfg(not(unix))]
    let options = ssh_opts(target, false);
    #[cfg(unix)]
    let lock = lock_master(&path).await?;
    #[cfg(unix)]
    retire_unresponsive_master(target, &path, &options).await?;
    let mut args = Vec::new();
    if let Some(seconds) = persist {
        args.extend(["-o".into(), format!("ControlPersist={seconds}")]);
    }
    args.extend(options);
    args.extend([
        "--".into(),
        target.dest.clone(),
        remote_command.unwrap_or_else(|| "true".into()),
    ]);
    Ok(InteractiveConnection {
        args,
        #[cfg(unix)]
        _lock: lock,
    })
}

#[cfg(unix)]
async fn lock_master(path: &std::path::Path) -> Result<system::lock::FileLock> {
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path.with_extension("lock"))?;
    loop {
        match file.try_lock() {
            Ok(()) => break,
            Err(std::fs::TryLockError::WouldBlock) => {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(std::fs::TryLockError::Error(error)) => return Err(error.into()),
        }
    }
    Ok(system::lock::FileLock::new(file))
}

#[cfg(unix)]
async fn control_master(
    target: &SshTarget,
    path: &std::path::Path,
    options: &[String],
    operation: &str,
) -> Result<bool> {
    let mut command = system::process::tokio_command("ssh");
    command
        .env("ORX_SSH_PROBE", "1")
        .args(["-O", operation, "-S"])
        .arg(path)
        .args(options)
        .arg("--")
        .arg(&target.dest)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let status = tokio::time::timeout(Duration::from_secs(10), command.status())
        .await
        .map_err(|_| anyhow!("Timed out trying to {operation} the SSH master; retry Connect once the gateway responds."))?
        .map_err(|e| anyhow!("Could not {operation} the SSH master: {e}"))?;
    Ok(status.success())
}

#[cfg(unix)]
async fn probe_session(
    target: &SshTarget,
    path: &std::path::Path,
    options: &[String],
) -> Result<Option<std::process::Output>> {
    let mut command = system::process::tokio_command("ssh");
    command
        .env("ORX_SSH_PROBE", "1")
        .args([
            "-oBatchMode=yes",
            "-oControlMaster=no",
            "-oControlPersist=no",
            "-oProxyCommand=false",
            "-oClearAllForwardings=yes",
            "-oRemoteCommand=none",
            "-T",
            "-S",
        ])
        .arg(path)
        .args(options)
        .args(["--", &target.dest, "echo __ORX_SESSION_OK__"])
        .stdin(Stdio::null())
        .kill_on_drop(true);
    match tokio::time::timeout(Duration::from_secs(10), command.output()).await {
        Ok(output) => Ok(Some(output?)),
        Err(_) => Ok(None),
    }
}

#[cfg(unix)]
async fn retire_unresponsive_master(
    target: &SshTarget,
    path: &std::path::Path,
    options: &[String],
) -> Result<()> {
    if control_master(target, path, options, "check").await? {
        let accepted = probe_session(target, path, options)
            .await?
            .is_some_and(|output| {
                output.status.success()
                    && String::from_utf8_lossy(&output.stdout)
                        .lines()
                        .any(|line| line == "__ORX_SESSION_OK__")
            });
        if !accepted && !control_master(target, path, options, "stop").await? {
            return Err(anyhow!("Could not retire the existing SSH connection; retry Connect once the gateway responds."));
        }
    } else {
        match std::fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

pub(crate) async fn forward_responds(target: &SshTarget) -> Result<bool> {
    #[cfg(unix)]
    {
        let path = control_path(target);
        let options = ssh_opts(target, true);
        if !control_master(target, &path, &options, "check").await? {
            return Err(anyhow!("The SSH master is no longer running."));
        }
        Ok(probe_session(target, &path, &options).await?.is_some())
    }
    #[cfg(not(unix))]
    {
        let _ = target;
        Ok(true)
    }
}

pub(crate) async fn close_forward(target: &SshTarget, forward: &str, stalled: bool) -> Result<()> {
    #[cfg(unix)]
    {
        let path = control_path(target);
        let options = ssh_opts(target, true);
        let mut cancel = options.clone();
        cancel.extend(["-L".into(), forward.into()]);
        let cancelled = control_master(target, &path, &cancel, "cancel").await;
        if stalled && !control_master(target, &path, &options, "stop").await? {
            return Err(anyhow!("Could not retire the stalled SSH connection."));
        }
        if !cancelled? {
            return Err(anyhow!("Could not cancel SSH forward {forward}."));
        }
    }
    #[cfg(not(unix))]
    let _ = (target, forward, stalled);
    Ok(())
}

#[cfg(unix)]
async fn resolved_control_path(target: &SshTarget) -> Result<PathBuf> {
    if !target.extra_opts.is_empty() {
        return Ok(control_path(target));
    }
    Ok(prepared::prepare(target, false).await?.path)
}

pub async fn setup_connection_sharing(target: &SshTarget) -> Option<String> {
    #[cfg(unix)]
    if target.extra_opts.is_empty() && target.transport.is_none() {
        return sharing::setup(target).await.err().map(|error| {
            format!("SSH login succeeded, but connection sharing is unavailable: {error}")
        });
    }
    #[cfg(not(unix))]
    let _ = target;
    None
}

pub async fn ssh_run(target: &SshTarget, remote_cmd: &str, stdin: Option<&str>) -> Result<String> {
    if let Some(transport) = &target.transport {
        return transport
            .execute(remote_cmd, stdin.map(str::as_bytes).unwrap_or_default())
            .await;
    }
    service::execute(target, remote_cmd, stdin.map(str::as_bytes)).await
}

pub(crate) async fn direct_run(
    target: &SshTarget,
    command: &str,
    input: Option<&str>,
) -> Result<String> {
    direct_run_bytes(target, command, input.map(str::as_bytes)).await
}

pub(crate) async fn direct_run_bytes(
    target: &SshTarget,
    remote_cmd: &str,
    stdin: Option<&[u8]>,
) -> Result<String> {
    prepare_control_dir()?;
    #[cfg(unix)]
    if target.extra_opts.is_empty() {
        prepared::prepare(target, false).await?;
    }
    let mut cmd = system::process::tokio_command("ssh");
    cmd.env("ORX_SSH_PROBE", "1");
    cmd.args(ssh_opts(target, true))
        .arg("--")
        .arg(&target.dest)
        .arg(remote_cmd)
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            anyhow!("`ssh` not found on PATH — the SSH backend needs the OpenSSH client.")
        } else {
            anyhow!("Could not run ssh: {e}")
        }
    })?;
    if let Some(input) = stdin {
        use tokio::io::AsyncWriteExt as _;
        if let Some(mut pipe) = child.stdin.take() {
            let _ = pipe.write_all(input).await;
            drop(pipe);
        }
    }
    let out = child
        .wait_with_output()
        .await
        .map_err(|e| anyhow!("ssh wait failed: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let err = err.trim();
        return Err(anyhow!(
            "ssh {} failed{}: {}",
            target.dest,
            out.status
                .code()
                .map(|c| format!(" (exit {c})"))
                .unwrap_or_default(),
            if err.is_empty() { "no stderr" } else { err }
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub struct SshPreflight {
    pub reachable: bool,
    pub tools_found: bool,
    pub missing_tools: Vec<String>,
    pub error: Option<String>,
}

pub async fn preflight(target: &SshTarget) -> SshPreflight {
    match ssh_run(
        target,
        "command -v bash >/dev/null 2>&1 || echo MISSING_BASH; \
         command -v tar >/dev/null 2>&1 || echo MISSING_TAR",
        None,
    )
    .await
    {
        Ok(out) => {
            if let Some(warning) = setup_connection_sharing(target).await {
                eprintln!("orx: warning: {warning}");
            }
            let missing_tools = [("MISSING_BASH", "bash"), ("MISSING_TAR", "tar")]
                .into_iter()
                .filter(|(marker, _)| out.contains(marker))
                .map(|(_, tool)| tool.to_string())
                .collect::<Vec<_>>();
            let error = (!missing_tools.is_empty()).then(|| {
                format!(
                    "This host needs {} installed before orx can copy and run experiments. Install the missing tools, then retest.",
                    missing_tools.join(" and ")
                )
            });
            SshPreflight {
                reachable: true,
                tools_found: missing_tools.is_empty(),
                missing_tools,
                error,
            }
        }
        Err(e) => SshPreflight {
            reachable: false,
            tools_found: false,
            missing_tools: Vec::new(),
            error: Some(e.to_string()),
        },
    }
}
