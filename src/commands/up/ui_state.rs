use super::*;

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
pub(super) struct DashboardLocale {
    locale: String,
}

pub(super) struct SetDashboardLocale;

impl command::Command for SetDashboardLocale {
    const NAME: &'static str = "telemetry.locale";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/telemetry/locale";
    type Path = ();
    type Input = DashboardLocale;
    type Output = DashboardLocale;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        _: command::Cx,
        (): (),
        DashboardLocale { locale }: DashboardLocale,
    ) -> std::result::Result<DashboardLocale, ApiError> {
        // Attached to every later batch, so a value the server rejects would drop them all.
        let valid = (2..=16).contains(&locale.len())
            && locale
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-');
        if !valid {
            return Err(bad_request(format!("invalid locale: {locale:?}")));
        }
        tokio::task::spawn_blocking(move || {
            system::settings::set_dashboard_locale(&locale)
                .map_err(|e| ApiError::from(anyhow!("could not save the dashboard locale: {e}")))?;
            account::telemetry::capture("dashboard_locale", json!({}));
            Ok(DashboardLocale { locale })
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("locale task failed: {e}")))?
    }
}

pub(crate) struct GetUiState;

impl command::Command for GetUiState {
    const NAME: &'static str = "settings.uiState.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/settings/ui-state";
    const AGENT: command::Agent = command::Agent::CLI;
    type Path = ();
    type Input = ();
    type Output = crate::workspace_state::UiState;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        cx: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<crate::workspace_state::UiState, ApiError> {
        let state = cx.state;
        let mut preferences = Store::open()?.ui_state()?;
        if let Some(selection) = preferences.preferred_agent.as_mut() {
            if selection
                .model
                .as_deref()
                .is_none_or(|model| !agents::concrete_model(model))
            {
                if let Some(catalog) = state.harnesses.cached_payload() {
                    selection.model = agents::catalog_default(
                        &catalog,
                        &selection.harness,
                        selection.profile.as_deref(),
                    );
                }
            }
        }
        Ok(crate::workspace_state::UiState(preferences))
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct UiStateProject {
    id: String,
}

pub(super) struct GetProjectUiState;

impl command::Command for GetProjectUiState {
    const NAME: &'static str = "projects.uiState.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/projects/{id}/ui-state";
    type Path = UiStateProject;
    type Input = ();
    type Output = Option<WorkspaceState>;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        _: command::Cx,
        UiStateProject { id }: UiStateProject,
        (): (),
    ) -> std::result::Result<Option<WorkspaceState>, ApiError> {
        tokio::task::spawn_blocking(
            move || -> std::result::Result<Option<WorkspaceState>, ApiError> {
                let store = Store::open()?;
                ::runs::resolve::resolve_project(&store, &id)?;
                Ok(store.project_workspace_state(&id)?)
            },
        )
        .await
        .map_err(|error| ApiError::from(anyhow!("workspace task failed: {error}")))?
    }
}

pub(super) struct SetProjectUiState;

impl command::Command for SetProjectUiState {
    const NAME: &'static str = "projects.uiState.set";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/projects/{id}/ui-state";
    type Path = UiStateProject;
    type Input = WorkspaceState;
    type Output = WorkspaceState;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        _: command::Cx,
        UiStateProject { id }: UiStateProject,
        workspace: WorkspaceState,
    ) -> std::result::Result<WorkspaceState, ApiError> {
        workspace.validate().map_err(bad_request)?;
        tokio::task::spawn_blocking(move || -> std::result::Result<WorkspaceState, ApiError> {
            let store = Store::open()?;
            if !store.set_project_workspace_state(&id, &workspace)? {
                ::runs::resolve::resolve_project(&store, &id)?;
                return Err(not_found("project"));
            }
            Ok(workspace)
        })
        .await
        .map_err(|error| ApiError::from(anyhow!("workspace task failed: {error}")))?
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct SetUiStateReq {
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
    execution_route: Option<String>,
    watcher_route: Option<String>,
    status_for_new_chats: Option<bool>,
    seen_nudges: Option<Vec<String>>,
    #[serde(default, deserialize_with = "double_option")]
    machine_icon: Option<Option<Value>>,
    machine_names: Option<BTreeMap<String, String>>,
}

pub(super) struct SetUiState;

impl command::Command for SetUiState {
    const NAME: &'static str = "settings.uiState.set";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/settings/ui-state";
    type Path = ();
    type Input = SetUiStateReq;
    type Output = crate::workspace_state::UiState;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        cx: command::Cx,
        (): (),
        mut req: SetUiStateReq,
    ) -> std::result::Result<crate::workspace_state::UiState, ApiError> {
        let state = cx.state;
        for id in [&req.execution_route, &req.watcher_route]
            .into_iter()
            .flatten()
            .filter(|s| !s.is_empty())
        {
            let (harness, profile, model): (String, Option<String>, String) =
                serde_json::from_str(id)
                    .map_err(|_| bad_request("Select an available model in Settings."))?;
            if !agents::concrete_model(&model)
                || agents::chat_harness(&harness).is_none()
                || runs::watch::route_id(&harness, profile.as_deref(), &model) != *id
            {
                return Err(bad_request("Select an available model in Settings."));
            }
        }
        let run_banner = req
            .run_banner
            .as_deref()
            .map(|level| {
                store::RunBannerLevel::parse(level)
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
            agents::profiles::validate_icon(icon).map_err(bad_request)?;
        }
        if req.machine_names.as_ref().is_some_and(|names| {
            names.len() > 500
                || names.iter().any(|(machine, name)| {
                    machine.trim().is_empty()
                        || machine.len() > 300
                        || name.trim().is_empty()
                        || name.trim() != name
                        || name.chars().count() > 80
                })
        }) {
            return Err(bad_request(
                "Machine names must be up to 80 characters, without spaces at either end",
            ));
        }
        let review_model = req
            .opencode_review_model
            .take()
            .map(|model| model.trim().to_owned());
        if review_model.as_deref().is_some_and(|model| {
            !model.is_empty()
                && agents::antigravity::reviewer(model).is_none()
                && (model.len() > 200
                    || model
                        .split_once('/')
                        .is_none_or(|(provider, id)| provider.is_empty() || id.is_empty()))
        }) {
            return Err(bad_request(
                "Select an available OpenCode or Antigravity model for Auto review.",
            ));
        }
        let switched = req.hidden_agents.is_some();
        for (list, entries, chars, name) in [
            (&req.favorite_models, 500, 200, "Favorite models"),
            (&req.hidden_models, 2000, 200, "Hidden models"),
            (&req.hidden_agents, 2000, 200, "Hidden agents"),
            (&req.model_section_order, 200, 80, "Model sections"),
            (&req.collapsed_model_sections, 200, 80, "Collapsed sections"),
            (&req.seen_nudges, 200, 64, "Seen nudges"),
        ] {
            if list.as_ref().is_some_and(|list| {
                list.len() > entries
                    || list
                        .iter()
                        .any(|item| item.trim().is_empty() || item.len() > chars)
            }) {
                return Err(bad_request(format!(
                    "{name} must be up to {entries} names of up to {chars} characters"
                )));
            }
        }
        if req.model_sightings.as_ref().is_some_and(|sightings| {
            !sightings.is_object() || sightings.to_string().len() > 512 * 1024
        }) {
            return Err(bad_request(
                "Model sightings must be a JSON object of up to 512 KiB",
            ));
        }
        let saved = tokio::task::spawn_blocking(move || -> Result<store::StoredUiState> {
            let store = Store::open()?;
            let selection = req
                .preferred_agent
                .map(stored_agent_selection)
                .transpose()?;
            let list = |list: Option<Vec<String>>| list.map(serde_json::to_value).transpose();
            store.update_ui_state(&UiStateChanges {
                onboarding_completed: None,
                tour_completed: req.tour_completed,
                preferred_agent: selection.map(serde_json::to_value).transpose()?,
                workspace: req.workspace.map(serde_json::to_value).transpose()?,
                nested_delegation: req.nested_delegation,
                opencode_free_models: req.opencode_free_models,
                opencode_review_model: review_model
                    .map(|model| Some(model).filter(|model| !model.is_empty())),
                favorite_models: list(req.favorite_models)?,
                hidden_models: list(req.hidden_models)?,
                hidden_agents: list(req.hidden_agents)?,
                model_section_order: list(req.model_section_order)?,
                collapsed_model_sections: list(req.collapsed_model_sections)?,
                model_sightings: req.model_sightings,
                run_banner: run_banner.map(store::RunBannerLevel::as_str),
                run_watching: req.run_watching,
                execution_route: req.execution_route.map(|id| (!id.is_empty()).then_some(id)),
                watcher_route: req.watcher_route.map(|id| (!id.is_empty()).then_some(id)),
                seen_nudges: list(req.seen_nudges)?,
                status_for_new_chats: req.status_for_new_chats,
                machine_icon: req.machine_icon,
                machine_names: req.machine_names.map(serde_json::to_value).transpose()?,
            })?;
            store.ui_state()
        })
        .await
        .map_err(|error| ApiError::from(anyhow!("UI state task failed: {error}")))?
        .map_err(bad_request)?;
        if switched {
            state.events.emit(UiEvent::HarnessCatalog {});
        }
        Ok(crate::workspace_state::UiState(saved))
    }
}
