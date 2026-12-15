use super::*;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct EnvQuery {
    project_id: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct EnvVarView {
    key: String,
    masked_value: String,
    value: Option<String>,
    description: Option<String>,
    in_process_env: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct EnvSettings {
    vars: Vec<EnvVarView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    project_vars: Option<Vec<EnvVarView>>,
}

fn env_settings_json(project_id: Option<&str>) -> Result<EnvSettings> {
    let store = Store::open()?;
    let descriptions = store.env_descriptions()?;
    let row = |key: &str, value: &str, description: Option<&String>| {
        let plain = crate::local::trackio::plain_value(key, value);
        EnvVarView {
            key: key.to_owned(),
            masked_value: mask_token(plain.as_deref().unwrap_or(value)),
            value: plain,
            description: description.cloned(),
            in_process_env: std::env::var_os(key).is_some(),
        }
    };
    let vars = crate::config::list_synced_env()
        .iter()
        .map(|(key, value)| row(key, value, descriptions.get(key)))
        .collect();
    let project_vars = match project_id {
        Some(project_id) => Some(
            store
                .project_env(project_id)?
                .iter()
                .map(|var| row(&var.key, &var.value, var.description.as_ref()))
                .collect(),
        ),
        None => None,
    };
    Ok(EnvSettings { vars, project_vars })
}

pub(super) struct GetEnvSettings;

impl command::Command for GetEnvSettings {
    const NAME: &'static str = "settings.env.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/settings/env";
    type Path = ();
    type Input = EnvQuery;
    type Output = EnvSettings;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        _: command::Cx,
        (): (),
        scope: EnvQuery,
    ) -> std::result::Result<EnvSettings, ApiError> {
        tokio::task::spawn_blocking(move || Ok(env_settings_json(scope.project_id.as_deref())?))
            .await
            .map_err(|e| ApiError::from(anyhow!("env task failed: {e}")))?
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct SetEnvVarReq {
    key: String,
    value: Option<String>,
    description: Option<String>,
    project_id: Option<String>,
}

pub(super) struct SetEnvVar;

impl command::Command for SetEnvVar {
    const NAME: &'static str = "settings.env.set";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/settings/env";
    type Path = ();
    type Input = SetEnvVarReq;
    type Output = EnvSettings;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        cx: command::Cx,
        (): (),
        req: SetEnvVarReq,
    ) -> std::result::Result<EnvSettings, ApiError> {
        let state = cx.state;
        let key = req.key.trim().to_string();
        if let Some(error) = system::shell_env::env_key_error(&key) {
            return Err(bad_request(error));
        }
        let value = req.value.map(|value| value.trim().to_string());
        if value.as_deref() == Some("") {
            return Err(bad_request("value is required"));
        }
        if value.is_none() && req.description.is_none() {
            return Err(bad_request("give a value, a description, or both"));
        }

        let rechecks = req.project_id.is_none() && value.is_some();
        let response =
            tokio::task::spawn_blocking(move || -> std::result::Result<EnvSettings, ApiError> {
                let store = Store::open()?;
                let project = req.project_id.as_deref();
                if let Some(project) = project {
                    ::runs::resolve::resolve_project(&store, project)?;
                }
                let saved = match project {
                    Some(project) => store.project_env(project)?.iter().any(|var| var.key == key),
                    None => crate::config::synced_env_var(&key).is_some(),
                };
                if value.is_none() && !saved {
                    return Err(bad_request(format!("{key} has no value to describe yet")));
                }
                if let Some(value) = &value {
                    match project {
                        Some(project) => store.set_project_env(project, &key, value)?,
                        None => crate::config::write_synced_env_var(&key, value)?,
                    }
                }
                if let Some(description) = &req.description {
                    store.describe_env(project, &key, description, false)?;
                }
                Ok(env_settings_json(project)?)
            })
            .await
            .map_err(|e| ApiError::from(anyhow!("env task failed: {e}")))??;
        if rechecks {
            recheck_opencode(&state).await;
        }
        Ok(response)
    }
}

pub(super) struct DeleteEnvVar;

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct EnvVarKey {
    key: String,
}

impl command::Command for DeleteEnvVar {
    const NAME: &'static str = "settings.env.delete";
    const METHOD: Option<Method> = Some(Method::DELETE);
    const PATH: &'static str = "/api/settings/env/{key}";
    type Path = EnvVarKey;
    type Input = EnvQuery;
    type Output = EnvSettings;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        cx: command::Cx,
        EnvVarKey { key }: EnvVarKey,
        scope: EnvQuery,
    ) -> std::result::Result<EnvSettings, ApiError> {
        let state = cx.state;
        if !system::shell_env::valid_env_key(&key) {
            return Err(bad_request("invalid key"));
        }

        let rechecks = scope.project_id.is_none();
        let pruned_key = key.clone();
        let response =
            tokio::task::spawn_blocking(move || -> std::result::Result<EnvSettings, ApiError> {
                let store = Store::open()?;
                let project = scope.project_id.as_deref();
                match project {
                    Some(project) => store.delete_project_env(project, &key)?,
                    None => {
                        crate::config::remove_synced_env_var(&key)?;
                        store.describe_env(None, &key, "", false)?;
                    }
                }
                Ok(env_settings_json(project)?)
            })
            .await
            .map_err(|e| ApiError::from(anyhow!("env task failed: {e}")))??;
        if rechecks {
            prune_opencode_env(&state, &pruned_key).await;
        }
        Ok(response)
    }
}
