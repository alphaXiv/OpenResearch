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
        let name = tokio::task::spawn_blocking(move || system::process::file_manager_name(&locale))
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
        if !cx.state.mode.app_window {
            return Err(not_found("route"));
        }
        Ok(AppWindowBusy {
            busy: cx.state.runs.busy().await?,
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
        if !cx.state.mode.app_window {
            return Err(not_found("route"));
        }
        let runs = cx.state.runs;
        tokio::spawn(async move {
            runs.force_stop_runs(Duration::from_secs(10)).await;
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
        if !cx.state.mode.headless {
            return Err(not_found("route"));
        }
        let stopping = stop_admitting_if_idle(&cx.state.runs).await?;
        if stopping {
            eprintln!("orx up: stopping for `orx delete`");
            SHUTDOWN_REQUESTED.notify_one();
        }
        Ok(HeadlessStopping { stopping })
    }
}
