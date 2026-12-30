use remote_app::host::{RestartReq, RESTART_REFUSED};

use super::super::*;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::commands::up) struct Lineage {
    pub(in crate::commands::up) token: String,
    pub(in crate::commands::up) agent_key: String,
    pub(in crate::commands::up) port: u16,
    #[serde(default)]
    pub(in crate::commands::up) remote_only: bool,
}

impl Lineage {
    pub(in crate::commands::up) fn path() -> std::path::PathBuf {
        keeper_client::root().join("lineage.json")
    }

    pub(in crate::commands::up) fn fresh(port: u16, remote_only: bool) -> Self {
        let secret = || format!("{}{}", uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
        Self {
            token: secret(),
            agent_key: secret(),
            port,
            remote_only,
        }
    }

    pub(in crate::commands::up) fn inherited() -> Result<Option<Self>> {
        use keeper_client::{Liveness, Owner, Record};
        let survives = keeper_client::entries()?.into_iter().any(|entry| {
            entry.liveness != Liveness::Dead
                && matches!(
                    entry.owner,
                    Record::Known(Owner::Agent { .. } | Owner::AgentCommand { .. })
                        | Record::Unreadable
                )
        });
        if !survives {
            return Ok(None);
        }
        let path = Self::path();
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                eprintln!(
                    "orx up: {} is missing, so the agents kept running cannot call this server",
                    path.display()
                );
                return Ok(None);
            }
            Err(error) => {
                return Err(anyhow!(
                    "Could not read {}, which agents still running need to reach OpenResearch: {error}. Fix its permissions and start again.",
                    path.display()
                ))
            }
        };
        serde_json::from_slice(&bytes).map(Some).map_err(|error| {
            anyhow!(
                "{} is damaged ({error}), so agents still running cannot reach OpenResearch. Delete it to stop them, then start again.",
                path.display()
            )
        })
    }

    pub(in crate::commands::up) fn record(&self) -> Result<()> {
        let path = Self::path();
        let dir = keeper_client::root();
        std::fs::create_dir_all(&dir)
            .map_err(|error| anyhow!("Could not create {}: {error}", dir.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
                .map_err(|error| anyhow!("Could not restrict {}: {error}", dir.display()))?;
        }
        system::paths::atomic_write_with_mode(&path, &serde_json::to_vec(self)?, Some(0o600))
            .map_err(|error| anyhow!("Could not write {}: {error:#}", path.display()))
    }
}

pub(crate) fn kept_agents_call_remote_host() -> Result<bool> {
    Ok(Lineage::inherited()?.is_some_and(|lineage| lineage.remote_only))
}

#[cfg(desktop_app)]
pub(crate) fn kept_agents_port() -> Option<u16> {
    #[cfg(unix)]
    let recorded_remote = crate::commands::remote_host::canonical_data_dir()
        .ok()
        .and_then(|dir| crate::commands::remote_host::recorded_remote_port(&dir));
    #[cfg(not(unix))]
    let recorded_remote: Option<u16> = None;
    Lineage::inherited()
        .unwrap_or_else(|error| {
            eprintln!("orx up: {error:#}");
            None
        })
        .filter(|lineage| !lineage.remote_only && recorded_remote != Some(lineage.port))
        .map(|lineage| lineage.port)
}

pub(in crate::commands::up) static SHUTDOWN_REQUESTED: tokio::sync::Notify =
    tokio::sync::Notify::const_new();

pub(in crate::commands::up) async fn shutdown_signal() {
    tokio::select! {
        _ = SHUTDOWN_REQUESTED.notified() => {}
        _ = os_shutdown_signal() => {}
    }
}

pub(in crate::commands::up) async fn os_shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, Signal, SignalKind};
        async fn wait(s: &mut Option<Signal>) {
            match s {
                Some(s) => {
                    s.recv().await;
                }
                None => std::future::pending().await,
            }
        }
        let mut term = signal(SignalKind::terminate()).ok();
        let mut hup = signal(SignalKind::hangup()).ok();
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = wait(&mut term) => {}
            _ = wait(&mut hup) => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

pub(in crate::commands::up) async fn window_closed() {
    let (closed, gone) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        use std::io::Read as _;
        let mut stdin = std::io::stdin();
        let mut buffer = [0; 256];
        while matches!(stdin.read(&mut buffer), Ok(read) if read > 0) {}
        let _ = closed.send(());
    });
    let _ = gone.await;
}

pub(in crate::commands::up) struct StderrRelay {
    pub(in crate::commands::up) window: std::fs::File,
    #[cfg(unix)]
    pub(in crate::commands::up) writer: std::io::PipeWriter,
    pub(in crate::commands::up) flushed:
        std::sync::Arc<(std::sync::Mutex<u64>, std::sync::Condvar)>,
}

pub(in crate::commands::up) static STDERR_RELAY: std::sync::OnceLock<StderrRelay> =
    std::sync::OnceLock::new();

pub(in crate::commands::up) const FLUSH: &[u8] = b"\0orx: stderr flushed\n";

/// Points stderr at a pipe of this process's own and relays it to the window's until a write
/// there fails, then drains it: `eprintln!` panics on a write to a closed pipe.
pub(crate) fn relay_stderr() -> std::io::Result<()> {
    use std::io::{BufRead as _, Write as _};

    if STDERR_RELAY.get().is_some() {
        return Err(std::io::Error::other("stderr is relayed already"));
    }
    let (reader, writer) = std::io::pipe()?;
    #[cfg(unix)]
    let window = std::os::fd::AsFd::as_fd(&std::io::stderr()).try_clone_to_owned()?;
    #[cfg(windows)]
    let window =
        std::os::windows::io::AsHandle::as_handle(&std::io::stderr()).try_clone_to_owned()?;
    let window = std::fs::File::from(window);
    let flushed = std::sync::Arc::<(std::sync::Mutex<u64>, std::sync::Condvar)>::default();

    let mut to = Some(window.try_clone()?);
    let passed = flushed.clone();
    std::thread::Builder::new().spawn(move || {
        let mut reader = std::io::BufReader::new(reader);
        let mut line = Vec::new();
        while reader
            .read_until(b'\n', &mut line)
            .is_ok_and(|read| read > 0)
        {
            let flush = line.ends_with(FLUSH);
            if flush {
                line.truncate(line.len() - FLUSH.len());
            }
            if to.as_mut().is_some_and(|to| to.write_all(&line).is_err()) {
                to = None;
            }
            if flush {
                let (count, passed) = &*passed;
                *count
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) += 1;
                passed.notify_all();
            }
            line.clear();
        }
    })?;

    // SAFETY: a plain syscall on descriptors this process owns.
    #[cfg(unix)]
    if unsafe {
        libc::dup2(
            std::os::fd::AsRawFd::as_raw_fd(&writer),
            libc::STDERR_FILENO,
        )
    } < 0
    {
        return Err(std::io::Error::last_os_error());
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::{AsRawHandle as _, IntoRawHandle as _};
        use windows_sys::Win32::System::Console::{SetStdHandle, STD_ERROR_HANDLE};
        // SAFETY: a plain syscall; on success the handle is released to stay open as stderr.
        if unsafe { SetStdHandle(STD_ERROR_HANDLE, writer.as_raw_handle()) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let _ = writer.into_raw_handle();
    }

    let relay = StderrRelay {
        window,
        #[cfg(unix)]
        writer,
        flushed,
    };
    if STDERR_RELAY.set(relay).is_err() {
        return Err(std::io::Error::other("stderr is relayed already"));
    }
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        report(panic);
        flush_stderr();
    }));
    Ok(())
}

pub(crate) fn flush_stderr() {
    use std::io::Write as _;

    let Some(relay) = STDERR_RELAY.get() else {
        return;
    };
    let (count, passed) = &*relay.flushed;
    let lock = || {
        count
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    };
    let before = *lock();
    if std::io::stderr().write_all(FLUSH).is_ok() {
        let _ = passed.wait_timeout_while(lock(), Duration::from_secs(1), |count| *count == before);
    }
}

#[cfg(unix)]
pub(crate) fn exec(command: &mut std::process::Command) -> std::io::Error {
    use std::os::unix::process::CommandExt as _;

    flush_stderr();
    let error = command
        .stdin(std::process::Stdio::inherit())
        .stderr(successor_stderr())
        .exec();
    if let Some(relay) = STDERR_RELAY.get() {
        // SAFETY: a plain syscall on descriptors this process owns.
        unsafe {
            libc::dup2(
                std::os::fd::AsRawFd::as_raw_fd(&relay.writer),
                libc::STDERR_FILENO,
            )
        };
    }
    error
}

pub(crate) fn successor_stderr() -> std::process::Stdio {
    STDERR_RELAY
        .get()
        .and_then(|relay| relay.window.try_clone().ok())
        .map_or_else(std::process::Stdio::inherit, std::process::Stdio::from)
}

pub(in crate::commands::up) async fn hand_off_signal() {
    #[cfg(unix)]
    if let Ok(mut signal) =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::user_defined2())
    {
        signal.recv().await;
        eprintln!("orx up: handing off to the next build");
        return;
    }
    std::future::pending::<()>().await
}

pub(in crate::commands::up) async fn persistent_shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, Signal, SignalKind};
        async fn wait(signal: &mut Option<Signal>) {
            match signal {
                Some(signal) => {
                    signal.recv().await;
                }
                None => std::future::pending().await,
            }
        }
        let mut term = signal(SignalKind::terminate()).ok();
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = wait(&mut term) => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

pub(in crate::commands::up) fn spawn_restart_when_idle(state: Server) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(event_stream::UPDATE_SAMPLE_INTERVAL).await;
            let status = updates::status();
            if !(status.auto_update
                && status.restart_required
                && (updates::deferred_update_due() || updates::updated_exe_on_disk().await))
            {
                continue;
            }
            if begin_restart(&state, RestartReq::default(), Duration::ZERO)
                .await
                .is_ok()
            {
                state.lifecycle.restart.notify_one();
                return;
            }
        }
    });
}

pub(in crate::commands::up) static RESTART_COMMITTED: tokio::sync::Mutex<bool> =
    tokio::sync::Mutex::const_new(false);

const UNFINISHED: &str = "something it started has not finished. Try again in a moment.";

struct Drain;

impl Drain {
    fn begin() -> Self {
        DRAINING.store(true, Ordering::SeqCst);
        Self
    }
}

impl Drop for Drain {
    fn drop(&mut self) {
        DRAINING.store(false, Ordering::SeqCst);
    }
}

#[cfg(unix)]
pub(in crate::commands::up) async fn begin_hand_off(
    state: &Server,
    wait: Duration,
    commit: impl FnOnce() -> std::result::Result<(), String>,
) -> std::result::Result<(), String> {
    let mut committed = RESTART_COMMITTED.lock().await;
    if *committed {
        return Err("OpenResearch is already restarting or handing off.".into());
    }
    let drain = Drain::begin();
    let deadline = tokio::time::Instant::now() + wait;
    loop {
        let writes = system::holds::writes();
        let Some(write) = writes.first() else {
            break;
        };
        if tokio::time::Instant::now() >= deadline {
            eprintln!("orx up: hand-off held back by {}", write.request);
            return Err(format!("OpenResearch can't hand off yet: {UNFINISHED}"));
        }
        tokio::time::sleep(system::clock::paced(Duration::from_millis(50))).await;
    }
    if system::holds::sessions()
        .iter()
        .any(|session| session.kind == SessionKind::DataDirectoryMove)
    {
        return Err(
            "OpenResearch can't hand off yet: the data folder is moving. Try again once the move finishes."
                .into(),
        );
    }
    commit()?;
    state.turns.stop_admitting();
    *committed = true;
    std::mem::forget(drain);
    Ok(())
}

pub(in crate::commands::up) async fn begin_restart(
    state: &Server,
    stops: RestartReq,
    wait: Duration,
) -> std::result::Result<(), String> {
    let mut committed = RESTART_COMMITTED.lock().await;
    if *committed {
        return Ok(());
    }
    let drain = Drain::begin();
    if let Some(blocked) = restart_blocker(state, stops, wait).await {
        return Err(format!("{RESTART_REFUSED} {blocked}"));
    }
    state.turns.stop_admitting();
    *committed = true;
    std::mem::forget(drain);
    Ok(())
}

async fn restart_blocker(state: &Server, stops: RestartReq, wait: Duration) -> Option<String> {
    let deadline = tokio::time::Instant::now() + wait;
    loop {
        let writes = system::holds::writes();
        let Some(write) = writes.first() else {
            break;
        };
        if tokio::time::Instant::now() >= deadline {
            if !wait.is_zero() {
                eprintln!("orx up: restart held back by {}", write.request);
            }
            return Some(UNFINISHED.into());
        }
        tokio::time::sleep(system::clock::paced(Duration::from_millis(50))).await;
    }

    let sessions = system::holds::sessions();
    if sessions
        .iter()
        .any(|session| session.kind == SessionKind::DataDirectoryMove)
    {
        return Some("the data folder is moving. Try again once the move finishes.".into());
    }
    let mut stopped = sessions
        .iter()
        .filter(|session| !session.survives_restart());
    if let (false, Some(session)) = (stops.stop_sessions, stopped.next()) {
        let more = match stopped.count() {
            0 => String::new(),
            1 => " One more task is also running.".into(),
            others => format!(" {others} more tasks are also running."),
        };
        return Some(format!(
            "{} Try again once it finishes.{more}",
            restart_stops(session)
        ));
    }

    if !stops.stop_agents && !state.turns.stop_admitting_unless_restart_stops().await {
        return Some("an agent is working that a restart would stop.".into());
    }
    None
}

fn restart_stops(session: &PendingSession) -> String {
    let detail = session.detail.as_deref().unwrap_or_default();
    match session.kind {
        SessionKind::Command => format!("`{detail}` is still running in Settings."),
        SessionKind::SignIn => format!("the {detail} sign-in is still open."),
        SessionKind::AgentSetup => "an agent is still being set up.".into(),
        SessionKind::Ssh => format!("an SSH session to {detail} is still open."),
        SessionKind::Share => "a project is still being shared.".into(),
        SessionKind::Import => "a project is still being imported.".into(),
        SessionKind::Terminal => "a terminal is still open.".into(),
        SessionKind::DataDirectoryMove => "the data folder is moving.".into(),
    }
}
