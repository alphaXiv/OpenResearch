use super::harnesses::{recheck_opencode, selected_chat_model};
use super::*;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/settings/run-engine",
            get(run_engine_settings).post(set_run_engine),
        )
        .route("/api/settings/env", get(env_settings).post(set_env_var))
        .route(
            "/api/settings/env/{key}",
            axum::routing::delete(delete_env_var),
        )
        .route(
            "/api/settings/git",
            get(git_settings).post(set_git_settings),
        )
        .route(
            "/api/settings/projects",
            get(project_defaults).post(set_project_defaults),
        )
        .route(
            "/api/settings/telemetry",
            get(telemetry_settings).post(set_telemetry_settings),
        )
        .route(
            "/api/settings/bug-reports",
            get(bug_report_settings).post(set_bug_report_settings),
        )
        .route("/api/telemetry/event", post(record_ui_event))
        .route("/api/telemetry/locale", post(set_dashboard_locale))
        .route(
            "/api/settings/profile",
            get(profile_settings).post(set_profile_settings),
        )
        .route("/api/settings/ui-state", get(ui_state).post(set_ui_state))
        .route("/api/settings/network", get(network::public_network))
        .route(
            "/api/projects/{id}/ui-state",
            get(project_ui_state).post(set_project_ui_state),
        )
        .route(
            "/api/settings/lit-sources",
            get(lit_sources_settings).post(set_lit_sources_settings),
        )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EnvQuery {
    project_id: Option<String>,
}

fn env_settings_json(project_id: Option<&str>) -> Result<Value> {
    let store = Store::open()?;
    let descriptions = store.env_descriptions()?;
    let row = |key: &str, value: &str, description: Option<&String>| {
        let plain = crate::local::trackio::plain_value(key, value);
        json!({
            "key": key,
            "maskedValue": mask_token(plain.as_deref().unwrap_or(value)),
            "value": plain,
            "description": description,
            "inProcessEnv": std::env::var_os(key).is_some(),
        })
    };
    let vars: Vec<Value> = crate::config::list_synced_env()
        .iter()
        .map(|(key, value)| row(key, value, descriptions.get(key)))
        .collect();
    let mut body = json!({ "vars": vars });
    if let Some(project_id) = project_id {
        body["projectVars"] = store
            .project_env(project_id)?
            .iter()
            .map(|var| row(&var.key, &var.value, var.description.as_ref()))
            .collect();
    }
    Ok(body)
}

async fn env_settings(Query(scope): Query<EnvQuery>) -> ApiResult {
    tokio::task::spawn_blocking(move || Ok(Json(env_settings_json(scope.project_id.as_deref())?)))
        .await
        .map_err(|e| ApiError::from(anyhow!("env task failed: {e}")))?
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetEnvVarReq {
    key: String,
    value: Option<String>,
    description: Option<String>,
    project_id: Option<String>,
}

fn valid_env_key(key: &str) -> bool {
    !key.is_empty()
        && !key.starts_with(|c: char| c.is_ascii_digit())
        && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

pub(super) fn env_key_error(key: &str) -> Option<String> {
    if !valid_env_key(key) {
        return Some(format!(
            "{key} is not a variable name: use letters, digits or _, not starting with a digit."
        ));
    }
    crate::local::shell_env::IMPORTED.contains(&key).then(|| {
        format!("{key} is reserved by OpenResearch. To change it, set {key} in your shell and restart OpenResearch.")
    })
}

async fn set_env_var(State(state): State<AppState>, Json(req): Json<SetEnvVarReq>) -> ApiResult {
    let key = req.key.trim().to_string();
    if let Some(error) = env_key_error(&key) {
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
    let response = tokio::task::spawn_blocking(move || -> ApiResult {
        let store = Store::open()?;
        let project = req.project_id.as_deref();
        if let Some(project) = project {
            if store.get_local_project(project)?.is_none() {
                return Err(ApiError(StatusCode::NOT_FOUND, "project not found".into()));
            }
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
        Ok(Json(env_settings_json(project)?))
    })
    .await
    .map_err(|e| ApiError::from(anyhow!("env task failed: {e}")))??;
    if rechecks {
        recheck_opencode(&state).await;
    }
    Ok(response)
}

async fn delete_env_var(
    State(state): State<AppState>,
    Path(key): Path<String>,
    Query(scope): Query<EnvQuery>,
) -> ApiResult {
    if !valid_env_key(&key) {
        return Err(bad_request("invalid key"));
    }

    let rechecks = scope.project_id.is_none();
    let response = tokio::task::spawn_blocking(move || -> ApiResult {
        let store = Store::open()?;
        let project = scope.project_id.as_deref();
        match project {
            Some(project) => store.delete_project_env(project, &key)?,
            None => {
                crate::config::remove_synced_env_var(&key)?;
                store.describe_env(None, &key, "", false)?;
            }
        }
        Ok(Json(env_settings_json(project)?))
    })
    .await
    .map_err(|e| ApiError::from(anyhow!("env task failed: {e}")))??;
    if rechecks {
        recheck_opencode(&state).await;
    }
    Ok(response)
}

async fn run_engine_settings() -> ApiResult {
    Ok(Json(json!({"enabled": true, "forcedBy": null})))
}

async fn set_run_engine() -> ApiResult {
    Err(bad_request(
        "Every build now uses the new experiment engine; update this app to remove the switch.",
    ))
}

fn git_out(args: &[&str]) -> Option<String> {
    let out = local::git::git_command().args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!s.is_empty()).then_some(s)
}

fn git_settings_json(github_status: local::github::Status) -> Value {
    json!({
        "gitVersion": git_out(&["--version"]),
        "userName": git_out(&["config", "--global", "user.name"]),
        "userEmail": git_out(&["config", "--global", "user.email"]),
        "ghInstalled": github_status.installed,
        "githubAuthenticated": github_status.authenticated,
    })
}

fn project_defaults_json(github_status: local::github::Status) -> Value {
    json!({
        "githubForNewProjects": crate::config::github_for_new_projects(),
        "githubDefaultPromptSeen": crate::config::github_default_prompt_seen(),
        "ghInstalled": github_status.installed,
        "githubAuthenticated": github_status.authenticated,
    })
}

async fn project_defaults() -> ApiResult {
    Ok(Json(project_defaults_json(local::github::status().await)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetProjectDefaultsReq {
    github_for_new_projects: bool,
    #[serde(default)]
    github_default_prompt_seen: Option<bool>,
}

async fn set_project_defaults(Json(req): Json<SetProjectDefaultsReq>) -> ApiResult {
    let github_status = local::github::status().await;
    if req.github_for_new_projects && !github_status.authenticated {
        return Err(bad_request(
            "Connect GitHub before enabling it by default for new projects.",
        ));
    }
    crate::config::set_github_for_new_projects(req.github_for_new_projects)?;
    if let Some(seen) = req.github_default_prompt_seen {
        crate::config::set_github_default_prompt_seen(seen)?;
    }
    Ok(Json(project_defaults_json(github_status)))
}

async fn git_settings() -> ApiResult {
    let github_status = local::github::status().await;
    tokio::task::spawn_blocking(move || Ok(Json(git_settings_json(github_status))))
        .await
        .map_err(|e| ApiError::from(anyhow!("git task failed: {e}")))?
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetGitSettingsReq {
    user_name: Option<String>,
    user_email: Option<String>,
}

async fn set_git_settings(Json(req): Json<SetGitSettingsReq>) -> ApiResult {
    let name = req.user_name.map(|s| s.trim().to_string());
    let email = req.user_email.map(|s| s.trim().to_string());
    if name.as_deref().is_none_or(str::is_empty) && email.as_deref().is_none_or(str::is_empty) {
        return Err(bad_request(
            "nothing to update: pass userName and/or userEmail",
        ));
    }
    let github_status = local::github::status().await;
    tokio::task::spawn_blocking(move || {
        for (key, value) in [("user.name", name), ("user.email", email)] {
            if let Some(v) = value.filter(|v| !v.is_empty()) {
                let ok = local::git::git_command()
                    .args(["config", "--global", key, &v])
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false);
                if !ok {
                    return Err(bad_request(format!("git config --global {key} failed")));
                }
            }
        }
        Ok(Json(git_settings_json(github_status)))
    })
    .await
    .map_err(|e| ApiError::from(anyhow!("git task failed: {e}")))?
}

fn telemetry_settings_json() -> Value {
    let preference_enabled = crate::telemetry::preference_enabled();
    match crate::telemetry::effective_disabled_reason() {
        None => {
            json!({ "enabled": true, "preferenceEnabled": preference_enabled, "locked": false, "reason": null })
        }
        Some(r) => {
            let reason = r.as_str();
            let locked = !matches!(r, crate::telemetry::DisabledReason::Persisted);
            json!({ "enabled": false, "preferenceEnabled": preference_enabled, "locked": locked, "reason": reason })
        }
    }
}

async fn telemetry_settings() -> ApiResult {
    tokio::task::spawn_blocking(|| Ok(Json(telemetry_settings_json())))
        .await
        .map_err(|e| ApiError::from(anyhow!("telemetry task failed: {e}")))?
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UiEventReq {
    name: String,
    #[serde(default)]
    choice: Option<String>,
    #[serde(default)]
    step: Option<String>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    experiment: Option<String>,
    #[serde(default)]
    slot: Option<u8>,
    #[serde(default)]
    surface: Option<String>,
    #[serde(default)]
    action: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    harness: Option<String>,
    #[serde(default)]
    section: Option<String>,
    #[serde(default)]
    new: Option<bool>,
    #[serde(default)]
    free: Option<bool>,
    #[serde(default)]
    pane: Option<String>,
    #[serde(default)]
    announcement: Option<String>,
}

async fn record_ui_event(Json(req): Json<UiEventReq>) -> ApiResult {
    match req.name.as_str() {
        "demo_welcome_choice" => {
            if let Some(choice) = req.choice.as_deref() {
                crate::telemetry::capture_demo_welcome_choice(choice);
            }
        }
        "onboarding_step_viewed" => {
            if let Some(step) = req.step.as_deref() {
                crate::telemetry::capture_onboarding_step_viewed(step);
            }
        }
        "demo_experiment_started" => {
            if let (Some(kind), Some(experiment)) = (req.kind.as_deref(), req.experiment.as_deref())
            {
                crate::telemetry::capture_demo_experiment_started(kind, experiment);
            }
        }
        "project_starter_clicked" => {
            if let Some(slot) = req.slot {
                crate::telemetry::capture_project_starter_clicked(slot);
            }
        }
        "first_action" => {
            if let (Some(surface), Some(action)) = (req.surface.as_deref(), req.action.as_deref()) {
                crate::telemetry::capture_first_action(surface, action);
            }
        }
        "model_callout" => {
            if let (Some(kind), Some(action), Some(model), Some(harness)) =
                (&req.kind, &req.action, &req.model, &req.harness)
            {
                crate::telemetry::capture_model_callout(kind, action, model, harness);
            }
        }
        "model_picked" => {
            if let (Some(section), Some(model), Some(harness), Some(new), Some(free)) =
                (&req.section, &req.model, &req.harness, req.new, req.free)
            {
                crate::telemetry::capture_model_picked(section, model, harness, new, free);
            }
        }
        "announcement" => {
            if let (Some(id), Some(action)) = (&req.announcement, &req.action) {
                crate::telemetry::capture_announcement(id, action);
            }
        }
        "pane_opened" => {
            if let Some(pane) = req.pane.as_deref() {
                crate::telemetry::capture_pane_opened(pane);
            }
        }
        _ => return Ok(Json(json!({ "ok": false }))),
    }
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct SetTelemetryReq {
    enabled: bool,
}

async fn set_telemetry_settings(Json(req): Json<SetTelemetryReq>) -> ApiResult {
    let enabled = req.enabled;
    crate::telemetry::record_consent(enabled).await;
    tokio::task::spawn_blocking(move || {
        crate::telemetry::set_persisted_disabled(!enabled)
            .map_err(|e| ApiError::from(anyhow!("could not save telemetry setting: {e}")))?;
        Ok(Json(telemetry_settings_json()))
    })
    .await
    .map_err(|e| ApiError::from(anyhow!("telemetry task failed: {e}")))?
}

async fn bug_report_settings() -> ApiResult {
    tokio::task::spawn_blocking(|| {
        let linear = crate::config::linear_bug_reports().map_err(ApiError::from)?;
        Ok(Json(json!({ "linear": linear })))
    })
    .await
    .map_err(|e| ApiError::from(anyhow!("bug report settings task failed: {e}")))?
}

#[derive(Deserialize)]
struct SetBugReportsReq {
    linear: bool,
}

async fn set_bug_report_settings(Json(req): Json<SetBugReportsReq>) -> ApiResult {
    tokio::task::spawn_blocking(move || {
        crate::config::set_linear_bug_reports(req.linear).map_err(ApiError::from)?;
        Ok(Json(json!({ "linear": req.linear })))
    })
    .await
    .map_err(|e| ApiError::from(anyhow!("bug report settings task failed: {e}")))?
}

#[derive(Deserialize)]
struct SetLocaleReq {
    locale: String,
}

async fn set_dashboard_locale(Json(SetLocaleReq { locale }): Json<SetLocaleReq>) -> ApiResult {
    // Attached to every later batch, so a value the server rejects would drop them all.
    let valid = (2..=16).contains(&locale.len())
        && locale
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-');
    if !valid {
        return Err(bad_request(format!("invalid locale: {locale:?}")));
    }
    tokio::task::spawn_blocking(move || {
        crate::telemetry::set_dashboard_locale(&locale)
            .map_err(|e| ApiError::from(anyhow!("could not save the dashboard locale: {e}")))?;
        crate::telemetry::capture("dashboard_locale", json!({}));
        Ok(Json(json!({ "locale": locale })))
    })
    .await
    .map_err(|e| ApiError::from(anyhow!("locale task failed: {e}")))?
}

const RESEARCH_AREAS: [&str; 4] = ["AI/ML", "Biology", "Physics", "Other"];

pub(super) fn preferred_permission_mode(harness: &str, mode: Option<String>) -> Option<String> {
    match mode.as_deref() {
        Some("plan") => local::harness::effective_permission_id(harness, None),
        _ => mode,
    }
}

pub(super) fn normalize_research_profile(
    research_areas: Vec<String>,
    other_area: Option<String>,
    background: Option<String>,
    papers: Vec<crate::telemetry::ProfilePaper>,
) -> std::result::Result<crate::telemetry::ResearchProfile, ApiError> {
    let mut normalized_areas = Vec::with_capacity(research_areas.len());
    for area in research_areas {
        let area = area.trim().to_string();
        if !RESEARCH_AREAS.contains(&area.as_str()) {
            return Err(bad_request(format!("unknown research area: {area}")));
        }
        if normalized_areas.contains(&area) {
            return Err(bad_request(format!("duplicate research area: {area}")));
        }
        normalized_areas.push(area);
    }
    let other_area = other_area.filter(|value| !value.trim().is_empty());
    let includes_other = normalized_areas.iter().any(|area| area == "Other");
    if includes_other && other_area.is_none() {
        return Err(bad_request(
            "describe your research area when choosing Other",
        ));
    }
    if !includes_other && other_area.is_some() {
        return Err(bad_request(
            "choose Other before describing another research area",
        ));
    }
    Ok(crate::telemetry::ResearchProfile {
        research_areas: normalized_areas,
        other_area,
        background: background.filter(|value| !value.trim().is_empty()),
        papers,
    })
}

fn profile_settings_json() -> Value {
    json!(crate::telemetry::load_profile())
}

async fn profile_settings() -> ApiResult {
    tokio::task::spawn_blocking(|| Ok(Json(profile_settings_json())))
        .await
        .map_err(|e| ApiError::from(anyhow!("profile task failed: {e}")))?
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetProfileReq {
    #[serde(default)]
    research_areas: Vec<String>,
    #[serde(default)]
    other_area: Option<String>,
    #[serde(default)]
    background: Option<String>,
    #[serde(default)]
    papers: Vec<crate::telemetry::ProfilePaper>,
}

fn profile_settings_update(
    req: SetProfileReq,
    current: crate::telemetry::ResearchProfile,
) -> std::result::Result<crate::telemetry::ResearchProfile, ApiError> {
    if req.research_areas.is_empty() {
        Ok(crate::telemetry::ResearchProfile {
            research_areas: current.research_areas,
            other_area: current.other_area,
            background: req.background.filter(|value| !value.trim().is_empty()),
            papers: req.papers,
        })
    } else {
        normalize_research_profile(
            req.research_areas,
            req.other_area,
            req.background,
            req.papers,
        )
    }
}

async fn set_profile_settings(Json(req): Json<SetProfileReq>) -> ApiResult {
    let profile = profile_settings_update(req, crate::telemetry::load_profile())?;
    tokio::task::spawn_blocking(move || {
        crate::telemetry::set_profile(profile)
            .map_err(|e| ApiError::from(anyhow!("could not save profile: {e}")))?;
        Ok(Json(profile_settings_json()))
    })
    .await
    .map_err(|e| ApiError::from(anyhow!("profile task failed: {e}")))?
}

async fn ui_state(State(state): State<AppState>) -> ApiResult {
    let mut preferences = Store::open()?.ui_state()?;
    if let Some(selection) = preferences.preferred_agent.as_mut() {
        if selection
            .model
            .as_deref()
            .is_none_or(|model| !local::harness::concrete_model(model))
        {
            if let Some((_, catalog)) = state.harnesses.lock().await.as_ref() {
                selection.model = local::harness::catalog_default(
                    catalog,
                    &selection.harness,
                    selection.profile.as_deref(),
                );
            }
        }
    }
    Ok(Json(json!(preferences)))
}

async fn project_ui_state(Path(id): Path<String>) -> ApiResult {
    tokio::task::spawn_blocking(move || -> ApiResult {
        let store = Store::open()?;
        store
            .get_local_project(&id)?
            .ok_or_else(|| not_found("project"))?;
        Ok(Json(json!(store.project_workspace_state(&id)?)))
    })
    .await
    .map_err(|error| ApiError::from(anyhow!("workspace task failed: {error}")))?
}

async fn set_project_ui_state(
    Path(id): Path<String>,
    Json(workspace): Json<WorkspaceState>,
) -> ApiResult {
    workspace.validate().map_err(bad_request)?;
    tokio::task::spawn_blocking(move || -> ApiResult {
        if !Store::open()?.set_project_workspace_state(&id, &workspace)? {
            return Err(not_found("project"));
        }
        Ok(Json(json!(workspace)))
    })
    .await
    .map_err(|error| ApiError::from(anyhow!("workspace task failed: {error}")))?
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetUiStateReq {
    #[serde(default)]
    tour_completed: Option<bool>,
    #[serde(default)]
    preferred_agent: Option<StoredAgentSelectionReq>,
    workspace: Option<GlobalWorkspaceState>,
    nested_delegation: Option<bool>,
    opencode_free_models: Option<bool>,
    opencode_review_model: Option<String>,
    favorite_models: Option<Vec<String>>,
    hidden_models: Option<Vec<String>>,
    hidden_agents: Option<Vec<String>>,
    model_section_order: Option<Vec<String>>,
    collapsed_model_sections: Option<Vec<String>>,
    model_sightings: Option<Value>,
    run_banner: Option<String>,
    run_watching: Option<bool>,
    status_for_new_chats: Option<bool>,
    seen_nudges: Option<Vec<String>>,
    #[serde(default, deserialize_with = "double_option")]
    machine_icon: Option<Option<Value>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct StoredAgentSelectionReq {
    pub(super) profile: Option<String>,
    pub(super) harness: String,
    pub(super) model: Option<String>,
    service_tier: Option<String>,
    permission_mode: Option<String>,
    reasoning_level: Option<String>,
}

pub(super) fn stored_agent_selection(
    selection: StoredAgentSelectionReq,
) -> Result<StoredAgentSelection> {
    if !local::harness::is_chat_harness(&selection.harness) {
        return Err(anyhow!("unknown agent: {}", selection.harness));
    }
    let nonempty = |value: Option<String>| value.filter(|item| !item.trim().is_empty());
    let permission_mode = nonempty(selection.permission_mode);
    let service_tier = nonempty(selection.service_tier);
    if permission_mode
        .as_deref()
        .is_some_and(|mode| local::harness::permission_mode_for(&selection.harness, mode).is_none())
    {
        return Err(anyhow!("invalid permission mode for the selected agent"));
    }
    if service_tier
        .as_deref()
        .is_some_and(|tier| local::harness::service_tier_for(&selection.harness, tier).is_none())
    {
        return Err(anyhow!("invalid speed for the selected agent"));
    }
    if let Some(id) = &selection.profile {
        local::agent_profiles::home(id, &selection.harness)?;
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

async fn set_ui_state(
    State(state): State<AppState>,
    Json(mut req): Json<SetUiStateReq>,
) -> ApiResult {
    let run_banner = req
        .run_banner
        .as_deref()
        .map(|level| {
            crate::store::RunBannerLevel::parse(level)
                .ok_or_else(|| bad_request("Choose line or strip for the run banner."))
        })
        .transpose()?;
    if let Some(selection) = req.preferred_agent.as_mut() {
        selection.model = selected_chat_model(
            &state,
            &selection.harness,
            selection.profile.as_deref(),
            selection.model.as_deref(),
        )
        .await
        .map_err(bad_request)?;
    }
    if let Some(workspace) = &req.workspace {
        workspace.validate().map_err(bad_request)?;
    }
    if let Some(Some(icon)) = &req.machine_icon {
        local::agent_profiles::validate_icon(icon).map_err(bad_request)?;
    }
    let review_model = req
        .opencode_review_model
        .take()
        .map(|model| model.trim().to_owned());
    if review_model.as_deref().is_some_and(|model| {
        !model.is_empty()
            && (model.len() > 200
                || model
                    .split_once('/')
                    .is_none_or(|(provider, id)| provider.is_empty() || id.is_empty()))
    }) {
        return Err(bad_request(
            "The Auto reviewer must be a model in provider/model form",
        ));
    }
    let switched = req.hidden_agents.is_some();
    let lists = [
        (
            "favorite_models",
            req.favorite_models.take(),
            500,
            200,
            "Favorite models",
        ),
        (
            "hidden_models",
            req.hidden_models.take(),
            2000,
            200,
            "Hidden models",
        ),
        (
            "hidden_agents",
            req.hidden_agents.take(),
            2000,
            200,
            "Hidden agents",
        ),
        (
            "model_section_order",
            req.model_section_order.take(),
            200,
            80,
            "Model sections",
        ),
        (
            "collapsed_model_sections",
            req.collapsed_model_sections.take(),
            200,
            80,
            "Collapsed sections",
        ),
        (
            "seen_nudges",
            req.seen_nudges.take(),
            200,
            64,
            "Seen nudges",
        ),
    ];
    for (_, list, entries, chars, name) in &lists {
        if list.as_ref().is_some_and(|list| {
            list.len() > *entries
                || list
                    .iter()
                    .any(|item| item.trim().is_empty() || item.len() > *chars)
        }) {
            return Err(bad_request(format!(
                "{name} must be up to {entries} names of up to {chars} characters"
            )));
        }
    }
    if req
        .model_sightings
        .as_ref()
        .is_some_and(|sightings| !sightings.is_object() || sightings.to_string().len() > 512 * 1024)
    {
        return Err(bad_request(
            "Model sightings must be a JSON object of up to 512 KiB",
        ));
    }
    let saved = tokio::task::spawn_blocking(move || -> Result<Json<Value>> {
        let store = Store::open()?;
        let selection = req
            .preferred_agent
            .map(stored_agent_selection)
            .transpose()?;
        if let Some(completed) = req.tour_completed {
            store.set_tour_completed(completed)?;
        }
        if let Some(selection) = selection {
            store.set_preferred_agent(&selection)?;
        }
        if let Some(allowed) = req.nested_delegation {
            store.set_nested_delegation(allowed)?;
        }
        if let Some(offered) = req.opencode_free_models {
            store.set_opencode_free_models(offered)?;
        }
        if let Some(model) = &review_model {
            store.set_opencode_review_model(
                Some(model.as_str()).filter(|model| !model.is_empty()),
            )?;
        }
        for (column, list, ..) in lists {
            if let Some(list) = list {
                store.set_ui_json(column, &list)?;
            }
        }
        if let Some(sightings) = &req.model_sightings {
            store.set_ui_json("model_sightings", sightings)?;
        }
        if let Some(workspace) = req.workspace {
            store.set_global_workspace_state(&workspace)?;
        }
        if let Some(level) = run_banner {
            store.set_run_banner(level)?;
        }
        if let Some(on) = req.run_watching {
            store.set_run_watching(on)?;
        }
        if let Some(on) = req.status_for_new_chats {
            store.set_status_for_new_chats(on)?;
        }
        if let Some(icon) = &req.machine_icon {
            store.set_machine_icon(icon.as_ref())?;
        }
        Ok(Json(json!(store.ui_state()?)))
    })
    .await
    .map_err(|error| ApiError::from(anyhow!("UI state task failed: {error}")))?
    .map_err(bad_request)?;
    if switched {
        state.chat.emit_event("harness.catalog", json!({}));
    }
    Ok(saved)
}

fn lit_sources_json() -> Value {
    let disabled = crate::config::disabled_lit_sources();
    let enabled = |name: &str| !disabled.iter().any(|d| d == name);
    json!({
        "alphaxiv": enabled(crate::LitSource::Alphaxiv.as_str()),
        "openalex": enabled(crate::LitSource::Openalex.as_str()),
        "biorxiv": enabled(crate::LitSource::Biorxiv.as_str()),
        "pubmed": enabled(crate::LitSource::Pubmed.as_str()),
    })
}

async fn lit_sources_settings() -> ApiResult {
    tokio::task::spawn_blocking(|| Ok(Json(lit_sources_json())))
        .await
        .map_err(|e| ApiError::from(anyhow!("lit-sources task failed: {e}")))?
}

#[derive(Deserialize)]
struct SetLitSourcesReq {
    alphaxiv: bool,
    openalex: bool,
    biorxiv: bool,
    pubmed: bool,
}

async fn set_lit_sources_settings(Json(req): Json<SetLitSourcesReq>) -> ApiResult {
    tokio::task::spawn_blocking(move || {
        let mut disabled = Vec::new();
        for (enabled, source) in [
            (req.alphaxiv, crate::LitSource::Alphaxiv),
            (req.openalex, crate::LitSource::Openalex),
            (req.biorxiv, crate::LitSource::Biorxiv),
            (req.pubmed, crate::LitSource::Pubmed),
        ] {
            if !enabled {
                disabled.push(source.as_str().to_string());
            }
        }
        crate::telemetry::set_disabled_lit_sources(disabled)
            .map_err(|e| ApiError::from(anyhow!("could not save literature sources: {e}")))?;
        Ok(Json(lit_sources_json()))
    })
    .await
    .map_err(|e| ApiError::from(anyhow!("lit-sources task failed: {e}")))?
}
