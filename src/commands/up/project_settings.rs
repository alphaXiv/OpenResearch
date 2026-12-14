use super::*;
use agents::profiles::present;
use store::{ComputeDefault, ProjectSettings, SlurmDefaults};

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProjectSettingsEdit {
    #[serde(default, deserialize_with = "present")]
    #[schemars(with = "Option<ComputeDefault>")]
    compute: Option<Option<ComputeDefault>>,
    #[serde(default, deserialize_with = "present")]
    #[schemars(with = "Option<StoredAgentSelectionReq>")]
    agent: Option<Option<StoredAgentSelectionReq>>,
    #[serde(default, deserialize_with = "present")]
    #[schemars(with = "Option<Vec<String>>")]
    disabled_lit_sources: Option<Option<Vec<String>>>,
    #[serde(default)]
    slurm: Option<SlurmDefaults>,
    #[serde(default, deserialize_with = "present")]
    #[schemars(with = "Option<String>")]
    k8s_namespace: Option<Option<String>>,
}

pub(super) struct GetProjectSettings;
pub(super) struct UpdateProjectSettings;

impl command::Command for GetProjectSettings {
    const NAME: &'static str = "projects.settings";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/projects/{id}/settings";
    type Path = ProjectIdPath;
    type Input = ();
    type Output = ProjectSettings;
    type Error = ApiError;
    type Cx = super::command::Cx;

    async fn handle(
        _: command::Cx,
        ProjectIdPath { id }: ProjectIdPath,
        (): (),
    ) -> std::result::Result<ProjectSettings, ApiError> {
        let store = Store::open()?;
        store
            .get_local_project(&id)?
            .ok_or_else(|| not_found("project"))?;
        Ok(store.project_settings(&id)?)
    }
}

impl command::Command for UpdateProjectSettings {
    const NAME: &'static str = "projects.updateSettings";
    const METHOD: Option<Method> = Some(Method::PATCH);
    const PATH: &'static str = "/api/projects/{id}/settings";
    type Path = ProjectIdPath;
    type Input = ProjectSettingsEdit;
    type Output = ProjectSettings;
    type Error = ApiError;
    type Cx = super::command::Cx;

    async fn handle(
        cx: command::Cx,
        ProjectIdPath { id }: ProjectIdPath,
        edit: ProjectSettingsEdit,
    ) -> std::result::Result<ProjectSettings, ApiError> {
        let state = cx.state;
        let agent = match edit.agent {
            Some(Some(mut selection)) => {
                selection.model = selected_chat_model(
                    &state,
                    &selection.harness,
                    selection.profile.as_deref(),
                    selection.model.as_deref(),
                )
                .await
                .map_err(bad_request)?;
                Some(Some(
                    stored_agent_selection(selection).map_err(bad_request)?,
                ))
            }
            Some(None) => Some(None),
            None => None,
        };
        let compute = edit
            .compute
            .map(|compute| compute.map(compute_default).transpose())
            .transpose()
            .map_err(bad_request)?;
        let disabled_lit_sources = edit
            .disabled_lit_sources
            .map(|sources| sources.map(lit_sources).transpose())
            .transpose()
            .map_err(bad_request)?;

        let slurm = edit
            .slurm
            .map(slurm_defaults)
            .transpose()
            .map_err(bad_request)?;
        let k8s_namespace = edit
            .k8s_namespace
            .map(|namespace| namespace.and_then(nonempty).map(k8s_namespace).transpose())
            .transpose()
            .map_err(bad_request)?;

        let store = Store::open()?;
        store
            .get_local_project(&id)?
            .ok_or_else(|| not_found("project"))?;
        let saved = store.update_project_settings(&id, |settings| {
            if let Some(slurm) = slurm {
                settings.slurm = slurm;
            }
            if let Some(namespace) = k8s_namespace {
                settings.k8s_namespace = namespace;
            }
            if let Some(compute) = compute {
                settings.compute = compute;
            }
            if let Some(agent) = agent {
                settings.agent = agent;
            }
            if let Some(disabled) = disabled_lit_sources {
                settings.disabled_lit_sources = disabled;
            }
        })?;
        Ok(saved)
    }
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct ChatLitSources {
    disabled_lit_sources: Option<Vec<String>>,
}

pub(super) struct GetChatLitSources;

impl command::Command for GetChatLitSources {
    const NAME: &'static str = "chats.litSources.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/chat/sessions/{id}/lit-sources";
    type Path = SessionPath;
    type Input = ();
    type Output = ChatLitSources;
    type Error = ApiError;
    type Cx = super::command::Cx;

    async fn handle(
        _: command::Cx,
        SessionPath { id }: SessionPath,
        (): (),
    ) -> std::result::Result<ChatLitSources, ApiError> {
        let store = Store::open()?;
        store
            .get_chat_session(&id)?
            .ok_or_else(|| not_found("chat"))?;
        Ok(ChatLitSources {
            disabled_lit_sources: store.chat_lit_sources(&id)?,
        })
    }
}

pub(super) struct SetChatLitSources;

impl command::Command for SetChatLitSources {
    const NAME: &'static str = "chats.litSources.set";
    const METHOD: Option<Method> = Some(Method::PUT);
    const PATH: &'static str = "/api/chat/sessions/{id}/lit-sources";
    type Path = SessionPath;
    type Input = ChatLitSources;
    type Output = ChatLitSources;
    type Error = ApiError;
    type Cx = super::command::Cx;

    async fn handle(
        _: command::Cx,
        SessionPath { id }: SessionPath,
        req: ChatLitSources,
    ) -> std::result::Result<ChatLitSources, ApiError> {
        let disabled = req
            .disabled_lit_sources
            .map(lit_sources)
            .transpose()
            .map_err(bad_request)?;
        if !Store::open()?.set_chat_lit_sources(&id, disabled.as_deref())? {
            return Err(not_found("chat"));
        }
        Ok(ChatLitSources {
            disabled_lit_sources: disabled,
        })
    }
}

pub(super) fn compute_default(target: ComputeDefault) -> Result<ComputeDefault> {
    let backend = target.backend.trim().to_string();
    let flavor = target
        .flavor
        .map(|flavor| flavor.trim().to_string())
        .filter(|flavor| !flavor.is_empty());
    local::validate_compute_default(&backend, flavor.as_deref())?;
    Ok(ComputeDefault { backend, flavor })
}

fn nonempty(value: String) -> Option<String> {
    Some(value.trim().to_string()).filter(|value| !value.is_empty())
}

fn slurm_defaults(defaults: SlurmDefaults) -> Result<SlurmDefaults> {
    let checked = |flag: &str, value: Option<String>| -> Result<Option<String>> {
        let Some(value) = value.and_then(nonempty) else {
            return Ok(None);
        };
        compute::jobs::slurm::parse_value(flag, &value)?;
        Ok(Some(value))
    };
    Ok(SlurmDefaults {
        account: checked("--account", defaults.account)?,
        partition: checked("--partition", defaults.partition)?,
        qos: checked("--qos", defaults.qos)?,
    })
}

fn k8s_namespace(namespace: String) -> Result<String> {
    let label = namespace.len() <= 63
        && namespace
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !namespace.starts_with('-')
        && !namespace.ends_with('-');
    if !label {
        return Err(anyhow!(
            "'{namespace}' isn't a Kubernetes namespace. Use lowercase letters, digits and -, up to 63 characters."
        ));
    }
    Ok(namespace)
}

pub(super) fn lit_sources(mut names: Vec<String>) -> Result<Vec<String>> {
    if let Some(unknown) = names.iter().find(|name| {
        !<crate::LitSource as clap::ValueEnum>::value_variants()
            .iter()
            .any(|source| source.as_str() == name.as_str())
    }) {
        return Err(anyhow!("Unknown literature source '{unknown}'."));
    }
    names.sort();
    names.dedup();
    Ok(names)
}
