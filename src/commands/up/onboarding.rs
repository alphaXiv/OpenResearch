use super::*;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct CompleteOnboardingReq {
    profile: Option<String>,
    #[schemars(with = "String")]
    harness: agents::Harness,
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
    papers: Vec<system::settings::ProfilePaper>,
}

const RESEARCH_AREAS: [&str; 4] = ["AI/ML", "Biology", "Physics", "Other"];

fn normalize_research_profile(
    research_areas: Vec<String>,
    other_area: Option<String>,
    background: Option<String>,
    papers: Vec<system::settings::ProfilePaper>,
) -> std::result::Result<system::settings::ResearchProfile, ApiError> {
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
    Ok(system::settings::ResearchProfile {
        research_areas: normalized_areas,
        other_area,
        background: background.filter(|value| !value.trim().is_empty()),
        papers,
    })
}

pub(super) struct CompleteOnboarding;

#[derive(Serialize, schemars::JsonSchema)]
pub(super) struct OnboardingCompletion {
    project: ProjectView,
    selection: local::demo::DemoSelection,
}

impl command::Command for CompleteOnboarding {
    const NAME: &'static str = "onboarding.complete";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/onboarding/complete";
    type Path = ();
    type Input = CompleteOnboardingReq;
    type Output = OnboardingCompletion;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        cx: command::Cx,
        (): (),
        req: CompleteOnboardingReq,
    ) -> std::result::Result<OnboardingCompletion, ApiError> {
        let state = cx.state;
        state.lifecycle.reject_if_moving()?;
        if agents::agent(&req.harness).is_none() {
            return Err(bad_request(format!("unknown agent: {}", req.harness)));
        }
        let nonempty = |value: Option<String>| value.filter(|item| !item.trim().is_empty());
        let permission_mode = nonempty(req.permission_mode);
        if permission_mode.as_deref().is_some_and(|mode| {
            agents::harness_options(&req.harness)
                .and_then(|options| options.permission_mode(mode))
                .is_none()
        }) {
            return Err(bad_request(
                "invalid permission mode for the selected agent",
            ));
        }
        if let Some(profile) = &req.profile {
            agents::profiles::home(profile, &req.harness).map_err(bad_request)?;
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
                if let Err(error) =
                    system::settings::update(|settings| settings.set_profile(profile))
                {
                    eprintln!("orx up: could not save the research profile: {error:#}");
                }
            }
            let completion = local::demo::complete_onboarding(selection)?;
            let store = Store::open()?;
            account::update_ui_state(
                &store,
                &UiStateChanges {
                    preferred_agent: Some(serde_json::to_value(StoredAgentSelection {
                        profile: completion.selection.profile.clone(),
                        harness: completion.selection.harness.clone(),
                        model: completion.selection.model.clone(),
                        service_tier: None,
                        permission_mode: preferred_permission_mode(
                            &completion.selection.harness,
                            completion.selection.permission_mode.clone(),
                        ),
                        reasoning_level: completion.selection.reasoning_level.clone(),
                    })?),
                    onboarding_completed: Some(true),
                    ..Default::default()
                },
            )?;
            Ok(completion)
        })
        .await
        .context("demo seed task failed")
        .map_err(ApiError::from)??;
        if completion.newly_created {
            account::telemetry::capture(account::telemetry::Event::OnboardingCompleted);
            if let Some(profile) = &profile_for_event {
                account::telemetry::capture(account::telemetry::Event::OnboardingResearchProfile(
                    profile,
                ));
            }
        }
        Ok(OnboardingCompletion {
            project: ProjectView::of(completion.project),
            selection: completion.selection,
        })
    }
}

pub(super) struct GetProfile;

impl command::Command for GetProfile {
    const NAME: &'static str = "settings.profile.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/settings/profile";
    type Path = ();
    type Input = ();
    type Output = system::settings::ResearchProfile;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        _: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<system::settings::ResearchProfile, ApiError> {
        Ok(
            tokio::task::spawn_blocking(|| system::settings::read().map(|s| s.profile()))
                .await
                .context("profile task failed")
                .map_err(ApiError::from)??,
        )
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct SetProfileReq {
    #[serde(default)]
    research_areas: Vec<String>,
    #[serde(default)]
    other_area: Option<String>,
    #[serde(default)]
    background: Option<String>,
    #[serde(default)]
    papers: Vec<system::settings::ProfilePaper>,
}

fn profile_settings_update(
    req: SetProfileReq,
    current: system::settings::ResearchProfile,
) -> std::result::Result<system::settings::ResearchProfile, ApiError> {
    if req.research_areas.is_empty() {
        Ok(system::settings::ResearchProfile {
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

pub(super) struct SetProfile;

impl command::Command for SetProfile {
    const NAME: &'static str = "settings.profile.set";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/settings/profile";
    type Path = ();
    type Input = SetProfileReq;
    type Output = system::settings::ResearchProfile;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        _: command::Cx,
        (): (),
        req: SetProfileReq,
    ) -> std::result::Result<system::settings::ResearchProfile, ApiError> {
        tokio::task::spawn_blocking(move || {
            let profile = profile_settings_update(req, system::settings::read()?.profile())?;
            system::settings::update(|settings| settings.set_profile(profile))
                .context("could not save profile")
                .map_err(ApiError::from)?;
            Ok(system::settings::read()?.profile())
        })
        .await
        .context("profile task failed")
        .map_err(ApiError::from)?
    }
}
