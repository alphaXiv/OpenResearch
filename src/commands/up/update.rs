use super::*;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/update", get(update_status))
        .route("/api/update/notes", get(update_notes))
        .route("/api/update/apply", post(apply_update))
        .route("/api/update/restart", post(restart_after_update))
        .route("/api/update/auto", post(set_auto_update))
        .route("/api/update/channel", post(set_update_channel))
        .route("/api/update/install-cli", post(install_cli))
}

async fn update_status() -> ApiResult {
    tokio::task::spawn_blocking(|| Ok(Json(json!(updates::status()))))
        .await
        .map_err(|e| ApiError::from(anyhow!("update status task failed: {e}")))?
}

async fn update_notes() -> ApiResult {
    Ok(Json(json!(updates::fetch_build_notes().await?)))
}

#[derive(Deserialize)]
struct SetAutoUpdateReq {
    enabled: bool,
}

async fn set_auto_update(Json(req): Json<SetAutoUpdateReq>) -> ApiResult {
    let enabled = req.enabled;
    tokio::task::spawn_blocking(move || {
        crate::config::set_auto_update_enabled(enabled)
            .map_err(|e| ApiError::from(anyhow!("could not save the auto-update setting: {e}")))?;
        Ok(Json(json!(updates::status())))
    })
    .await
    .map_err(|e| ApiError::from(anyhow!("auto-update task failed: {e}")))?
}

#[derive(Deserialize)]
struct SetUpdateChannelReq {
    channel: updates::ReleaseChannel,
}

async fn set_update_channel(Json(req): Json<SetUpdateChannelReq>) -> ApiResult {
    if !updates::current_channel().is_ok_and(|channel| channel.has_release_channels()) {
        return Err(bad_request(
            "Update channels are available for desktop apps.",
        ));
    }
    tokio::task::spawn_blocking(move || {
        let path = updates::updater_lock_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| ApiError::from(anyhow!(e)))?;
        }
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path)
            .map_err(|e| ApiError::from(anyhow!(e)))?;
        let mut lock = fd_lock::RwLock::new(file);
        let _guard = lock.try_write().map_err(|_| {
            ApiError(
                StatusCode::CONFLICT,
                "An update is in progress. Try again when it finishes.".into(),
            )
        })?;
        if req.channel != crate::telemetry::update_channel() {
            if updates::channel_change_blocked_by_installed() {
                return Err(ApiError(
                    StatusCode::CONFLICT,
                    "An update is already installed. Restart OpenResearch before changing channels."
                        .into(),
                ));
            }
            updates::clear_deferred_update();
        }
        crate::telemetry::set_update_channel(req.channel)
            .map_err(|e| ApiError::from(anyhow!("could not save update channel: {e}")))
    })
    .await
    .map_err(|e| ApiError::from(anyhow!("update channel task failed: {e}")))??;
    updates::periodic_update_pass().await;
    Ok(Json(json!(updates::status())))
}

async fn apply_update() -> ApiResult {
    updates::apply_now(true).await?;
    Ok(Json(json!(updates::status())))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RestartReq {
    stop_agents: bool,
}

async fn restart_after_update(
    State(state): State<AppState>,
    req: Option<Json<RestartReq>>,
) -> ApiResult {
    let stop_agents = req.is_some_and(|Json(req)| req.stop_agents);
    let status = tokio::task::spawn_blocking(updates::status)
        .await
        .map_err(|e| ApiError::from(anyhow!("update status task failed: {e}")))?;
    let Some(version) = status.installed_version else {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "no newer orx is installed to restart into".into(),
        ));
    };
    let mut began = Err("");
    for _ in 0..10 {
        began = begin_restart(&state, 1, stop_agents).await;
        if began.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    if let Err(blocked) = began {
        return Err(ApiError(
            StatusCode::CONFLICT,
            format!("OpenResearch can't restart yet: {blocked} Try again once it finishes."),
        ));
    }
    let restart = state.restart.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(250)).await;
        restart.notify_one();
    });
    Ok(Json(json!({ "restarting": true, "version": version })))
}

#[derive(Deserialize)]
struct InstallCliReq {
    #[serde(default)]
    force: bool,
}

async fn install_cli(Json(req): Json<InstallCliReq>) -> ApiResult {
    let installed =
        tokio::task::spawn_blocking(move || crate::commands::install_cli::install(req.force))
            .await
            .map_err(|e| ApiError::from(anyhow!("install-cli task failed: {e}")))??;
    Ok(Json(json!({
        "link": installed.link.to_string_lossy(),
        "dir": installed.link.parent().unwrap_or(&installed.link).to_string_lossy(),
        "target": installed.target.to_string_lossy(),
        "onPath": installed.on_path,
        "alreadyCurrent": installed.already_current,
    })))
}
