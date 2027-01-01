use system::settings::DataDirMove;

use super::*;

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct DataDirSettings {
    current: String,
    default_path: String,
    is_default: bool,
    source: system::paths::DataDirSource,
    last_move: Option<DataDirMove>,
}

fn data_dir_json(lifecycle: &Lifecycle) -> Result<DataDirSettings> {
    use system::paths::DataDirSource;
    let running = || lifecycle.data_dir_move_in_progress.load(Ordering::SeqCst);
    let was_running = running();
    let mut last_move = system::settings::read()?.last_move();
    if matches!(last_move, Some(DataDirMove::Moving { .. })) && !was_running && !running() {
        last_move = Some(DataDirMove::Failed {
            error: "The move stopped, but orx could not save why.".into(),
        });
    }
    let current = system::paths::data_dir();
    let default = system::paths::default_data_dir();
    let source = system::paths::data_dir_source();
    Ok(DataDirSettings {
        current: current.to_string_lossy().into_owned(),
        default_path: default.to_string_lossy().into_owned(),
        is_default: matches!(source, DataDirSource::Xdg | DataDirSource::Default),
        source,
        last_move,
    })
}

pub(super) struct GetDataDir;

impl command::Command for GetDataDir {
    const NAME: &'static str = "settings.dataDir.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/settings/data-dir";
    type Path = ();
    type Input = ();
    type Output = DataDirSettings;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        cx: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<DataDirSettings, ApiError> {
        Ok(
            tokio::task::spawn_blocking(move || data_dir_json(&cx.state.lifecycle))
                .await
                .map_err(|e| anyhow!("data-dir task failed: {e}"))??,
        )
    }
}

pub(super) struct DismissDataDirMove;

impl command::Command for DismissDataDirMove {
    const NAME: &'static str = "settings.dataDir.dismissMove";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/settings/data-dir/move/dismiss";
    type Path = ();
    type Input = ();
    type Output = DataDirSettings;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        cx: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<DataDirSettings, ApiError> {
        Ok(tokio::task::spawn_blocking(move || {
            let lifecycle = &cx.state.lifecycle;
            system::settings::update(|settings| {
                if !lifecycle.data_dir_move_in_progress.load(Ordering::SeqCst) {
                    settings.set_last_move(None);
                }
            })?;
            data_dir_json(lifecycle)
        })
        .await
        .map_err(|e| anyhow!("data-dir task failed: {e}"))??)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct DataDirReq {
    path: String,
}

fn ensure_not_env_forced() -> std::result::Result<(), ApiError> {
    if system::paths::data_dir_source() == system::paths::DataDirSource::Env {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "The data directory is pinned by the ORX_DATA_DIR environment \
             variable, which overrides this setting. Unset it to choose a path here."
                .into(),
        ));
    }
    Ok(())
}

pub(super) struct ValidateDataDir;

#[derive(Serialize, schemars::JsonSchema)]
#[serde(untagged, rename_all_fields = "camelCase")]
pub(super) enum DataDirValidation {
    Ready {
        ok: bool,
        tree_bytes: u64,
        free_bytes: Option<u64>,
        same_filesystem: bool,
    },
    Refused {
        ok: bool,
        error: String,
    },
}

impl command::Command for ValidateDataDir {
    const NAME: &'static str = "settings.dataDir.validate";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/settings/data-dir/validate";
    type Path = ();
    type Input = DataDirReq;
    type Output = DataDirValidation;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        _: command::Cx,
        (): (),
        req: DataDirReq,
    ) -> std::result::Result<DataDirValidation, ApiError> {
        use crate::local::datadir::TargetIntent;
        let path = req.path.trim().to_string();
        if path.is_empty() {
            return Err(bad_request("path is required"));
        }
        tokio::task::spawn_blocking(move || {
            match crate::local::datadir::validate_target(
                std::path::Path::new(&path),
                TargetIntent::Move,
            ) {
                Ok(report) => DataDirValidation::Ready {
                    ok: true,
                    tree_bytes: report.tree_bytes,
                    free_bytes: report.free_bytes,
                    same_filesystem: report.same_filesystem,
                },
                Err(e) => DataDirValidation::Refused {
                    ok: false,
                    error: e.to_string(),
                },
            }
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("validate task failed: {e}")))
    }
}

pub(super) struct SetDataDir;

impl command::Command for SetDataDir {
    const NAME: &'static str = "settings.dataDir.set";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/settings/data-dir";
    type Path = ();
    type Input = DataDirReq;
    type Output = DataDirSettings;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        cx: command::Cx,
        (): (),
        req: DataDirReq,
    ) -> std::result::Result<DataDirSettings, ApiError> {
        let state = cx.state;
        use crate::local::datadir::TargetIntent;
        state.lifecycle.reject_if_moving()?;
        ensure_not_env_forced()?;
        let path = req.path.trim().to_string();
        if path.is_empty() {
            return Err(bad_request("path is required"));
        }
        let validate_path = path.clone();
        tokio::task::spawn_blocking(move || {
            crate::local::datadir::validate_target(
                std::path::Path::new(&validate_path),
                TargetIntent::Set,
            )
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("validate task failed: {e}")))?
        .map_err(bad_request)?;

        let lock_path = std::path::PathBuf::from(&path);
        let next_lock = tokio::task::spawn_blocking(move || DashboardLock::acquire(&lock_path))
            .await
            .map_err(|e| ApiError::from(anyhow!("dashboard lock task failed: {e}")))?
            .map_err(|error| ApiError(StatusCode::CONFLICT, error.to_string()))?;

        agents::shutdown().await;
        tokio::task::spawn_blocking(move || {
            system::settings::update(|settings| settings.set_data_dir(Some(path)))
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("settings task failed: {e}")))??;
        state
            .lifecycle
            .dashboard_locks
            .lock()
            .unwrap()
            .push(next_lock);
        agents::shutdown().await;
        state.lifecycle.reopen.store(true, Ordering::SeqCst);
        state.lifecycle.restart.notify_one();
        Ok(data_dir_json(&state.lifecycle)?)
    }
}

pub(super) struct MoveDataDir;

#[derive(Serialize, schemars::JsonSchema)]
pub(super) struct MoveStarted {
    started: bool,
}

impl command::Command for MoveDataDir {
    const NAME: &'static str = "settings.dataDir.move";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/settings/data-dir/move";
    type Path = ();
    type Input = DataDirReq;
    type Output = MoveStarted;
    type Error = ApiError;
    type Cx = command::Cx;

    fn status(_: &MoveStarted) -> StatusCode {
        StatusCode::ACCEPTED
    }

    async fn handle(
        cx: command::Cx,
        (): (),
        req: DataDirReq,
    ) -> std::result::Result<MoveStarted, ApiError> {
        move_data_dir(cx.state, req).await
    }
}

async fn move_data_dir(
    state: Server,
    req: DataDirReq,
) -> std::result::Result<MoveStarted, ApiError> {
    use crate::local::datadir::TargetIntent;
    use std::sync::atomic::Ordering;

    ensure_not_env_forced()?;
    let path = req.path.trim().to_string();
    if path.is_empty() {
        return Err(bad_request("path is required"));
    }

    if state
        .lifecycle
        .data_dir_move_in_progress
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "A data-directory move is already in progress.".into(),
        ));
    }
    let held = Hold::session(PendingSession::new(SessionKind::DataDirectoryMove, None));

    let release = |state: &Server| {
        state
            .lifecycle
            .data_dir_move_in_progress
            .store(false, Ordering::SeqCst);
        state.harnesses.flush_disk_cache();
    };

    let data_dir_guard = state.lifecycle.data_dir_gate.clone().lock_owned().await;
    let source_data_dir = system::paths::data_dir();
    let move_token = uuid::Uuid::new_v4().to_string();
    if let Err(error) = ssh::service::shutdown_idle().await {
        release(&state);
        return Err(ApiError(StatusCode::CONFLICT, error.to_string()));
    }
    let (move_store, move_lock) = match Store::open().and_then(|store| {
        let lock = system::lock::acquire_data_dir_move_lock()?;
        Ok((store, lock))
    }) {
        Ok(claim) => claim,
        Err(_) => {
            release(&state);
            return Err(ApiError(
                StatusCode::CONFLICT,
                "Another dashboard is moving or cleaning up the data directory; retry shortly."
                    .into(),
            ));
        }
    };
    let leases = state.lifecycle.leases.clone();
    let move_claimed = leases
        .at(move_store.data_dir())
        .claim_data_dir_move(&move_token, &state.turns.state().held_leases())
        .unwrap_or(false);
    if !move_claimed {
        release(&state);
        return Err(ApiError(
            StatusCode::CONFLICT,
            "Can't move while another dashboard has an active chat turn or storage move.".into(),
        ));
    }

    let release_move_claim = |token: &str| {
        let _ = leases
            .at(&system::paths::data_dir())
            .release_data_dir_move(token);
    };

    let busy = state.turns.busy().await;
    let counted = tokio::task::spawn_blocking(crate::commands::remote_host::active_run_count)
        .await
        .map_err(system::error::Error::from)
        .and_then(|count| count);
    let active_runs = match counted {
        Ok(count) => count,
        Err(error) => {
            release_move_claim(&move_token);
            release(&state);
            return Err(ApiError::from(error.context(
                "Could not check for running experiments, so the data folder was not moved",
            )));
        }
    };
    let active_operations = state.lifecycle.projects.operation_count();
    if !busy.is_empty() || active_runs > 0 || active_operations > 0 {
        release_move_claim(&move_token);
        release(&state);
        return Err(ApiError(
            StatusCode::CONFLICT,
            format!(
                "Can't move while work is in progress ({} active chat turn(s), \
                 {active_runs} active run(s), {active_operations} project operation(s)). \
                 Finish or stop them, then retry.",
                busy.len()
            ),
        ));
    }

    let entries = match keeper_client::entries() {
        Ok(entries) => entries,
        Err(error) => {
            release_move_claim(&move_token);
            release(&state);
            return Err(ApiError::from(error));
        }
    };
    let terminals = entries
        .into_iter()
        .filter(|entry| {
            use keeper_client::{Liveness, Owner, Record};
            entry.liveness != Liveness::Dead
                && matches!(
                    entry.owner,
                    Record::Known(Owner::Terminal { .. }) | Record::Unreadable
                )
        })
        .count();
    if terminals > 0 {
        release_move_claim(&move_token);
        release(&state);
        return Err(ApiError(
            StatusCode::CONFLICT,
            format!(
                "Can't move while project terminals are open ({terminals} open). \
                 Close them, then retry."
            ),
        ));
    }

    let vpath = path.clone();
    let validated = tokio::task::spawn_blocking(move || {
        crate::local::datadir::validate_target(std::path::Path::new(&vpath), TargetIntent::Move)
    })
    .await;
    match validated {
        Ok(Ok(_)) => {}
        Ok(Err(e)) => {
            release_move_claim(&move_token);
            release(&state);
            return Err(bad_request(e));
        }
        Err(e) => {
            release_move_claim(&move_token);
            release(&state);
            return Err(ApiError::from(anyhow!("validate task failed: {e}")));
        }
    }

    let lock_target = std::path::PathBuf::from(&path);
    let next_lock =
        match tokio::task::spawn_blocking(move || DashboardLock::acquire(&lock_target)).await {
            Ok(Ok(lock)) => lock,
            Ok(Err(error)) => {
                release_move_claim(&move_token);
                release(&state);
                return Err(ApiError(StatusCode::CONFLICT, error.to_string()));
            }
            Err(error) => {
                release_move_claim(&move_token);
                release(&state);
                return Err(ApiError::from(anyhow!(
                    "dashboard lock task failed: {error}"
                )));
            }
        };

    let target = std::path::PathBuf::from(path);
    if let Err(error) = crate::local::datadir::record_move(&source_data_dir, &target, false) {
        release_move_claim(&move_token);
        release(&state);
        return Err(ApiError::from(error));
    }

    let events = state.events.clone();
    agents::shutdown().await;
    state.turns.stop_kept_for_data_dir_move().await;

    state.harnesses.wait_persist_idle();
    let harnesses = state.harnesses.clone();
    let flag = state.lifecycle.data_dir_move_in_progress.clone();
    let dashboard_locks = state.lifecycle.dashboard_locks.clone();
    let (restart, reopen) = (
        state.lifecycle.restart.clone(),
        state.lifecycle.reopen.clone(),
    );
    tokio::spawn(async move {
        let _held = held;
        let _data_dir_guard = data_dir_guard;
        use crate::local::datadir::MoveProgress;
        let events_for_progress = events.clone();
        let last = std::sync::Mutex::new(0i64);
        let on_progress = move |p: MoveProgress| {
            let now = system::now_ms();
            let mut guard = last.lock().unwrap();
            let is_edge = p.copied_bytes == 0 || p.copied_bytes >= p.total_bytes;
            if is_edge || now - *guard >= 120 {
                *guard = now;
                events_for_progress.emit(UiEvent::DataDirMoveProgress(p));
            }
        };
        let target_for_move = target.clone();
        let source_locks = std::mem::take(&mut *dashboard_locks.lock().unwrap());
        let finished = tokio::task::spawn_blocking(move || {
            let locks = (source_locks, next_lock, move_lock);
            let result = crate::local::datadir::move_data_dir(target_for_move, on_progress);
            let moved = result.is_ok()
                || system::settings::read().is_ok_and(|saved| saved.renamed_data_dir().is_some());
            (result, moved, locks)
        })
        .await;

        let fail = |error: String| {
            let saved = error.clone();
            if let Err(error) =
                system::settings::update(|settings| settings.fail_data_dir_move(saved))
            {
                eprintln!("orx up: could not save that the data folder move failed: {error}");
            }
            UiEvent::DataDirMoveError { error }
        };
        let (result, moved, _move_lock) = match finished {
            Ok((result, moved, (source_locks, next_lock, move_lock))) => {
                let mut held = dashboard_locks.lock().unwrap();
                held.extend(source_locks);
                if moved {
                    held.push(next_lock);
                }
                (result, moved, Some(move_lock))
            }
            Err(error) => (Err(anyhow!("move task panicked: {error}")), false, None),
        };
        if moved {
            agents::shutdown().await;
            reopen.store(true, Ordering::SeqCst);
        }
        let ended = match result {
            Ok(outcome) => UiEvent::DataDirMoveDone(outcome),
            Err(e) => fail(e.to_string()),
        };
        let _ = leases
            .at(&source_data_dir)
            .release_data_dir_move(&move_token);
        let _ = leases
            .at(&system::paths::data_dir())
            .release_data_dir_move(&move_token);
        flag.store(false, Ordering::SeqCst);
        events.emit(ended);
        harnesses.flush_disk_cache();
        if reopen.load(Ordering::SeqCst) {
            restart.notify_one();
        }
    });

    Ok(MoveStarted { started: true })
}
