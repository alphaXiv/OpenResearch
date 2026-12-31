use std::sync::atomic::Ordering;
use std::sync::Arc;

use super::connect::{can_start_new_host, recheck_session, start_connection, PREPARE_TIMEOUT};
use super::discover::{
    dev_remote_registry, discover, install_paths_for_request, is_desktop_app_path,
    probe_remote_orx_path, remote_orx_rejection_error, save_remote_install_paths,
    RemoteInstallPaths, RemoteOrx, RemoteOrxProbe,
};
use super::host_control::{ensure_remote_host, remote_host_cmd, remote_host_status};
use super::install::{install_remote_orx, update_desktop_remote_orx, INSTALL_TIMEOUT};
use super::session::{Record, Session};
use super::version::{
    candidate_is_newer, compare_build, compatible, laptop_outdated, Build, RemoteNewer,
};
use super::{
    advance_generation, fail_session_if_current, parse_remote_target,
    set_expected_instance_if_current, set_session_state_if_current, update_session_if_current,
    Laptop, RemoteInstallPathsInfo, RemoteSession, RemoteSessionInfo, RemoteSessionStatus,
    DASHBOARD_PROTOCOL,
};
use crate::host::{HostDescriptor, RestartReq, RESTART_REFUSED};
use ssh::SshTarget;
use system::error::{anyhow, Result};

pub(super) async fn update_connected(session: Arc<RemoteSession>, stops: RestartReq) -> Result<()> {
    let generation = session.generation.load(Ordering::SeqCst);
    let _operation = session.operation.lock().await;
    if session.generation.load(Ordering::SeqCst) != generation {
        return Ok(());
    }
    let (host, outdated) = {
        let mut info = session.info.write().await;
        (info.host.clone(), std::mem::take(&mut info.can_update))
    };

    let expected = session.expected_instance.read().unwrap().clone();
    let updated = if outdated {
        update_saved_remote(&*session.laptop, &host, expected.as_deref(), stops).await
    } else {
        update_desktop_app(&session.target, &host, expected.as_deref(), stops)
            .await
            .map(|()| true)
    };
    match updated {
        Ok(true) => recheck_session(session.clone(), generation).await,
        Ok(false) => {}
        Err(_) => {
            update_session_if_current(&session, generation, |info| info.can_update = outdated)
                .await;
        }
    }
    updated.map(|_| ())
}

pub(super) async fn update_session(
    session: Arc<RemoteSession>,
    stops: RestartReq,
) -> Result<RemoteSessionInfo> {
    if session.info.read().await.status == RemoteSessionStatus::Connected {
        update_connected(session.clone(), stops).await?;
        return Ok(session.info.read().await.clone());
    }
    install_and_connect(session, None, stops).await
}

async fn install_matching_build(
    laptop: &dyn Laptop,
    ssh: &mut Session,
    paths: &RemoteInstallPaths,
    expected_instance: Option<&str>,
    installed: Option<RemoteOrx>,
    stops: RestartReq,
) -> Result<RemoteOrx> {
    let host = ssh.host.clone();
    if dev_remote_registry().is_some() {
        return Err(anyhow!(
            "Update OpenResearch on '{host}' with node scripts/dev.ts remote {host}."
        ));
    }
    let installed = tokio::time::timeout(PREPARE_TIMEOUT, async {
        let installed = match installed {
            Some(orx) => Some(orx),
            None => match probe_remote_orx_path(ssh, &paths.binary).await? {
                RemoteOrxProbe::Trusted(orx) => Some(orx),
                RemoteOrxProbe::Rejected(rejection) => {
                    return Err(remote_orx_rejection_error(&host, &rejection));
                }
                RemoteOrxProbe::Missing => None,
            },
        };
        let running = match &installed {
            Some(orx) => remote_host_status(ssh, &orx.path, paths)
                .await?
                .map(|running| RemoteOrx {
                    path: orx.path.clone(),
                    version: running.version,
                    build_id: running.build_id,
                    protocol: Some(running.dashboard_protocol),
                }),
            None => None,
        };
        if let Some(newer) = running
            .iter()
            .chain(
                installed
                    .iter()
                    .filter(|orx| !compatible(Build::Newer, orx.protocol)),
            )
            .find(|orx| {
                compare_build(laptop, &orx.version, orx.build_id.as_deref()) == Build::Newer
            })
        {
            return Err(system::error::Error::new(RemoteNewer(laptop_outdated(
                laptop,
                &host,
                newer.build_id.as_deref(),
                &newer.version,
            ))));
        }
        save_remote_install_paths(ssh, paths).await?;
        Ok(installed)
    })
    .await
    .map_err(|_| anyhow!("Timed out preparing OpenResearch on '{host}'."))??;
    let (keep_installed, use_canary_channel) = match &installed {
        Some(orx) => {
            let build = compare_build(laptop, &orx.version, orx.build_id.as_deref());
            let compatible = compatible(build, orx.protocol);
            (
                compatible && (build != Build::Older || is_desktop_app_path(&orx.path)),
                !compatible && laptop.canary_tag().is_some(),
            )
        }
        None => (false, false),
    };
    tokio::time::timeout(INSTALL_TIMEOUT, async {
        let (mut remote_orx, staged) = match installed {
            Some(orx) if keep_installed => (orx, false),
            Some(orx) if is_desktop_app_path(&orx.path) => {
                update_desktop_remote_orx(ssh, paths, &orx.path, use_canary_channel)
                    .await?
            }
            None if is_desktop_app_path(&paths.binary) => {
                return Err(anyhow!(
                    "No OpenResearch desktop app was found at {} on '{host}'.",
                    paths.binary
                ));
            }
            current => {
                let installed = current.as_ref().and_then(|orx| orx.build_id.as_deref());
                (install_remote_orx(laptop, ssh, paths, installed).await?, false)
            }
        };
        if staged {
            remote_orx = restart_into_staged_update(
                ssh,
                paths,
                remote_orx,
                expected_instance,
                use_canary_channel.then_some("canary"),
                stops,
            )
            .await?;
        }
        let build = compare_build(laptop, &remote_orx.version, remote_orx.build_id.as_deref());
        if !compatible(build, remote_orx.protocol) {
            return Err(anyhow!(
                "After installing, OpenResearch at {} on '{host}' runs {}, which doesn't work with this computer's {}. Replace that binary and try again.",
                remote_orx.path,
                remote_orx.build_id.as_deref().unwrap_or(&remote_orx.version),
                laptop.build_id()
            ));
        }
        Ok(remote_orx)
    })
    .await
    .map_err(|_| anyhow!("Timed out updating OpenResearch on '{host}'."))?
}

async fn restart_into_staged_update(
    ssh: &mut Session,
    paths: &RemoteInstallPaths,
    before: RemoteOrx,
    expected_instance: Option<&str>,
    channel: Option<&str>,
    stops: RestartReq,
) -> Result<RemoteOrx> {
    let host = ssh.host.clone();
    let Some(live) = remote_host_status(ssh, &before.path, paths).await? else {
        return Err(anyhow!(
            "An update for the OpenResearch desktop app on '{host}' was staged and is waiting for \
             OpenResearch on '{host}' to restart. Restart OpenResearch on '{host}', then reconnect."
        ));
    };
    if expected_instance.is_some_and(|expected| expected != live.instance_id) {
        return Err(anyhow!(
            "A different OpenResearch host is running on {}. Start a new connection explicitly.",
            live.hostname
        ));
    }
    let manual = || {
        anyhow!(
            "An update for the OpenResearch desktop app on '{host}' was staged, but the older \
             running host cannot install it on restart. Restart OpenResearch on '{host}', then \
             reconnect."
        )
    };
    if !live.applies_staged_updates {
        return Err(manual());
    }

    restart_host_for_protocol(
        ssh,
        &before,
        paths,
        &live.instance_id,
        Some(DASHBOARD_PROTOCOL),
        channel,
        stops,
    )
    .await
    .map_err(|error| {
        let text = error.to_string();
        if text.contains("failed (exit 2)")
            && (text.contains("--require-dashboard-protocol") || text.contains("--channel"))
        {
            manual()
        } else {
            error
        }
    })?;
    ensure_remote_host(ssh, &before.path, paths, Some(&live.instance_id)).await?;

    match probe_remote_orx_path(ssh, &before.path).await? {
        RemoteOrxProbe::Trusted(updated)
            if updated.version == before.version && updated.build_id == before.build_id =>
        {
            Err(anyhow!(
                "An update for the OpenResearch desktop app on '{host}' was staged, but the older \
                 running host did not install it on restart. Restart OpenResearch on '{host}', \
                 then reconnect."
            ))
        }
        RemoteOrxProbe::Trusted(updated) => Ok(updated),
        RemoteOrxProbe::Rejected(rejection) => Err(remote_orx_rejection_error(&host, &rejection)),
        RemoteOrxProbe::Missing => Err(anyhow!(
            "After restarting to install the desktop app update, no working OpenResearch binary \
             was found at {} on '{host}'.",
            before.path
        )),
    }
}

async fn update_desktop_app(
    target: &SshTarget,
    host: &str,
    expected_instance: Option<&str>,
    stops: RestartReq,
) -> Result<()> {
    let (mut ssh, paths, orx) = tokio::time::timeout(PREPARE_TIMEOUT, async {
        let mut ssh = Session::open(target, host, None, PREPARE_TIMEOUT).await?;
        let (mut paths, found) = discover(&mut ssh, true).await?;
        let orx = found
            .filter(|orx| is_desktop_app_path(&orx.path))
            .ok_or_else(|| anyhow!("OpenResearch on '{host}' is already up to date."))?;
        paths.binary = orx.path.clone();
        Ok::<_, system::error::Error>((ssh, paths, orx))
    })
    .await
    .map_err(|_| anyhow!("Timed out checking OpenResearch on '{host}'."))??;

    tokio::time::timeout(INSTALL_TIMEOUT, async {
        let (orx, staged) = update_desktop_remote_orx(&mut ssh, &paths, &orx.path, false).await?;
        if staged {
            restart_into_staged_update(&mut ssh, &paths, orx, expected_instance, None, stops)
                .await?;
            return ssh.quit().await;
        }

        let running = remote_host_status(&mut ssh, &orx.path, &paths)
            .await?
            .filter(|running| {
                orx.protocol == Some(DASHBOARD_PROTOCOL) && candidate_is_newer(&orx, running)
            })
            .ok_or_else(|| anyhow!("OpenResearch on '{host}' found no update it can install."))?;
        let instance = expected_instance.unwrap_or(&running.instance_id);
        restart_host(&mut ssh, &orx, &paths, instance, stops).await?;
        ssh.quit().await
    })
    .await
    .map_err(|_| anyhow!("Timed out updating OpenResearch on '{host}'."))?
}

async fn outdated_host(
    laptop: &dyn Laptop,
    ssh: &mut Session,
    remote_orx: &RemoteOrx,
    paths: &RemoteInstallPaths,
) -> Result<Option<HostDescriptor>> {
    Ok(remote_host_status(ssh, &remote_orx.path, paths)
        .await?
        .filter(|running| {
            compare_build(laptop, &running.version, running.build_id.as_deref()) == Build::Older
                && candidate_is_newer(remote_orx, running)
        }))
}

#[derive(Debug)]
struct RestartRefused(String);

impl std::fmt::Display for RestartRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for RestartRefused {}

async fn restart_host(
    ssh: &mut Session,
    remote_orx: &RemoteOrx,
    paths: &RemoteInstallPaths,
    instance: &str,
    stops: RestartReq,
) -> Result<HostDescriptor> {
    restart_host_for_protocol(ssh, remote_orx, paths, instance, None, None, stops).await?;
    let running = ensure_remote_host(ssh, &remote_orx.path, paths, Some(instance)).await?;
    if running.instance_id != instance || running.dashboard_protocol != DASHBOARD_PROTOCOL {
        return Err(anyhow!(
            "OpenResearch on '{0}' didn't restart into the installed version. Restart OpenResearch on '{0}', then reconnect.",
            ssh.host
        ));
    }
    Ok(running)
}

async fn restart_host_for_protocol(
    ssh: &mut Session,
    remote_orx: &RemoteOrx,
    paths: &RemoteInstallPaths,
    instance: &str,
    required_protocol: Option<u32>,
    channel: Option<&str>,
    stops: RestartReq,
) -> Result<()> {
    let mut operation = format!(
        "restart --expected-instance {}",
        system::process::sh_quote(instance)
    );
    if let Some(protocol) = required_protocol {
        operation.push_str(&format!(" --require-dashboard-protocol {protocol}"));
    }
    if let Some(channel) = channel {
        operation.push_str(&format!(
            " --channel {}",
            system::process::sh_quote(channel)
        ));
    }
    if stops.stop_agents {
        operation.push_str(" --stop-agents");
    }
    if stops.stop_sessions {
        operation.push_str(" --stop-sessions");
    }

    ssh.run(
        Record::Restart,
        &remote_host_cmd(&remote_orx.path, paths, &operation)?,
    )
    .await
    .map(drop)
    .map_err(|error| {
        let text = error.to_string();
        match text.find(RESTART_REFUSED) {
            Some(at) => system::error::Error::new(RestartRefused(text[at..].to_string())),
            None => error,
        }
    })
}

pub(super) async fn update_saved_remote(
    laptop: &dyn Laptop,
    host: &str,
    expected_instance: Option<&str>,
    stops: RestartReq,
) -> Result<bool> {
    let target = parse_remote_target(host);
    let (mut ssh, mut paths, before) = tokio::time::timeout(PREPARE_TIMEOUT, async {
        let mut ssh = Session::open(&target, host, None, PREPARE_TIMEOUT).await?;
        let (paths, before) = discover(&mut ssh, true).await?;
        Ok::<_, system::error::Error>((ssh, paths, before))
    })
    .await
    .map_err(|_| anyhow!("Timed out checking OpenResearch on '{host}'."))??;
    let Some(before) = before.filter(|orx| !is_desktop_app_path(&orx.path)) else {
        ssh.quit().await?;
        return Ok(false);
    };
    paths.binary = before.path.clone();
    let after =
        match install_matching_build(laptop, &mut ssh, &paths, None, Some(before.clone()), stops)
            .await
        {
            Err(error) if error.is::<RemoteNewer>() => {
                ssh.quit().await?;
                return Ok(false);
            }
            result => result?,
        };
    let changed = after.version != before.version || after.build_id != before.build_id;
    tokio::time::timeout(PREPARE_TIMEOUT, async {
        let running = outdated_host(laptop, &mut ssh, &after, &paths).await?;
        if let Some(ref live) = running {
            let instance = expected_instance.unwrap_or(&live.instance_id);
            restart_host(&mut ssh, &after, &paths, instance, stops).await?;
        }
        ssh.quit().await?;
        Ok(changed || running.is_some())
    })
    .await
    .map_err(|_| anyhow!("Timed out restarting OpenResearch on '{host}'."))?
}

pub(super) async fn install_and_connect(
    session: Arc<RemoteSession>,
    requested: Option<RemoteInstallPathsInfo>,
    stops: RestartReq,
) -> Result<RemoteSessionInfo> {
    let _operation = session.operation.lock().await;
    let (previous, gated_binary, host) = {
        let info = session.info.read().await;
        (
            info.status,
            info.install_paths
                .as_ref()
                .map(|paths| paths.binary.clone()),
            info.host.clone(),
        )
    };
    let update_binary = match previous {
        RemoteSessionStatus::NeedsInstall => None,
        RemoteSessionStatus::NeedsUpdate => Some(gated_binary.ok_or_else(|| {
            anyhow!("Reconnect to check the remote install path before updating.")
        })?),
        _ => return Ok(session.info.read().await.clone()),
    };
    if update_binary.is_none() && requested.is_none() {
        return Err(anyhow!("Choose where to install OpenResearch on '{host}'."));
    }
    let generation = advance_generation(&session, false);
    if !set_session_state_if_current(&session, generation, RemoteSessionStatus::Applying, None)
        .await
    {
        return Ok(session.info.read().await.clone());
    }
    let expected = session.expected_instance.read().unwrap().clone();
    let result = async {
        let (mut ssh, current) = tokio::time::timeout(PREPARE_TIMEOUT, async {
            let mut ssh = Session::open(&session.target, &host, None, PREPARE_TIMEOUT).await?;
            let (paths, _) = discover(&mut ssh, false).await?;
            Ok::<_, system::error::Error>((ssh, paths))
        })
        .await
        .map_err(|_| anyhow!("Timed out reading OpenResearch paths on '{host}'."))??;
        let paths = install_paths_for_request(current, requested, update_binary)?;
        let remote_orx = install_matching_build(
            &*session.laptop,
            &mut ssh,
            &paths,
            expected.as_deref(),
            None,
            stops,
        )
        .await?;
        Ok::<_, system::error::Error>((ssh, paths, remote_orx))
    }
    .await;
    let (mut ssh, paths, remote_orx) = match result {
        Ok(result) => result,
        Err(error) => {
            let refused = error.downcast_ref::<RestartRefused>().is_some();
            fail_session_if_current(&session, generation, &error, |info| {
                if refused {
                    info.status = RemoteSessionStatus::NeedsUpdate;
                } else {
                    info.install_paths = None;
                }
            })
            .await;
            return Err(error);
        }
    };
    if !update_session_if_current(&session, generation, |info| info.install_paths = None).await {
        return Ok(session.info.read().await.clone());
    }
    let result = tokio::time::timeout(PREPARE_TIMEOUT, async {
        let descriptor = if let Some(running) =
            outdated_host(&*session.laptop, &mut ssh, &remote_orx, &paths).await?
        {
            set_session_state_if_current(
                &session,
                generation,
                RemoteSessionStatus::Restarting,
                None,
            )
            .await;
            let instance = expected.as_deref().unwrap_or(&running.instance_id);
            restart_host(&mut ssh, &remote_orx, &paths, instance, stops).await?
        } else {
            ensure_remote_host(&mut ssh, &remote_orx.path, &paths, expected.as_deref()).await?
        };
        ssh.quit().await?;
        Ok(descriptor)
    })
    .await
    .map_err(|_| anyhow!("Timed out starting OpenResearch on '{host}'."))
    .and_then(|result| result);
    let descriptor = match result {
        Ok(descriptor) => descriptor,
        Err(error) => {
            let error_text = error.to_string();
            let refused = error.downcast_ref::<RestartRefused>().is_some();
            update_session_if_current(&session, generation, |info| {
                info.status = if refused {
                    RemoteSessionStatus::NeedsUpdate
                } else {
                    RemoteSessionStatus::Disconnected
                };
                info.install_paths = refused.then(|| (&paths).into());
                info.can_start_new_host = can_start_new_host(&error_text, expected.is_some());
                info.error = Some(error_text);
            })
            .await;
            return Err(error);
        }
    };
    if !set_expected_instance_if_current(&session, generation, descriptor.instance_id.clone()) {
        return Ok(session.info.read().await.clone());
    }
    update_session_if_current(&session, generation, |info| {
        info.set_build(&descriptor.version, descriptor.build_id.as_deref());
    })
    .await;
    start_connection(
        session.clone(),
        remote_orx,
        paths,
        descriptor,
        generation,
        false,
    )
    .await;
    Ok(session.info.read().await.clone())
}
