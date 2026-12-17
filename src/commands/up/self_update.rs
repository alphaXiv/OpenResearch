use super::*;

pub(super) struct GetUpdateStatus;

impl command::Command for GetUpdateStatus {
    const NAME: &'static str = "update.status";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/update";
    type Path = ();
    type Input = ();
    type Output = updates::UpdateStatus;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        _: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<updates::UpdateStatus, ApiError> {
        tokio::task::spawn_blocking(updates::status)
            .await
            .map_err(|e| ApiError::from(anyhow!("update status task failed: {e}")))
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct SetAutoUpdateReq {
    enabled: bool,
}

pub(super) struct SetAutoUpdate;

impl command::Command for SetAutoUpdate {
    const NAME: &'static str = "update.auto";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/update/auto";
    type Path = ();
    type Input = SetAutoUpdateReq;
    type Output = updates::UpdateStatus;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        _: command::Cx,
        (): (),
        req: SetAutoUpdateReq,
    ) -> std::result::Result<updates::UpdateStatus, ApiError> {
        let enabled = req.enabled;
        tokio::task::spawn_blocking(move || {
            system::settings::update(|settings| settings.auto_update = Some(enabled)).map_err(
                |e| ApiError::from(anyhow!("could not save the auto-update setting: {e}")),
            )?;
            Ok(updates::status())
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("auto-update task failed: {e}")))?
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct SetUpdateChannelReq {
    channel: system::settings::ReleaseChannel,
}

pub(super) struct SetUpdateChannel;

impl command::Command for SetUpdateChannel {
    const NAME: &'static str = "update.channel";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/update/channel";
    type Path = ();
    type Input = SetUpdateChannelReq;
    type Output = updates::UpdateStatus;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        _: command::Cx,
        (): (),
        req: SetUpdateChannelReq,
    ) -> std::result::Result<updates::UpdateStatus, ApiError> {
        if !updates::current_channel()
            .is_ok_and(crate::updates::InstallChannel::has_release_channels)
        {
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
            if req.channel != account::updates::update_channel() {
                if updates::channel_change_blocked_by_installed() {
                    return Err(ApiError(
                    StatusCode::CONFLICT,
                    "An update is already installed. Restart OpenResearch before changing channels."
                        .into(),
                ));
                }
                updates::clear_deferred_update();
            }
            system::settings::update(|settings| settings.set_update_channel(req.channel))
                .map_err(|e| ApiError::from(anyhow!("could not save update channel: {e}")))
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("update channel task failed: {e}")))??;
        updates::periodic_update_pass().await;
        Ok(updates::status())
    }
}

pub(super) struct ApplyUpdate;

impl command::Command for ApplyUpdate {
    const NAME: &'static str = "update.apply";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/update/apply";
    type Path = ();
    type Input = ();
    type Output = updates::UpdateStatus;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        _: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<updates::UpdateStatus, ApiError> {
        updates::apply_now(true).await?;
        Ok(updates::status())
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct RestartReq {
    stop_agents: bool,
}

pub(super) struct RestartAfterUpdate;

#[derive(Serialize, schemars::JsonSchema)]
pub(super) struct Restarting {
    restarting: bool,
    version: String,
}

impl command::Command for RestartAfterUpdate {
    const NAME: &'static str = "update.restart";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/update/restart";
    type Path = ();
    type Input = Option<RestartReq>;
    type Output = Restarting;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        cx: command::Cx,
        (): (),
        req: Option<RestartReq>,
    ) -> std::result::Result<Restarting, ApiError> {
        let state = cx.state;
        let stop_agents = req.is_some_and(|req| req.stop_agents);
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
        let restart = state.lifecycle.restart.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(250)).await;
            restart.notify_one();
        });
        Ok(Restarting {
            restarting: true,
            version,
        })
    }
}
