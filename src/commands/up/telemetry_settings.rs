use super::*;

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct TelemetrySettings {
    enabled: bool,
    preference_enabled: bool,
    locked: bool,
    reason: Option<&'static str>,
}

fn telemetry_settings_json() -> TelemetrySettings {
    let preference_enabled = account::telemetry::preference_enabled();
    match account::telemetry::effective_disabled_reason() {
        None => TelemetrySettings {
            enabled: true,
            preference_enabled,
            locked: false,
            reason: None,
        },
        Some(r) => TelemetrySettings {
            enabled: false,
            preference_enabled,
            locked: !matches!(r, account::telemetry::DisabledReason::Persisted),
            reason: Some(r.as_str()),
        },
    }
}

pub(super) struct GetTelemetrySettings;

impl command::Command for GetTelemetrySettings {
    const NAME: &'static str = "settings.telemetry.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/settings/telemetry";
    type Path = ();
    type Input = ();
    type Output = TelemetrySettings;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        _: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<TelemetrySettings, ApiError> {
        tokio::task::spawn_blocking(telemetry_settings_json)
            .await
            .map_err(|e| ApiError::from(anyhow!("telemetry task failed: {e}")))
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct UiEventReq {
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

pub(super) struct RecordUiEvent;

impl command::Command for RecordUiEvent {
    const NAME: &'static str = "telemetry.event";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/telemetry/event";
    type Path = ();
    type Input = UiEventReq;
    type Output = Acknowledged;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        _: command::Cx,
        (): (),
        req: UiEventReq,
    ) -> std::result::Result<Acknowledged, ApiError> {
        match req.name.as_str() {
            "demo_welcome_choice" => {
                if let Some(choice) = req.choice.as_deref() {
                    account::telemetry::capture(account::telemetry::Event::DemoWelcomeChoice(
                        choice,
                    ));
                }
            }
            "onboarding_step_viewed" => {
                if let Some(step) = req.step.as_deref() {
                    account::telemetry::capture(account::telemetry::Event::OnboardingStepViewed(
                        step,
                    ));
                }
            }
            "demo_experiment_started" => {
                if let (Some(kind), Some(experiment)) =
                    (req.kind.as_deref(), req.experiment.as_deref())
                {
                    account::telemetry::capture(account::telemetry::Event::DemoExperimentStarted {
                        kind,
                        experiment,
                    });
                }
            }
            "project_starter_clicked" => {
                if let Some(slot) = req.slot {
                    account::telemetry::capture(account::telemetry::Event::ProjectStarterClicked(
                        slot,
                    ));
                }
            }
            "first_action" => {
                if let (Some(surface), Some(action)) =
                    (req.surface.as_deref(), req.action.as_deref())
                {
                    account::telemetry::capture(account::telemetry::Event::FirstAction {
                        surface,
                        action,
                    });
                }
            }
            "model_callout" => {
                if let (Some(kind), Some(action), Some(model), Some(harness)) =
                    (&req.kind, &req.action, &req.model, &req.harness)
                {
                    let harness = harness.trim();
                    account::telemetry::capture(account::telemetry::Event::ModelCallout {
                        kind,
                        action,
                        model,
                        harness: agents::telemetry_id(harness).unwrap_or(harness),
                    });
                }
            }
            "model_picked" => {
                if let (Some(section), Some(model), Some(harness), Some(new), Some(free)) =
                    (&req.section, &req.model, &req.harness, req.new, req.free)
                {
                    let harness = harness.trim();
                    account::telemetry::capture(account::telemetry::Event::ModelPicked {
                        section,
                        model,
                        harness: agents::telemetry_id(harness).unwrap_or(harness),
                        new,
                        free,
                    });
                }
            }
            "announcement" => {
                if let (Some(id), Some(action)) = (&req.announcement, &req.action) {
                    account::telemetry::capture(account::telemetry::Event::Announcement {
                        id,
                        action,
                    });
                }
            }
            "pane_opened" => {
                if let Some(pane) = req.pane.as_deref() {
                    account::telemetry::capture(account::telemetry::Event::PaneOpened(pane));
                }
            }
            _ => return Ok(Acknowledged { ok: false }),
        }
        Ok(Acknowledged { ok: true })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct SetTelemetryReq {
    enabled: bool,
}

pub(super) struct SetTelemetrySettings;

impl command::Command for SetTelemetrySettings {
    const NAME: &'static str = "settings.telemetry.set";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/settings/telemetry";
    type Path = ();
    type Input = SetTelemetryReq;
    type Output = TelemetrySettings;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        _: command::Cx,
        (): (),
        req: SetTelemetryReq,
    ) -> std::result::Result<TelemetrySettings, ApiError> {
        let enabled = req.enabled;
        account::telemetry::record_consent(enabled).await;
        tokio::task::spawn_blocking(move || {
            account::telemetry::set_persisted_disabled(!enabled)
                .map_err(|e| ApiError::from(anyhow!("could not save telemetry setting: {e}")))?;
            Ok(telemetry_settings_json())
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("telemetry task failed: {e}")))?
    }
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
pub(super) struct BugReportSettings {
    linear: bool,
}

pub(super) struct GetBugReportSettings;

impl command::Command for GetBugReportSettings {
    const NAME: &'static str = "settings.bugReports.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/settings/bug-reports";
    type Path = ();
    type Input = ();
    type Output = BugReportSettings;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        _: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<BugReportSettings, ApiError> {
        tokio::task::spawn_blocking(|| {
            let linear = crate::config::linear_bug_reports().map_err(ApiError::from)?;
            Ok(BugReportSettings { linear })
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("bug report settings task failed: {e}")))?
    }
}

pub(super) struct SetBugReportSettings;

impl command::Command for SetBugReportSettings {
    const NAME: &'static str = "settings.bugReports.set";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/settings/bug-reports";
    type Path = ();
    type Input = BugReportSettings;
    type Output = BugReportSettings;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        _: command::Cx,
        (): (),
        req: BugReportSettings,
    ) -> std::result::Result<BugReportSettings, ApiError> {
        tokio::task::spawn_blocking(move || {
            crate::config::set_linear_bug_reports(req.linear).map_err(ApiError::from)?;
            Ok(req)
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("bug report settings task failed: {e}")))?
    }
}
