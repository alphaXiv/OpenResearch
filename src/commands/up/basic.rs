use super::harnesses::selected_chat_model;
use super::projects::project_json;
use super::settings::{normalize_research_profile, preferred_permission_mode};
use super::*;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/health", get(health))
        .route("/api/file-manager", get(file_manager))
        .route("/api/onboarding/complete", post(complete_onboarding))
        .route("/api/announcement", get(announcement::announcement))
        .route(
            "/api/announcement/dismiss",
            post(announcement::dismiss_announcement),
        )
}

async fn health(State(state): State<AppState>) -> Json<Value> {
    Json(json!({
        "ok": true,
        "version": env!("CARGO_PKG_VERSION"),
        "dashboardProtocol": crate::commands::up_remote::DASHBOARD_PROTOCOL,
        "instanceId": state.remote_instance_id,
    }))
}

async fn file_manager(
    Query(query): Query<std::collections::HashMap<String, String>>,
) -> Json<Value> {
    let locale = query.get("locale").cloned().unwrap_or_default();
    let name = tokio::task::spawn_blocking(move || crate::editors::file_manager_name(&locale))
        .await
        .ok()
        .flatten();
    Json(json!({ "os": std::env::consts::OS, "name": name }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CompleteOnboardingReq {
    profile: Option<String>,
    harness: String,
    model: Option<String>,
    permission_mode: Option<String>,
    reasoning_level: Option<String>,
    #[serde(default)]
    research_areas: Vec<String>,
    #[serde(default)]
    other_area: Option<String>,
    #[serde(default)]
    background: Option<String>,
    #[serde(default)]
    papers: Vec<crate::telemetry::ProfilePaper>,
}

async fn complete_onboarding(
    State(state): State<AppState>,
    Json(req): Json<CompleteOnboardingReq>,
) -> ApiResult {
    reject_if_moving(&state)?;
    if !local::harness::is_chat_harness(&req.harness) {
        return Err(bad_request(format!("unknown agent: {}", req.harness)));
    }
    let nonempty = |value: Option<String>| value.filter(|item| !item.trim().is_empty());
    let permission_mode = nonempty(req.permission_mode);
    if permission_mode
        .as_deref()
        .is_some_and(|mode| local::harness::permission_mode_for(&req.harness, mode).is_none())
    {
        return Err(bad_request(
            "invalid permission mode for the selected agent",
        ));
    }
    if let Some(profile) = &req.profile {
        local::agent_profiles::home(profile, &req.harness).map_err(bad_request)?;
    }
    let model = selected_chat_model(
        &state,
        &req.harness,
        req.profile.as_deref(),
        req.model.as_deref(),
    )
    .await
    .map_err(bad_request)?;
    let selection = local::demo::DemoSelection {
        profile: req.profile,
        harness: req.harness,
        model,
        permission_mode,
        reasoning_level: nonempty(req.reasoning_level),
    };
    let profile = (!req.research_areas.is_empty())
        .then(|| {
            normalize_research_profile(
                req.research_areas,
                req.other_area,
                req.background,
                req.papers,
            )
        })
        .transpose()?;
    let profile_for_event = profile.clone();
    let completion = tokio::task::spawn_blocking(move || -> Result<_> {
        if let Some(profile) = profile {
            let _ = crate::telemetry::set_profile(profile);
        }
        let completion = local::demo::complete_onboarding(selection)?;
        let store = Store::open()?;
        store.set_preferred_agent(&StoredAgentSelection {
            profile: completion.selection.profile.clone(),
            harness: completion.selection.harness.clone(),
            model: completion.selection.model.clone(),
            service_tier: None,
            permission_mode: preferred_permission_mode(
                &completion.selection.harness,
                completion.selection.permission_mode.clone(),
            ),
            reasoning_level: completion.selection.reasoning_level.clone(),
        })?;
        store.set_onboarding_completed(true)?;
        Ok(completion)
    })
    .await
    .map_err(|e| ApiError::from(anyhow!("demo seed task failed: {e}")))??;
    if completion.newly_created {
        crate::telemetry::capture_onboarding_completed();
        if let Some(profile) = &profile_for_event {
            crate::telemetry::capture_onboarding_research_profile(profile);
        }
    }
    Ok(Json(json!({
        "project": project_json(&completion.project),
        "selection": completion.selection,
    })))
}
