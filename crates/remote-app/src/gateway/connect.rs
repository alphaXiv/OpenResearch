use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;

use super::discover::{discover, is_desktop_app_path, RemoteInstallPaths, RemoteOrx};
use super::host_control::{ensure_remote_host, remote_host_cmd, remote_host_status};
use super::session::{LinkFailure, Session};
use super::update::{install_and_connect, update_connected};
use super::version::{
    compare_build, compatible, keeps_matched, laptop_outdated, updates_itself, Build,
};
use super::{
    advance_generation, fail_session_if_current, save_session, set_expected_instance_if_current,
    set_session_state, set_session_state_if_current, update_session_if_current, ConnectionControl,
    Laptop, NeedsUser, RemoteSession, RemoteSessionInfo, RemoteSessionStatus, UpstreamRoute,
};
use crate::host::{HostDescriptor, RestartReq, ATTACHED_MARKER, HOST_NOT_RESPONDING};
use system::error::{anyhow, Result};
use system::process::sh_quote;

pub(super) const HEALTH_TIMEOUT: Duration = Duration::from_secs(60);

pub(super) const PREPARE_TIMEOUT: Duration = Duration::from_secs(5 * 60);

pub(super) const QUESTION_LEAD: Duration = Duration::from_millis(5);

pub(super) fn prepare_remote_session(
    session: Arc<RemoteSession>,
    generation: u64,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
    Box::pin(async move {
        let host = session.info.read().await.host.clone();
        let timed_session = session.clone();
        if tokio::time::timeout(
            PREPARE_TIMEOUT,
            prepare_remote_session_inner(timed_session, generation),
        )
        .await
        .is_err()
        {
            set_session_state_if_current(
                &session,
                generation,
                RemoteSessionStatus::Disconnected,
                Some(format!(
                    "Timed out preparing the remote OpenResearch host '{host}'."
                )),
            )
            .await;
        }
    })
}

async fn prepare_remote_session_inner(session: Arc<RemoteSession>, generation: u64) {
    let operation = session.operation.lock().await;
    if session.generation.load(Ordering::SeqCst) != generation {
        return;
    }
    if session.info.read().await.status != RemoteSessionStatus::Connecting {
        return;
    }
    if !set_session_state_if_current(&session, generation, RemoteSessionStatus::Connecting, None)
        .await
    {
        return;
    }
    session
        .upstream
        .send_modify(|upstream| upstream.route = None);

    let host = session.info.read().await.host.clone();
    let discovery = async {
        let mut ssh = Session::open(&session.target, &host, None, PREPARE_TIMEOUT).await?;
        let (paths, found) = discover(&mut ssh, true).await?;
        Ok::<_, system::error::Error>((ssh, paths, found))
    }
    .await;
    let (mut ssh, paths, found) = match discovery {
        Ok(result) => result,
        Err(error) => {
            fail_session_if_current(&session, generation, &error, |_| {}).await;
            return;
        }
    };
    if !update_session_if_current(&session, generation, |info| {
        info.user = Some(paths.user.clone());
    })
    .await
    {
        return;
    }
    let Some(remote_orx) = found else {
        if let Err(e) = ssh.quit().await {
            eprintln!("orx: {e}");
        }
        update_session_if_current(&session, generation, |info| {
            info.status = RemoteSessionStatus::NeedsInstall;
            info.error = None;
            info.install_paths = Some((&paths).into());
        })
        .await;
        return;
    };
    let expected_instance = session.expected_instance.read().unwrap().clone();
    let running = remote_host_status(&mut ssh, &remote_orx.path, &paths).await;
    if session.generation.load(Ordering::SeqCst) != generation {
        return;
    }
    let running = match running {
        Ok(running) => running,
        Err(error) => {
            set_session_state_if_current(
                &session,
                generation,
                RemoteSessionStatus::Disconnected,
                Some(error.to_string()),
            )
            .await;
            return;
        }
    };
    if let Some(descriptor) = running.as_ref().filter(|descriptor| {
        expected_instance
            .as_deref()
            .is_some_and(|expected| expected != descriptor.instance_id)
    }) {
        update_session_if_current(&session, generation, |info| {
            info.status = RemoteSessionStatus::Disconnected;
            info.can_start_new_host = true;
            info.error = Some(format!(
                "A different OpenResearch host is running on {}. Start a new connection explicitly.",
                descriptor.hostname
            ));
        })
        .await;
        return;
    }
    let attach = match &running {
        Some(descriptor) => RemoteOrx {
            path: remote_orx.path.clone(),
            version: descriptor.version.clone(),
            build_id: descriptor.build_id.clone(),
            protocol: Some(descriptor.dashboard_protocol),
        },
        None => remote_orx.clone(),
    };
    let build = compare_build(
        &*session.laptop,
        &attach.version,
        attach.build_id.as_deref(),
    );
    let installed_incompatible_newer = compare_build(
        &*session.laptop,
        &remote_orx.version,
        remote_orx.build_id.as_deref(),
    ) == Build::Newer
        && !compatible(Build::Newer, remote_orx.protocol);
    if !compatible(build, attach.protocol) {
        if let Err(e) = ssh.quit().await {
            eprintln!("orx: {e}");
        }
        let newer = build == Build::Newer || installed_incompatible_newer;
        let newest = if installed_incompatible_newer && build != Build::Newer {
            &remote_orx
        } else {
            &attach
        };
        let keep_matched = !newer && updates_itself(&host, &remote_orx.path);
        if !update_session_if_current(&session, generation, |info| {
            info.set_build(&newest.version, newest.build_id.as_deref());
            info.error = None;
            info.can_update = false;
            if newer {
                info.status = RemoteSessionStatus::NeedsLocalUpdate;
                info.error = Some(laptop_outdated(
                    &*session.laptop,
                    &host,
                    newest.build_id.as_deref(),
                    &newest.version,
                ));
                info.install_paths = None;
            } else {
                let mut update_paths = paths.clone();
                update_paths.binary = remote_orx.path.clone();
                info.status = RemoteSessionStatus::NeedsUpdate;
                info.install_paths = Some((&update_paths).into());
            }
        })
        .await
        {
            return;
        }
        if keep_matched {
            drop(operation);
            tokio::spawn(async move {
                if let Err(error) = install_and_connect(session, None, RestartReq::default()).await
                {
                    eprintln!("orx up: could not update OpenResearch on {host}: {error:#}");
                }
            });
        }
        return;
    }
    let can_update = build == Build::Older
        && !installed_incompatible_newer
        && !is_desktop_app_path(&remote_orx.path);
    let descriptor = match running {
        Some(descriptor) => descriptor,
        None => match ensure_remote_host(
            &mut ssh,
            &remote_orx.path,
            &paths,
            expected_instance.as_deref(),
        )
        .await
        {
            Ok(descriptor) => descriptor,
            Err(error) => {
                let error = error.to_string();
                update_session_if_current(&session, generation, |info| {
                    info.status = RemoteSessionStatus::Disconnected;
                    info.can_start_new_host =
                        can_start_new_host(&error, expected_instance.is_some());
                    info.error = Some(error);
                })
                .await;
                return;
            }
        },
    };
    if let Err(error) = ssh.quit().await {
        set_session_state_if_current(
            &session,
            generation,
            RemoteSessionStatus::Disconnected,
            Some(error.to_string()),
        )
        .await;
        return;
    }
    if !set_expected_instance_if_current(&session, generation, descriptor.instance_id.clone()) {
        return;
    }
    if !update_session_if_current(&session, generation, |info| {
        info.set_build(&descriptor.version, descriptor.build_id.as_deref());
        info.install_paths = None;
        info.can_start_new_host = false;
        info.can_update = can_update;
    })
    .await
    {
        return;
    }
    start_connection(
        session.clone(),
        remote_orx,
        paths,
        descriptor,
        generation,
        can_update && keeps_matched(&host),
    )
    .await;
}

pub(super) async fn start_connection(
    session: Arc<RemoteSession>,
    remote_orx: RemoteOrx,
    paths: RemoteInstallPaths,
    descriptor: HostDescriptor,
    generation: u64,
    update_when_connected: bool,
) {
    if session.generation.load(Ordering::SeqCst) != generation {
        return;
    }
    let mut connection = session.connection.lock().await;
    if session.generation.load(Ordering::SeqCst) != generation {
        return;
    }
    if let Some(control) = connection.take() {
        stop_connection(control).await;
    }
    if session.generation.load(Ordering::SeqCst) != generation {
        return;
    }
    if !set_session_state_if_current(&session, generation, RemoteSessionStatus::Connecting, None)
        .await
    {
        return;
    }
    let (cancel, cancelled) = watch::channel(false);
    let saved = save_session(&session, &*session.info.read().await, None);
    if let Err(error) = saved {
        set_session_state_if_current(
            &session,
            generation,
            RemoteSessionStatus::Disconnected,
            Some(format!("Could not save the remote connection: {error}")),
        )
        .await;
        return;
    }
    let task_session = session.clone();
    let task = tokio::spawn(async move {
        supervise_connection(
            task_session,
            remote_orx,
            paths,
            descriptor,
            generation,
            cancelled,
            update_when_connected,
        )
        .await;
    });
    *connection = Some(ConnectionControl { cancel, task });
}

pub(super) async fn disconnect_session(session: &Arc<RemoteSession>) -> Result<u64> {
    let generation = advance_generation(session, false);
    if let Some(control) = session.connection.lock().await.take() {
        stop_connection(control).await;
    }
    let forget = if session.laptop.handing_off() {
        Ok(())
    } else {
        let id = session.info.read().await.id.clone();
        let path = system::paths::remote_sessions_dir().join(format!("{id}.json"));
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(anyhow!(
                "Could not forget remote session {}: {error}",
                path.display()
            )),
        }
    };
    session
        .upstream
        .send_modify(|upstream| upstream.route = None);
    set_session_state(session, RemoteSessionStatus::Disconnected, None).await;
    forget?;
    Ok(generation)
}

pub(super) async fn reconnect_session(session: Arc<RemoteSession>) -> RemoteSessionInfo {
    reconnect_session_inner(session, false).await
}

pub(super) async fn reconnect_session_inner(
    session: Arc<RemoteSession>,
    clear_expected_instance: bool,
) -> RemoteSessionInfo {
    let (generation, stalled_login) = {
        let mut info = session.info.write().await;
        let stalled_login =
            info.status == RemoteSessionStatus::Reconnecting && info.needs_user.is_some();
        if !stalled_login
            && !matches!(
                info.status,
                RemoteSessionStatus::Disconnected
                    | RemoteSessionStatus::NeedsInstall
                    | RemoteSessionStatus::NeedsUpdate
                    | RemoteSessionStatus::NeedsLocalUpdate
            )
        {
            return info.clone();
        }
        info.set_status(RemoteSessionStatus::Connecting, None);
        (
            advance_generation(&session, clear_expected_instance),
            stalled_login,
        )
    };
    let reconnecting = session.clone();
    tokio::spawn(async move {
        if stalled_login {
            let mut connection = reconnecting.connection.lock().await;
            if let Some(control) = connection.take() {
                stop_connection(control).await;
            }
            if reconnecting.generation.load(Ordering::SeqCst) != generation {
                return;
            }
            if let Err(error) = ssh::abandon_login(&reconnecting.target).await {
                fail_session_if_current(&reconnecting, generation, &error, |_| {}).await;
                return;
            }
        }
        prepare_remote_session(reconnecting, generation).await;
    });
    session.info.read().await.clone()
}

async fn stop_connection(control: ConnectionControl) {
    let _ = control.cancel.send(true);
    let mut task = control.task;
    if tokio::time::timeout(Duration::from_secs(10), &mut task)
        .await
        .is_err()
    {
        task.abort();
    }
}

async fn supervise_connection(
    session: Arc<RemoteSession>,
    remote_orx: RemoteOrx,
    paths: RemoteInstallPaths,
    descriptor: HostDescriptor,
    generation: u64,
    cancelled: watch::Receiver<bool>,
    mut update_when_connected: bool,
) {
    const BACKOFF: [u64; 5] = [1, 2, 5, 10, 20];
    let route = ssh::route(&session.target);
    let mut retry = 0_usize;
    let mut needs_user = None;
    loop {
        if *cancelled.borrow() || session.generation.load(Ordering::SeqCst) != generation {
            return;
        }
        if retry > 0
            && !update_session_if_current(&session, generation, |info| {
                info.set_status(RemoteSessionStatus::Reconnecting, None);
                info.needs_user = needs_user;
            })
            .await
        {
            return;
        }
        let end = connect_once(
            &session,
            &remote_orx,
            &paths,
            &descriptor,
            cancelled.clone(),
            Attempt {
                generation,
                route: route.as_deref(),
                retrying: retry > 0,
                update: &mut update_when_connected,
            },
        )
        .await;
        let error = match end {
            ConnectionEnd::Cancelled => return,
            ConnectionEnd::Recheck => {
                recheck_session(session, generation).await;
                return;
            }
            ConnectionEnd::Terminal(error) => {
                fail_session_if_current(&session, generation, &error, |info| {
                    info.can_start_new_host = can_start_new_host(&error.to_string(), true);
                })
                .await;
                return;
            }
            ConnectionEnd::Retryable(error) => error,
            ConnectionEnd::Dropped(error) => {
                retry = 0;
                needs_user = None;
                error
            }
            ConnectionEnd::Stalled(error) => {
                retry = 0;
                needs_user = typed_login(&session).await.then_some(NeedsUser::SignIn);
                error
            }
        };
        if !update_session_if_current(&session, generation, |info| {
            let error = (!error.is_empty()).then_some(error);
            info.set_status(RemoteSessionStatus::Reconnecting, error);
            info.needs_user = needs_user;
        })
        .await
        {
            return;
        }
        let delay = BACKOFF[retry.min(BACKOFF.len() - 1)];
        retry += 1;
        let mut wait_cancel = cancelled.clone();
        tokio::select! {
            _ = tokio::time::sleep(system::clock::paced(Duration::from_secs(delay))) => {}
            changed = wait_cancel.changed() => {
                if changed.is_err() || *wait_cancel.borrow() { return; }
            }
        }
    }
}

async fn typed_login(session: &RemoteSession) -> bool {
    ssh::signed_in(&session.target)
        .await
        .unwrap_or_else(|error| {
            eprintln!(
                "orx: could not check the SSH login to {}: {error:#}",
                session.target.dest
            );
            true
        })
}

pub(super) async fn recheck_session(session: Arc<RemoteSession>, generation: u64) {
    session
        .upstream
        .send_modify(|upstream| upstream.route = None);
    let next = {
        let mut info = session.info.write().await;
        if session.generation.load(Ordering::SeqCst) != generation {
            return;
        }
        info.set_status(RemoteSessionStatus::Connecting, None);
        advance_generation(&session, false)
    };
    tokio::spawn(prepare_remote_session(session, next));
}

enum ConnectionEnd {
    Cancelled,
    Recheck,
    Retryable(String),
    Dropped(String),
    Stalled(String),
    Terminal(system::error::Error),
}

struct Attempt<'a> {
    generation: u64,
    route: Option<&'a std::path::Path>,
    retrying: bool,
    update: &'a mut bool,
}

async fn connect_once(
    session: &Arc<RemoteSession>,
    remote_orx: &RemoteOrx,
    paths: &RemoteInstallPaths,
    expected: &HostDescriptor,
    mut cancelled: watch::Receiver<bool>,
    attempt: Attempt<'_>,
) -> ConnectionEnd {
    let local_port = match free_forward_port() {
        Ok(port) => port,
        Err(error) => return ConnectionEnd::Terminal(error),
    };
    let forward = forward_spec(local_port, expected.port);
    let host = session.info.read().await.host.clone();
    let retrying = attempt.retrying;
    let mut requested = false;
    let mut opened = false;
    let connect = async {
        if retrying && matches!(ssh::master_running(&session.target).await, Ok(Some(false))) {
            let mut master = Session::open(&session.target, &host, None, PREPARE_TIMEOUT).await?;
            master.quit().await?;
        }
        let reuse_login = retrying && typed_login(session).await;
        requested = true;
        let forward = ssh::Forward {
            spec: &forward,
            reuse_login,
        };
        let mut ssh = Session::open(&session.target, &host, Some(forward), PREPARE_TIMEOUT).await?;
        opened = true;
        if ssh::route(&session.target).as_deref() != attempt.route {
            ssh.quit().await?;
            return Ok(ConnectionEnd::Recheck);
        }
        let descriptor = ensure_remote_host(
            &mut ssh,
            &remote_orx.path,
            paths,
            Some(&expected.instance_id),
        )
        .await?;
        if descriptor.instance_id != expected.instance_id
            || descriptor.version != expected.version
            || descriptor.build_id != expected.build_id
            || descriptor.dashboard_protocol != expected.dashboard_protocol
            || descriptor.port != expected.port
        {
            ssh.quit().await?;
            return Ok(ConnectionEnd::Recheck);
        }
        let cmd = remote_host_cmd(
            &remote_orx.path,
            paths,
            &format!(
                "attach --expected-instance {}",
                sh_quote(&expected.instance_id)
            ),
        )?;
        let token = format!("{}{}", uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
        let (child, stdout) = ssh.attach(&cmd, &token).await?;
        Ok::<_, system::error::Error>(
            attach(
                session,
                (child, stdout),
                local_port,
                &descriptor,
                token,
                attempt,
            )
            .await,
        )
    };
    let result = tokio::select! {
        end = connect => end,
        _ = cancelled.changed() => Ok(ConnectionEnd::Cancelled),
    };
    let end = match result {
        Ok(end) => end,
        Err(error) => {
            let text = error.to_string();
            let dropped = error.is::<LinkFailure>();
            if dropped
                && !opened
                && !retrying
                && !matches!(ssh::master_running(&session.target).await, Ok(Some(true)))
            {
                let detail = text
                    .split_once("): ")
                    .map_or(text.as_str(), |(_, said)| said);
                ConnectionEnd::Terminal(anyhow!(
                    "SSH closed before the remote dashboard became ready: {detail}"
                ))
            } else if dropped
                || opened
                    && (text.contains(HOST_NOT_RESPONDING)
                        || text.contains("host is stopping")
                        || text.contains("host to restart"))
            {
                ConnectionEnd::Retryable(text)
            } else {
                ConnectionEnd::Terminal(error)
            }
        }
    };
    let stalled = matches!(end, ConnectionEnd::Stalled(_));
    session.upstream.send_modify(|upstream| {
        upstream.route = None;
        upstream.stalls += u64::from(stalled);
    });
    if !requested {
        return end;
    }
    if let Err(error) = ssh::close_forward(&session.target, &forward, stalled).await {
        eprintln!(
            "orx: could not close the SSH forward to {}: {error:#}",
            session.target.dest
        );
    }
    end
}

fn wake_detector() -> impl FnMut() -> bool {
    let start = std::time::Instant::now();
    #[cfg(unix)]
    let clock = move || {
        use rustix::time::{clock_gettime, ClockId};
        #[cfg(target_os = "linux")]
        let continuous = ClockId::Boottime;
        #[cfg(not(target_os = "linux"))]
        let continuous = ClockId::Monotonic;
        let uptime = Duration::try_from(clock_gettime(continuous)).expect("nonnegative uptime");
        uptime.saturating_sub(start.elapsed())
    };
    #[cfg(not(unix))]
    let clock = move || start.elapsed();

    let mut previous = clock();
    move || {
        let now = clock();
        let gap = now.saturating_sub(previous);
        previous = now;
        gap > system::clock::CLOCK_JUMP
    }
}

async fn attach(
    session: &Arc<RemoteSession>,
    (mut child, stdout): (tokio::process::Child, tokio::process::ChildStdout),
    local_port: u16,
    descriptor: &HostDescriptor,
    token: String,
    Attempt {
        generation,
        retrying,
        update,
        ..
    }: Attempt<'_>,
) -> ConnectionEnd {
    use tokio::io::AsyncReadExt as _;
    let mut stdin = child.stdin.take().unwrap();
    let mut reader = tokio::io::BufReader::new(stdout.take(64 * 1024));
    let ready = async {
        loop {
            let mut line = String::new();
            let read = tokio::io::AsyncBufReadExt::read_line(&mut reader, &mut line).await?;
            if read == 0 {
                return Ok::<bool, std::io::Error>(false);
            }
            if line.trim() == ATTACHED_MARKER {
                return Ok(true);
            }
        }
    };
    let ready = matches!(
        tokio::time::timeout(HEALTH_TIMEOUT, ready).await,
        Ok(Ok(true))
    );
    if !ready {
        let error = "SSH closed before the remote dashboard became ready.";
        return if retrying {
            ConnectionEnd::Retryable(error.into())
        } else {
            ConnectionEnd::Terminal(anyhow!(error))
        };
    }
    let host = session.info.read().await.host.clone();
    let health = || authenticated_health(&session.client, &host, local_port, &token, descriptor);
    match tokio::time::timeout(Duration::from_secs(5), health()).await {
        Ok(Ok(())) => {}
        Ok(Err(end)) => return end,
        Err(_) => {
            return ConnectionEnd::Retryable(
                "Timed out checking the remote OpenResearch process.".into(),
            )
        }
    }
    if session.generation.load(Ordering::SeqCst) != generation {
        return ConnectionEnd::Cancelled;
    }
    tokio::spawn(async move {
        let mut sink = tokio::io::sink();
        let _ = tokio::io::copy(&mut reader.into_inner().into_inner(), &mut sink).await;
    });
    let route = UpstreamRoute {
        port: local_port,
        token: token.clone(),
        contact: Arc::default(),
        round: Arc::default(),
    };
    let route = &route;
    session.upstream.send_modify(|upstream| {
        upstream.route = Some(route.clone());
        upstream.instance.clone_from(&descriptor.instance_id);
    });
    let connected = update_session_if_current(session, generation, |info| {
        info.set_status(RemoteSessionStatus::Connected, None);
        info.connections += 1;
    })
    .await;
    if !connected {
        return ConnectionEnd::Cancelled;
    }

    if std::mem::take(update) {
        let session = session.clone();
        let host = host.clone();
        tokio::spawn(async move {
            if let Err(error) = update_connected(session, RestartReq::default()).await {
                eprintln!("orx up: could not update OpenResearch on {host}; it updates when you next connect: {error:#}");
            }
        });
    }
    let sharing = ssh::setup_connection_sharing(&session.target);
    tokio::pin!(sharing);
    let mut sharing_pending = true;
    let alphaxiv = forward_alphaxiv(&*session.laptop, &session.client, &host, local_port, &token);
    tokio::pin!(alphaxiv);
    let monitor = |mut wake: Option<String>| async move {
        loop {
            let (deadline, message) = if let Some(message) = wake.take() {
                (Duration::from_secs(3), message)
            } else {
                tokio::time::sleep(system::clock::paced(Duration::from_secs(15))).await;
                (system::clock::paced(Duration::from_secs(20)), String::new())
            };
            let failure = match tokio::time::timeout(deadline, health()).await {
                Ok(Ok(())) => {
                    route.heard();
                    continue;
                }
                Ok(Err(ConnectionEnd::Retryable(error))) => error,
                Ok(Err(end)) => break end,
                Err(_) => match ssh::forward_responds(&session.target).await {
                    Ok(true) => continue,
                    Ok(false) => break ConnectionEnd::Stalled(message),
                    Err(error) => format!("{error:#}"),
                },
            };
            eprintln!(
                "orx: lost the connection to {}: {failure}",
                session.target.dest
            );
            break ConnectionEnd::Dropped(message);
        }
    };
    let stalled = monitor(None);
    tokio::pin!(stalled);
    let mut woke = wake_detector();
    let mut heartbeat = tokio::time::interval(system::clock::paced(Duration::from_secs(5)));
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            biased;
            _ = heartbeat.tick() => {
                if woke() {
                    stalled.set(monitor(Some(format!(
                        "This computer was asleep, so its connection to '{host}' closed."
                    ))));
                }
                if tokio::io::AsyncWriteExt::write_all(&mut stdin, b"ping\n").await.is_err()
                    || tokio::io::AsyncWriteExt::flush(&mut stdin).await.is_err()
                {
                    eprintln!("orx: the SSH heartbeat to {} failed", session.target.dest);
                    return ConnectionEnd::Dropped(String::new());
                }
            }
            never = &mut alphaxiv => match never {},
            end = &mut stalled => return end,
            warning = &mut sharing, if sharing_pending => {
                sharing_pending = false;
                if let Some(warning) = warning {
                    eprintln!("orx: warning: {warning}");
                }
            }
            status = child.wait() => {
                match status {
                    Ok(status) => eprintln!("orx: SSH to {} ended ({status})", session.target.dest),
                    Err(error) => eprintln!("orx: could not wait for SSH to {}: {error}", session.target.dest),
                }
                return ConnectionEnd::Dropped(String::new());
            }
        }
    }
}

/// Keeps the host's copy of this laptop's alphaXiv access token current while
/// attached. The refresh token never leaves the laptop: two machines refreshing
/// one sign-in would each retire the other's token.
async fn forward_alphaxiv(
    laptop: &dyn Laptop,
    client: &reqwest::Client,
    host: &str,
    port: u16,
    token: &str,
) -> std::convert::Infallible {
    let url = format!("http://127.0.0.1:{port}/_orx/alphaxiv");
    let mut forwarded = None;
    loop {
        match laptop.alphaxiv_access().await {
            Err(error) => {
                eprintln!("orx: could not renew the alphaXiv sign-in for {host}: {error}")
            }
            Ok(access) if forwarded.as_ref() != Some(&access) => {
                let request = match &access {
                    Some(access) => client.put(&url).json(access),
                    None => client.delete(&url),
                };
                let sent = request
                    .bearer_auth(token)
                    .timeout(Duration::from_secs(10))
                    .send()
                    .await;
                match sent {
                    Ok(response) => {
                        let status = response.status();
                        if !status.is_success() {
                            let error = response.text().await.unwrap_or_default();
                            eprintln!("orx: {host} refused this laptop's alphaXiv sign-in ({status}): {error}");
                        }
                        if !status.is_server_error() {
                            forwarded = Some(access);
                        }
                    }
                    Err(error) => eprintln!(
                        "orx: could not forward the alphaXiv sign-in to {host}: {}",
                        error.without_url()
                    ),
                }
            }
            Ok(_) => {}
        }
        tokio::time::sleep(system::clock::paced(Duration::from_secs(10))).await;
    }
}

pub(super) fn can_start_new_host(error: &str, expected_instance: bool) -> bool {
    expected_instance
        && (error.contains("The expected OpenResearch host is no longer running.")
            || error.contains("A different OpenResearch host is running"))
}

fn free_forward_port() -> Result<u16> {
    const NEVER_AUTO_ASSIGNED: std::ops::Range<u16> = 12_000..20_000;
    let count = NEVER_AUTO_ASSIGNED.len();
    let start = (uuid::Uuid::new_v4().as_u128() % count as u128) as usize;
    let mut refused = String::new();
    for port in NEVER_AUTO_ASSIGNED.cycle().skip(start).take(count) {
        match std::net::TcpListener::bind(("127.0.0.1", port)) {
            Ok(_) => return Ok(port),
            Err(error) => refused = error.to_string(),
        }
    }
    Err(anyhow!(
        "Could not find a free local port for the SSH forward: {refused}"
    ))
}

async fn authenticated_health(
    client: &reqwest::Client,
    host: &str,
    port: u16,
    token: &str,
    expected: &HostDescriptor,
) -> Result<(), ConnectionEnd> {
    let health = client
        .get(format!("http://127.0.0.1:{port}/api/health"))
        .bearer_auth(token)
        .send()
        .await
        .map_err(|error| ConnectionEnd::Retryable(error.to_string()))?
        .json::<serde_json::Value>()
        .await
        .map_err(|error| ConnectionEnd::Retryable(error.to_string()))?;
    if health.get("ok").and_then(serde_json::Value::as_bool) != Some(true) {
        return Err(ConnectionEnd::Retryable(format!(
            "'{host}' did not report a healthy OpenResearch."
        )));
    }
    let version = health
        .get("version")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("unknown");
    if health.get("instanceId").and_then(serde_json::Value::as_str)
        != Some(expected.instance_id.as_str())
    {
        return Err(ConnectionEnd::Terminal(anyhow!(
            "A different OpenResearch host is running on {host}. Start a new connection explicitly."
        )));
    }
    if version != expected.version
        || health
            .get("dashboardProtocol")
            .and_then(serde_json::Value::as_u64)
            != Some(u64::from(expected.dashboard_protocol))
    {
        return Err(ConnectionEnd::Recheck);
    }
    Ok(())
}

fn forward_spec(local_port: u16, remote_port: u16) -> String {
    format!("127.0.0.1:{local_port}:127.0.0.1:{remote_port}")
}
