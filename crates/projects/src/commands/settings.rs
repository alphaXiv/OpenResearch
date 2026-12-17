use super::*;
use agents::profiles::present;
use store::{ComputeDefault, ProjectSettings, SlurmDefaults, StoredAgentSelection};

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSettingsEdit {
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

pub struct GetProjectSettings;
pub struct UpdateProjectSettings;

impl Command for GetProjectSettings {
    const NAME: &'static str = "projects.settings";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/projects/{id}/settings";
    type Path = ProjectIdPath;
    type Input = ();
    type Output = ProjectSettings;
    type Error = ApiError;
    type Cx = super::Cx;

    async fn handle(
        _: Cx,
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

impl Command for UpdateProjectSettings {
    const NAME: &'static str = "projects.updateSettings";
    const METHOD: Option<Method> = Some(Method::PATCH);
    const PATH: &'static str = "/api/projects/{id}/settings";
    type Path = ProjectIdPath;
    type Input = ProjectSettingsEdit;
    type Output = ProjectSettings;
    type Error = ApiError;
    type Cx = super::Cx;

    async fn handle(
        cx: Cx,
        ProjectIdPath { id }: ProjectIdPath,
        edit: ProjectSettingsEdit,
    ) -> std::result::Result<ProjectSettings, ApiError> {
        let state = cx;
        let agent = match edit.agent {
            Some(Some(mut selection)) => {
                selection.model = state
                    .app
                    .selected_chat_model(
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
            .map(|compute| {
                compute
                    .map(|target| compute_default(state.app.as_ref(), target))
                    .transpose()
            })
            .transpose()
            .map_err(bad_request)?;
        let disabled_lit_sources = edit
            .disabled_lit_sources
            .map(|sources| {
                sources
                    .map(|names| state.app.lit_sources(names))
                    .transpose()
            })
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

pub fn compute_default(app: &dyn App, target: ComputeDefault) -> Result<ComputeDefault> {
    let backend = target.backend.trim().to_string();
    let flavor = target
        .flavor
        .map(|flavor| flavor.trim().to_string())
        .filter(|flavor| !flavor.is_empty());
    app.validate_compute_default(&backend, flavor.as_deref())?;
    Ok(ComputeDefault { backend, flavor })
}

pub fn nonempty(value: String) -> Option<String> {
    Some(value.trim().to_string()).filter(|value| !value.is_empty())
}

pub fn slurm_defaults(defaults: SlurmDefaults) -> Result<SlurmDefaults> {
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

pub fn k8s_namespace(namespace: String) -> Result<String> {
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

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StoredAgentSelectionReq {
    pub profile: Option<String>,
    pub harness: String,
    pub model: Option<String>,
    pub service_tier: Option<String>,
    pub permission_mode: Option<String>,
    pub reasoning_level: Option<String>,
}

pub fn stored_agent_selection(selection: StoredAgentSelectionReq) -> Result<StoredAgentSelection> {
    if agents::agent(&selection.harness).is_none() {
        return Err(anyhow!("unknown agent: {}", selection.harness));
    }
    let nonempty = |value: Option<String>| value.filter(|item| !item.trim().is_empty());
    let permission_mode = nonempty(selection.permission_mode);
    let service_tier = nonempty(selection.service_tier);
    if permission_mode.as_deref().is_some_and(|mode| {
        agents::harness_options(&selection.harness)
            .and_then(|options| options.permission_mode(mode))
            .is_none()
    }) {
        return Err(anyhow!("invalid permission mode for the selected agent"));
    }
    if service_tier.as_deref().is_some_and(|tier| {
        agents::agent(&selection.harness)
            .and_then(|agent| agent.spec().caps.service_tier(tier))
            .is_none()
    }) {
        return Err(anyhow!("invalid speed for the selected agent"));
    }
    if let Some(id) = &selection.profile {
        agents::profiles::home(id, &selection.harness)?;
    }
    Ok(StoredAgentSelection {
        profile: selection.profile,
        harness: selection.harness.clone(),
        model: nonempty(selection.model),
        service_tier,
        permission_mode: preferred_permission_mode(&selection.harness, permission_mode),
        reasoning_level: nonempty(selection.reasoning_level),
    })
}

pub fn preferred_permission_mode(harness: &str, mode: Option<String>) -> Option<String> {
    match mode.as_deref() {
        Some("plan") => agents::harness_options(harness)
            .and_then(|options| options.effective_permission_id(None)),
        _ => mode,
    }
}
