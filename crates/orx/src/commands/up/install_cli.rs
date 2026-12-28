use super::*;

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct InstallCliReq {
    #[serde(default)]
    force: bool,
}

pub(super) struct InstallCli;

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct InstalledCli {
    link: String,
    dir: String,
    target: String,
    on_path: bool,
    already_current: bool,
}

impl command::Command for InstallCli {
    const NAME: &'static str = "update.installCli";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/update/install-cli";
    type Path = ();
    type Input = InstallCliReq;
    type Output = InstalledCli;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        _: command::Cx,
        (): (),
        req: InstallCliReq,
    ) -> std::result::Result<InstalledCli, ApiError> {
        let installed =
            tokio::task::spawn_blocking(move || crate::commands::install_cli::install(req.force))
                .await
                .map_err(|e| ApiError::from(anyhow!("install-cli task failed: {e}")))??;
        Ok(InstalledCli {
            link: installed.link.to_string_lossy().into_owned(),
            dir: installed
                .link
                .parent()
                .unwrap_or(&installed.link)
                .to_string_lossy()
                .into_owned(),
            target: installed.target.to_string_lossy().into_owned(),
            on_path: installed.on_path,
            already_current: installed.already_current,
        })
    }
}
