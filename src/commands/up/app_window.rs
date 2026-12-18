use super::*;

pub(super) struct FileManager;

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct FileManagerInput {
    locale: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub(super) struct FileManagerOutput {
    os: &'static str,
    name: Option<String>,
}

impl command::Command for FileManager {
    const NAME: &'static str = "fileManager";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/file-manager";
    type Path = ();
    type Input = FileManagerInput;
    type Output = FileManagerOutput;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        _: command::Cx,
        (): (),
        input: FileManagerInput,
    ) -> std::result::Result<FileManagerOutput, ApiError> {
        let locale = input.locale.unwrap_or_default();
        let name = tokio::task::spawn_blocking(move || system::editors::file_manager_name(&locale))
            .await
            .ok()
            .flatten();
        Ok(FileManagerOutput {
            os: std::env::consts::OS,
            name,
        })
    }
}

pub(crate) struct AppWindowState;
pub(crate) struct QuitAppWindow;
pub(crate) struct StopHeadlessIfIdle;

#[derive(Serialize, schemars::JsonSchema)]
pub(crate) struct AppWindowBusy {
    busy: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
pub(crate) struct HeadlessStopping {
    stopping: bool,
}

static QUIT_HAD_WORK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(super) fn quit_had_work() -> bool {
    QUIT_HAD_WORK.load(std::sync::atomic::Ordering::SeqCst)
}

impl command::Command for AppWindowState {
    const NAME: &'static str = "appWindow.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/app-window";
    type Path = ();
    type Input = ();
    type Output = AppWindowBusy;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        cx: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<AppWindowBusy, ApiError> {
        if !cx.state.app_window {
            return Err(not_found("route"));
        }
        Ok(AppWindowBusy {
            busy: api_v2::busy().await?
                || cx
                    .state
                    .remote_auth
                    .as_ref()
                    .is_some_and(|auth| auth.attachment_count() > 0),
        })
    }
}

impl command::Command for QuitAppWindow {
    const NAME: &'static str = "appWindow.quit";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/app-window/quit";
    type Path = ();
    type Input = ();
    type Output = ();
    type Error = ApiError;
    type Cx = command::Cx;

    fn status(_: &()) -> StatusCode {
        StatusCode::NO_CONTENT
    }

    async fn handle(cx: command::Cx, (): (), (): ()) -> std::result::Result<(), ApiError> {
        if !cx.state.app_window {
            return Err(not_found("route"));
        }
        let had_work = match api_v2::installed() {
            Ok(api) => match api.pending_work().await {
                Ok(work) => {
                    !work.agents.is_empty() || !work.runs.is_empty() || !work.sessions.is_empty()
                }
                Err(_) => true,
            },
            Err(_) => true,
        };
        QUIT_HAD_WORK.store(had_work, std::sync::atomic::Ordering::SeqCst);
        tokio::spawn(async {
            api_v2::force_stop_runs().await;
            SHUTDOWN_REQUESTED.notify_one();
        });
        Ok(())
    }
}

impl command::Command for StopHeadlessIfIdle {
    const NAME: &'static str = "headless.stopIfIdle";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/headless/stop-if-idle";
    type Path = ();
    type Input = ();
    type Output = HeadlessStopping;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        cx: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<HeadlessStopping, ApiError> {
        if !cx.state.headless {
            return Err(not_found("route"));
        }
        let stopping = stop_admitting_if_idle(api_v2::installed()?).await?;
        if stopping {
            eprintln!("orx up: stopping for `orx delete`");
            SHUTDOWN_REQUESTED.notify_one();
        }
        Ok(HeadlessStopping { stopping })
    }
}
