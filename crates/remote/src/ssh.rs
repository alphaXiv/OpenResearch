mod container;
pub mod hosts;
#[cfg(unix)]
mod key;
#[cfg(not(unix))]
mod key {
    use super::{Result, SshTarget};
    use crate::gateway::SshKeySetUp;

    pub fn account(_: &SshTarget) -> Option<String> {
        None
    }

    pub fn login_args(_: &SshTarget, _: &str) -> Result<Vec<String>> {
        Ok(Vec::new())
    }

    pub async fn set_up(
        _: &SshTarget,
        _: &str,
        _: &str,
        _: &tokio::sync::watch::Sender<bool>,
    ) -> Option<SshKeySetUp> {
        None
    }

    pub async fn public_key() -> Result<Option<String>> {
        Ok(None)
    }
}
#[cfg(unix)]
mod prepared;
pub mod service;
#[cfg(unix)]
pub mod sharing;
#[cfg(unix)]
pub mod shell;
pub use container::{resolve as resolve_container, ContainerRun};
pub(crate) use key::{account, login_args, public_key, set_up as set_up_key};

#[cfg(unix)]
use std::path::PathBuf;
#[cfg(unix)]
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
    if let Some(connection) = prepared::cached(target) {
        return connection.path;
    }
    if target.extra_opts.is_empty() {
        return control_dir().join("%C");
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
    if let Some(connection) = prepared::cached(target) {
        return ssh_opts_prepared(target, batch, &connection);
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
        multiplexing_opts_for(&connection.path),
        Some(if batch {
            &connection.config
        } else {
            &connection.sign_in_config
        }),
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
        format!("ServerAliveInterval={KEEPALIVE_SECONDS}"),
        "-o".into(),
        format!("ServerAliveCountMax={KEEPALIVES}"),
        "-o".into(),
        "TCPKeepAlive=yes".into(),
        "-o".into(),
        "RemoteCommand=none".into(),
    ];
    if batch || config.is_none() {
        opts.extend(["-o".into(), format!("ConnectTimeout={CONNECT_SECONDS}")]);
    }
    opts.extend(multiplexing);
    opts.extend(target.extra_opts.iter().cloned());
    let config = config.map_or_else(hosts::ssh_config, std::path::Path::to_path_buf);
    opts.extend([
        "-o".into(),
        "LogLevel=INFO".into(),
        "-F".into(),
        config.to_string_lossy().into_owned(),
    ]);
    opts
}

pub(crate) fn mux_supported() -> bool {
    static NO_MUX: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        cfg!(debug_assertions) && std::env::var_os("ORX_TEST_SSH_NO_MUX").is_some_and(|v| v == "1")
    });
    cfg!(unix) && !*NO_MUX
}

#[cfg(unix)]
fn multiplexing_opts(target: &SshTarget) -> Vec<String> {
    multiplexing_opts_for(&control_path(target))
}

#[cfg(unix)]
fn multiplexing_opts_for(path: &std::path::Path) -> Vec<String> {
    if !mux_supported() {
        return no_mux_opts();
    }
    vec![
        "-o".into(),
        "ControlMaster=auto".into(),
        "-o".into(),
        format!("ControlPath={}", path.display()),
        "-o".into(),
        "ControlPersist=86400".into(),
    ]
}

#[cfg(not(unix))]
fn multiplexing_opts(_target: &SshTarget) -> Vec<String> {
    no_mux_opts()
}

/// Win32-OpenSSH cannot multiplex, and a ControlPath inherited from ssh_config fails the
/// connection ("getsockname failed: Not a socket"); only explicit opts override it.
fn no_mux_opts() -> Vec<String> {
    vec![
        "-o".into(),
        "ControlMaster=no".into(),
        "-o".into(),
        "ControlPath=none".into(),
    ]
}

const KEEPALIVE_SECONDS: u16 = 15;
const KEEPALIVES: u16 = 6;
const CONNECT_SECONDS: u16 = 10;
#[cfg(unix)]
const SIGN_IN_SECONDS: u16 = 300;

pub(crate) const LOGIN_REFUSED: &str = "Permission denied (";

pub(crate) fn takes_keys(refusal: &str) -> bool {
    refusal
        .split(LOGIN_REFUSED)
        .skip(1)
        .filter_map(|rest| rest.split_once(')'))
        .any(|(methods, _)| methods.split(',').any(|method| method == "publickey"))
}

const REUSE_LOGIN: [&str; 2] = ["-oControlMaster=no", "-oProxyCommand=false"];

pub(crate) fn route(target: &SshTarget) -> Option<std::path::PathBuf> {
    #[cfg(unix)]
    return prepared::cached(target).map(|route| route.path);
    #[cfg(not(unix))]
    {
        let _ = target;
        None
    }
}

pub(crate) fn forget_route(target: &SshTarget) {
    #[cfg(unix)]
    prepared::forget(target);
    #[cfg(not(unix))]
    let _ = target;
}

pub(crate) struct Forward<'a> {
    pub spec: &'a str,
    pub reuse_login: bool,
}

pub(crate) async fn session_args(
    target: &SshTarget,
    host: &str,
    forward: Option<Forward<'_>>,
    remote_cmd: &str,
) -> Result<(Vec<String>, Vec<String>)> {
    prepare_control_dir()?;
    #[cfg(unix)]
    prepared::prepare(target).await?;
    let key = key::login_args(target, host)?;
    let mut args = ssh_opts(target, true);
    if let Some(Forward { spec, reuse_login }) = forward {
        if !mux_supported() {
            args.insert(0, "-oServerAliveInterval=5".into());
        }
        if reuse_login {
            args.splice(..0, REUSE_LOGIN.map(String::from));
        }
        args.extend([
            "-o".into(),
            "ExitOnForwardFailure=yes".into(),
            "-L".into(),
            spec.into(),
        ]);
    }
    args.extend([
        // No PTY: the remote session bearer is delivered over stdin and must
        // never be echoed by terminal line discipline.
        "-T".into(),
        "--".into(),
        target.dest.clone(),
        remote_cmd.into(),
    ]);
    Ok((key, args))
}

pub struct InteractiveConnection {
    pub args: Vec<String>,
    pub env: Vec<(&'static str, std::ffi::OsString)>,
    #[cfg(unix)]
    opens_master: Option<PathBuf>,
    #[cfg(unix)]
    _lock: system::lock::FileLock,
}

impl InteractiveConnection {
    pub async fn remember_sign_in(&self, target: &SshTarget) -> Result<()> {
        #[cfg(unix)]
        if let Some(master) = &self.opens_master {
            if let Some(pid) = master_pid(target, master).await? {
                std::fs::create_dir_all(crate::gateway::saved_sessions_dir())?;
                std::fs::write(sign_in_marker(master), pid)?;
            }
        }
        #[cfg(not(unix))]
        let _ = target;
        Ok(())
    }
}

pub async fn prepare_interactive_connection(
    target: &SshTarget,
    remote_command: Option<String>,
) -> Result<InteractiveConnection> {
    prepare_control_dir()?;
    #[cfg(unix)]
    let connection = prepared::prepare_afresh(target).await?;
    #[cfg(unix)]
    let options = ssh_opts_prepared(target, false, &connection);
    #[cfg(not(unix))]
    let options = ssh_opts(target, false);
    #[cfg(unix)]
    let lock = try_lock_master(&connection.path)?
        .ok_or_else(|| anyhow!("Another window is signing in to '{}'.", target.dest))?;
    #[cfg(unix)]
    let opens_master =
        (!keep_responsive_master(target, &connection.path).await?).then_some(connection.path);
    let mut args = options;
    #[cfg(unix)]
    if opens_master.is_none() {
        args.splice(..0, REUSE_LOGIN.map(String::from));
    }
    args.extend([
        "-T".into(),
        "--".into(),
        target.dest.clone(),
        remote_command.unwrap_or_else(|| "true".into()),
    ]);
    #[cfg(unix)]
    let env = shell::environment(std::path::Path::new("/dev/tty"))?.to_vec();
    #[cfg(not(unix))]
    let env = Vec::new();
    Ok(InteractiveConnection {
        args,
        env,
        #[cfg(unix)]
        opens_master,
        #[cfg(unix)]
        _lock: lock,
    })
}

#[cfg(unix)]
fn try_lock_master(path: &std::path::Path) -> Result<Option<system::lock::FileLock>> {
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path.with_extension("lock"))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(system::lock::FileLock::new(file))),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(error)) => Err(error.into()),
    }
}

#[cfg(unix)]
fn over_socket(path: &std::path::Path) -> tokio::process::Command {
    let mut command = system::process::tokio_command("ssh");
    command
        .args(["-F", "/dev/null", "-oProxyCommand=false", "-S"])
        .arg(path)
        .stdin(Stdio::null())
        .kill_on_drop(true);
    command
}

#[cfg(unix)]
async fn control_master(
    target: &SshTarget,
    path: &std::path::Path,
    operation: &str,
    forward: Option<&str>,
) -> Result<std::process::Output> {
    let mut command = over_socket(path);
    command.args(["-O", operation]);
    if let Some(forward) = forward {
        command.args(["-L", forward]);
    }
    command.args(["--", &target.dest]);
    tokio::time::timeout(Duration::from_secs(10), command.output())
        .await
        .map_err(|_| anyhow!("Timed out trying to {operation} the SSH master; retry Connect once the gateway responds."))?
        .map_err(|e| anyhow!("Could not {operation} the SSH master: {e}"))
}

#[cfg(unix)]
fn sign_in_marker(master: &std::path::Path) -> PathBuf {
    let mut name = master.file_name().unwrap_or_default().to_owned();
    name.push(".signed-in");
    crate::gateway::saved_sessions_dir().join(name)
}

#[cfg(unix)]
async fn master_pid(target: &SshTarget, path: &std::path::Path) -> Result<Option<String>> {
    let answer = control_master(target, path, "check", None).await?;
    let said = String::from_utf8_lossy(&answer.stderr);
    let pid = said
        .split_once("(pid=")
        .and_then(|(_, rest)| rest.split_once(')'))
        .map(|(pid, _)| pid.to_owned());
    Ok(pid.filter(|_| answer.status.success()))
}

pub(crate) async fn signed_in(target: &SshTarget) -> Result<bool> {
    #[cfg(unix)]
    {
        let path = control_path(target);
        match std::fs::read_to_string(sign_in_marker(&path)) {
            Ok(pid) => {
                let running = master_pid(target, &path).await?;
                return Ok(running == Some(pid));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    #[cfg(not(unix))]
    let _ = target;
    Ok(false)
}

#[cfg(unix)]
async fn probe_session(
    target: &SshTarget,
    path: &std::path::Path,
) -> Result<Option<std::process::Output>> {
    let mut command = over_socket(path);
    command.args(["--", &target.dest, "echo __ORX_SESSION_OK__"]);
    match tokio::time::timeout(Duration::from_secs(10), command.output()).await {
        Ok(output) => Ok(Some(output?)),
        Err(_) => Ok(None),
    }
}

#[cfg(unix)]
async fn keep_responsive_master(target: &SshTarget, path: &std::path::Path) -> Result<bool> {
    if control_master(target, path, "check", None)
        .await?
        .status
        .success()
    {
        let accepted = probe_session(target, path).await?.is_some_and(|output| {
            output.status.success()
                && String::from_utf8_lossy(&output.stdout)
                    .lines()
                    .any(|line| line == "__ORX_SESSION_OK__")
        });
        if accepted {
            return Ok(true);
        }
        stop_master(target).await?;
    } else {
        match std::fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(false)
}

pub(crate) async fn abandon_login(target: &SshTarget) -> Result<()> {
    stop_master(target).await?;
    #[cfg(unix)]
    prepared::set_own_jumps(target, true);
    Ok(())
}

pub(crate) async fn stop_own_login(target: &SshTarget) -> Result<()> {
    if route(target).is_some_and(|path| path.is_symlink()) || signed_in(target).await? {
        return Ok(());
    }
    stop_master(target).await
}

pub(crate) async fn stop_master(target: &SshTarget) -> Result<()> {
    #[cfg(unix)]
    if master_running(target).await? == Some(true) {
        let stopped = control_master(target, &control_path(target), "stop", None).await?;
        if !stopped.status.success() {
            return Err(anyhow!(
                "Could not close the connection to '{}'. Try again.",
                target.dest
            ));
        }
    }
    #[cfg(not(unix))]
    let _ = target;
    Ok(())
}

pub(crate) async fn master_running(target: &SshTarget) -> Result<Option<bool>> {
    #[cfg(unix)]
    if mux_supported() {
        let path = control_path(target);
        let answer = control_master(target, &path, "check", None).await?;
        return Ok(Some(answer.status.success()));
    }
    #[cfg(not(unix))]
    let _ = target;
    Ok(None)
}

pub(crate) async fn forward_responds(target: &SshTarget) -> Result<bool> {
    let running = master_running(target).await?;
    if running == Some(false) {
        return Err(anyhow!("The SSH master is no longer running."));
    }
    #[cfg(unix)]
    if running.is_some() {
        let path = control_path(target);
        let answer = probe_session(target, &path).await?;
        return Ok(answer.is_some());
    }
    Ok(true)
}

pub(crate) async fn close_forward(target: &SshTarget, forward: &str, stalled: bool) -> Result<()> {
    if !mux_supported() {
        return Ok(());
    }
    #[cfg(unix)]
    {
        let path = control_path(target);
        let cancelled = control_master(target, &path, "cancel", Some(forward)).await;
        if stalled && !signed_in(target).await? {
            stop_master(target).await?;
        }
        if !cancelled?.status.success() {
            return Err(anyhow!("Could not cancel SSH forward {forward}."));
        }
    }
    #[cfg(not(unix))]
    let _ = (target, forward, stalled);
    Ok(())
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
