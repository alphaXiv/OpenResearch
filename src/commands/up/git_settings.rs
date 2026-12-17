use super::*;

fn git_out(args: &[&str]) -> Option<String> {
    let out = projects::git::git_command().args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!s.is_empty()).then_some(s)
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct GitSettings {
    git_version: Option<String>,
    user_name: Option<String>,
    user_email: Option<String>,
    gh_installed: bool,
    github_authenticated: bool,
}

fn git_settings_json(github_status: projects::github::Status) -> GitSettings {
    GitSettings {
        git_version: git_out(&["--version"]),
        user_name: git_out(&["config", "--global", "user.name"]),
        user_email: git_out(&["config", "--global", "user.email"]),
        gh_installed: github_status.installed,
        github_authenticated: github_status.authenticated,
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProjectDefaultsSettings {
    github_for_new_projects: bool,
    github_default_prompt_seen: bool,
    gh_installed: bool,
    github_authenticated: bool,
}

fn project_defaults_json(
    github_status: projects::github::Status,
) -> Result<ProjectDefaultsSettings> {
    let settings = system::settings::read()?;
    Ok(ProjectDefaultsSettings {
        github_for_new_projects: settings.github_for_new_projects.unwrap_or(false),
        github_default_prompt_seen: settings.github_default_prompt_seen.unwrap_or(false),
        gh_installed: github_status.installed,
        github_authenticated: github_status.authenticated,
    })
}

pub(super) struct GetProjectDefaults;

impl command::Command for GetProjectDefaults {
    const NAME: &'static str = "settings.projects.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/settings/projects";
    type Path = ();
    type Input = ();
    type Output = ProjectDefaultsSettings;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        _: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<ProjectDefaultsSettings, ApiError> {
        Ok(project_defaults_json(projects::github::status().await)?)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct SetProjectDefaultsReq {
    github_for_new_projects: bool,
    #[serde(default)]
    github_default_prompt_seen: Option<bool>,
}

pub(super) struct SetProjectDefaults;

impl command::Command for SetProjectDefaults {
    const NAME: &'static str = "settings.projects.set";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/settings/projects";
    type Path = ();
    type Input = SetProjectDefaultsReq;
    type Output = ProjectDefaultsSettings;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        _: command::Cx,
        (): (),
        req: SetProjectDefaultsReq,
    ) -> std::result::Result<ProjectDefaultsSettings, ApiError> {
        let github_status = projects::github::status().await;
        if req.github_for_new_projects && !github_status.authenticated {
            return Err(bad_request(
                "Connect GitHub before enabling it by default for new projects.",
            ));
        }
        system::settings::update(|settings| {
            settings.github_for_new_projects = Some(req.github_for_new_projects);
            if let Some(seen) = req.github_default_prompt_seen {
                settings.github_default_prompt_seen = Some(seen);
            }
        })?;
        Ok(project_defaults_json(github_status)?)
    }
}

pub(super) struct GetGitSettings;

impl command::Command for GetGitSettings {
    const NAME: &'static str = "settings.git.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/settings/git";
    type Path = ();
    type Input = ();
    type Output = GitSettings;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(_: command::Cx, (): (), (): ()) -> std::result::Result<GitSettings, ApiError> {
        let github_status = projects::github::status().await;
        tokio::task::spawn_blocking(move || git_settings_json(github_status))
            .await
            .map_err(|e| ApiError::from(anyhow!("git task failed: {e}")))
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct SetGitSettingsReq {
    user_name: Option<String>,
    user_email: Option<String>,
}

pub(super) struct SetGitSettings;

impl command::Command for SetGitSettings {
    const NAME: &'static str = "settings.git.set";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/settings/git";
    type Path = ();
    type Input = SetGitSettingsReq;
    type Output = GitSettings;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        _: command::Cx,
        (): (),
        req: SetGitSettingsReq,
    ) -> std::result::Result<GitSettings, ApiError> {
        let name = req.user_name.map(|s| s.trim().to_string());
        let email = req.user_email.map(|s| s.trim().to_string());
        if name.as_deref().is_none_or(str::is_empty) && email.as_deref().is_none_or(str::is_empty) {
            return Err(bad_request(
                "nothing to update: pass userName and/or userEmail",
            ));
        }
        let github_status = projects::github::status().await;
        tokio::task::spawn_blocking(move || {
            for (key, value) in [("user.name", name), ("user.email", email)] {
                if let Some(v) = value.filter(|v| !v.is_empty()) {
                    let ok = projects::git::git_command()
                        .args(["config", "--global", key, &v])
                        .status()
                        .map(|s| s.success())
                        .unwrap_or(false);
                    if !ok {
                        return Err(bad_request(format!("git config --global {key} failed")));
                    }
                }
            }
            Ok(git_settings_json(github_status))
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("git task failed: {e}")))?
    }
}
