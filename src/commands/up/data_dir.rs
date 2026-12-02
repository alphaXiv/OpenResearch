use super::*;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/settings/data-dir",
            get(data_dir_settings).post(set_data_dir),
        )
        .route("/api/settings/data-dir/validate", post(validate_data_dir))
        .route("/api/settings/data-dir/move", post(move_data_dir))
}

fn data_dir_json() -> Value {
    use crate::store::DataDirSource;
    let current = crate::store::data_dir();
    let default = crate::store::default_data_dir();
    let source = crate::store::data_dir_source();
    json!({
        "current": current.to_string_lossy(),
        "defaultPath": default.to_string_lossy(),
        "isDefault": matches!(source, DataDirSource::Xdg | DataDirSource::Default),
        "source": source,
    })
}

async fn data_dir_settings() -> ApiResult {
    tokio::task::spawn_blocking(|| Ok(Json(data_dir_json())))
        .await
        .map_err(|e| ApiError::from(anyhow!("data-dir task failed: {e}")))?
}

#[derive(Deserialize)]
struct DataDirReq {
    path: String,
}

fn ensure_not_env_forced() -> std::result::Result<(), ApiError> {
    if crate::store::data_dir_source() == crate::store::DataDirSource::Env {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "The data directory is pinned by the ORX_DATA_DIR environment \
             variable, which overrides this setting. Unset it to choose a path here."
                .into(),
        ));
    }
    Ok(())
}

async fn validate_data_dir(Json(req): Json<DataDirReq>) -> ApiResult {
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
            Ok(report) => Ok(Json(json!({
                "ok": true,
                "treeBytes": report.tree_bytes,
                "freeBytes": report.free_bytes,
                "sameFilesystem": report.same_filesystem,
            }))),
            Err(e) => Ok(Json(json!({ "ok": false, "error": e.to_string() }))),
        }
    })
    .await
    .map_err(|e| ApiError::from(anyhow!("validate task failed: {e}")))?
}

async fn set_data_dir(State(state): State<AppState>, Json(req): Json<DataDirReq>) -> ApiResult {
    use crate::local::datadir::TargetIntent;
    reject_if_moving(&state)?;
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

    state.chat.shutdown_harnesses().await;
    tokio::task::spawn_blocking(move || crate::config::set_settings_data_dir(Some(path)))
        .await
        .map_err(|e| ApiError::from(anyhow!("settings task failed: {e}")))??;
    state.dashboard_locks.lock().unwrap().push(next_lock);
    state.chat.shutdown_harnesses().await;
    state.reopen.store(true, Ordering::SeqCst);
    state.restart.notify_one();
    Ok(Json(data_dir_json()))
}

async fn move_data_dir(State(state): State<AppState>, Json(req): Json<DataDirReq>) -> Response {
    use crate::local::datadir::TargetIntent;
    use std::sync::atomic::Ordering;

    if let Err(e) = ensure_not_env_forced() {
        return e.into_response();
    }
    let path = req.path.trim().to_string();
    if path.is_empty() {
        return bad_request("path is required").into_response();
    }

    if state
        .data_dir_move_in_progress
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return ApiError(
            StatusCode::CONFLICT,
            "A data-directory move is already in progress.".into(),
        )
        .into_response();
    }

    let release = |state: &AppState| {
        state
            .data_dir_move_in_progress
            .store(false, Ordering::SeqCst);
    };

    let data_dir_guard = state.data_dir_gate.clone().lock_owned().await;
    let source_data_dir = crate::store::data_dir();
    let move_token = uuid::Uuid::new_v4().to_string();
    if let Err(error) = crate::jobs::ssh::service::shutdown_idle().await {
        release(&state);
        return ApiError(StatusCode::CONFLICT, error.to_string()).into_response();
    }
    let (move_store, move_lock) = match Store::open().and_then(|store| {
        let lock = store.acquire_data_dir_move_lock()?;
        Ok((store, lock))
    }) {
        Ok(claim) => claim,
        Err(_) => {
            release(&state);
            return ApiError(
                StatusCode::CONFLICT,
                "Another dashboard is moving or cleaning up the data directory; retry shortly."
                    .into(),
            )
            .into_response();
        }
    };
    let move_claimed = move_store
        .claim_data_dir_move(&move_token, &state.chat.held_turn_leases())
        .unwrap_or(false);
    if !move_claimed {
        release(&state);
        return ApiError(
            StatusCode::CONFLICT,
            "Can't move while another dashboard has an active chat turn or storage move.".into(),
        )
        .into_response();
    }

    let release_move_claim = |token: &str| {
        if let Ok(store) = Store::open() {
            let _ = store.release_data_dir_move(token);
        }
    };

    let busy = state.chat.busy_sessions().await;
    let active_runs = tokio::task::spawn_blocking(active_run_count)
        .await
        .unwrap_or(0);
    let active_operations = state.project_lifecycle.operation_count();
    if !busy.is_empty() || active_runs > 0 || active_operations > 0 {
        release_move_claim(&move_token);
        release(&state);
        return ApiError(
            StatusCode::CONFLICT,
            format!(
                "Can't move while work is in progress ({} active chat turn(s), \
                 {active_runs} active run(s), {active_operations} project operation(s)). \
                 Finish or stop them, then retry.",
                busy.len()
            ),
        )
        .into_response();
    }

    let entries = match crate::keep::entries() {
        Ok(entries) => entries,
        Err(error) => {
            release_move_claim(&move_token);
            release(&state);
            return ApiError::from(error).into_response();
        }
    };
    let terminals = entries
        .into_iter()
        .filter(|entry| {
            use crate::keep::{Liveness, Owner, Record};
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
        return ApiError(
            StatusCode::CONFLICT,
            format!(
                "Can't move while project terminals are open ({terminals} open). \
                 Close them, then retry."
            ),
        )
        .into_response();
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
            return bad_request(e).into_response();
        }
        Err(e) => {
            release_move_claim(&move_token);
            release(&state);
            return ApiError::from(anyhow!("validate task failed: {e}")).into_response();
        }
    }

    let lock_target = std::path::PathBuf::from(&path);
    let next_lock = match tokio::task::spawn_blocking(move || DashboardLock::acquire(&lock_target))
        .await
    {
        Ok(Ok(lock)) => lock,
        Ok(Err(error)) => {
            release_move_claim(&move_token);
            release(&state);
            return ApiError(StatusCode::CONFLICT, error.to_string()).into_response();
        }
        Err(error) => {
            release_move_claim(&move_token);
            release(&state);
            return ApiError::from(anyhow!("dashboard lock task failed: {error}")).into_response();
        }
    };

    let chat = state.chat.clone();
    chat.shutdown_harnesses().await;
    local::chat::stop_kept(
        |owner| !matches!(owner, Some(crate::keep::Owner::Terminal { .. })),
        "the data directory moved",
    )
    .await;

    let flag = state.data_dir_move_in_progress.clone();
    let dashboard_locks = state.dashboard_locks.clone();
    let (restart, reopen) = (state.restart.clone(), state.reopen.clone());
    let target = std::path::PathBuf::from(path);
    tokio::spawn(async move {
        let _data_dir_guard = data_dir_guard;
        let _move_lock = move_lock;
        use crate::local::datadir::MoveProgress;
        let chat_for_progress = chat.clone();
        let last = std::sync::Mutex::new(0i64);
        let on_progress = move |p: MoveProgress| {
            let now = crate::store::now_ms();
            let mut guard = last.lock().unwrap();
            let is_edge = p.copied_bytes == 0 || p.copied_bytes >= p.total_bytes;
            if is_edge || now - *guard >= 120 {
                *guard = now;
                chat_for_progress.emit_event("datadir.move.progress", json!(p));
            }
        };
        let target_for_move = target.clone();
        let result = tokio::task::spawn_blocking(move || {
            crate::local::datadir::move_data_dir(target_for_move, on_progress)
        })
        .await;

        match result {
            Ok(Ok(outcome)) => {
                dashboard_locks.lock().unwrap().push(next_lock);
                chat.shutdown_harnesses().await;
                chat.emit_event("datadir.move.done", json!(outcome));
                reopen.store(true, Ordering::SeqCst);
            }
            Ok(Err(e)) => chat.emit_event("datadir.move.error", json!({ "error": e.to_string() })),
            Err(e) => chat.emit_event(
                "datadir.move.error",
                json!({ "error": format!("move task panicked: {e}") }),
            ),
        }
        if source_data_dir.exists() {
            if let Ok(store) = Store::open_at(source_data_dir) {
                let _ = store.release_data_dir_move(&move_token);
            }
        }
        if let Ok(store) = Store::open() {
            let _ = store.release_data_dir_move(&move_token);
        }
        flag.store(false, Ordering::SeqCst);
        if reopen.load(Ordering::SeqCst) {
            restart.notify_one();
        }
    });

    (StatusCode::ACCEPTED, Json(json!({ "started": true }))).into_response()
}

fn active_run_count() -> usize {
    Store::open()
        .and_then(|s| s.count_active_runs())
        .unwrap_or(0)
}
