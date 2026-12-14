use tokio::sync::broadcast::error::RecvError;

use super::*;
use crate::local::spend::{ChatSpend, UsageReport};
use agents::codex::{AccountError, ResetOutcome};
use agents::usage::{Reader, Sweep, PLANS};

const SIGN_IN_CHECK: Duration = Duration::from_secs(120);

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct UsageQuery {
    chat: Option<String>,
}

pub(super) struct GetUsage;

impl command::Command for GetUsage {
    const NAME: &'static str = "usage.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/usage";
    type Path = ();
    type Input = UsageQuery;
    type Output = UsageReport;
    type Error = ApiError;
    type Cx = super::command::Cx;

    async fn handle(
        cx: command::Cx,
        (): (),
        query: UsageQuery,
    ) -> std::result::Result<UsageReport, ApiError> {
        report(cx.state, query, false).await
    }
}

pub(super) struct RefreshUsage;

impl command::Command for RefreshUsage {
    const NAME: &'static str = "usage.refresh";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/usage/refresh";
    const QUERY: bool = true;
    type Path = ();
    type Input = UsageQuery;
    type Output = UsageReport;
    type Error = ApiError;
    type Cx = super::command::Cx;

    async fn handle(
        cx: command::Cx,
        (): (),
        query: UsageQuery,
    ) -> std::result::Result<UsageReport, ApiError> {
        report(cx.state, query, true).await
    }
}

async fn report(
    state: AppState,
    query: UsageQuery,
    force: bool,
) -> std::result::Result<UsageReport, ApiError> {
    if let Some(sweep) = PLANS.begin_sweep(std::time::Instant::now(), force) {
        tokio::spawn(read_plans(state.clone(), force, sweep));
    }

    let plans = PLANS.report();
    let now = system::now_ms();
    let report = tokio::task::spawn_blocking(move || -> Result<UsageReport> {
        let store = Store::open()?;
        let chat = query
            .chat
            .map(|id| -> Result<ChatSpend> {
                Ok(ChatSpend {
                    agent: store.chat_cost(&id)?,
                    compute: ::runs::spend::chat_compute(&store, &id, now)?,
                })
            })
            .transpose()?;
        let week = local::spend::seven_days(&store, now, plans.as_deref())?;
        Ok(UsageReport {
            plans,
            chat,
            limits: store.usage_limits()?,
            ..week
        })
    })
    .await
    .map_err(|error| anyhow!("Reading usage stopped: {error}"))??;
    Ok(report)
}

async fn read_plans(state: AppState, force: bool, sweep: Sweep<'static>) {
    PLANS.sync(readers(&state).await);
    PLANS
        .read(
            PLANS.claim(None, std::time::Instant::now(), force),
            agents::codex::host::host(),
        )
        .await;
    drop(sweep);
    state.events.emit(UiEvent::UsageChanged {});
}

async fn readers(state: &AppState) -> Vec<Reader> {
    let mut events = state.events.subscribe();
    let deadline = tokio::time::Instant::now() + SIGN_IN_CHECK;
    let query = HarnessQuery::default();
    let mut payload = harnesses_payload(state, &query).await;
    while payload_is_provisional(&payload) {
        let checked = async {
            loop {
                match events.recv().await {
                    Ok(UiEvent::HarnessCatalog {}) | Err(RecvError::Lagged(_)) => return true,
                    Ok(_) => {}
                    Err(RecvError::Closed) => return false,
                }
            }
        };
        if tokio::time::timeout_at(deadline, checked).await != Ok(true) {
            break;
        }
        payload = harnesses_payload(state, &query).await;
    }
    let hidden = match Store::open().and_then(|store| store.ui_state()) {
        Ok(ui) => ui.hidden_agents,
        Err(error) => {
            eprintln!(
                "orx up: could not read which agents are turned off, so every plan is read: {error:#}"
            );
            Default::default()
        }
    };
    let entries = payload["harnesses"].as_array_mut().into_iter().flatten();
    entries
        .filter_map(|entry| {
            entry["off"] = json!(agents::model_routes::turned_off(entry, &hidden));
            Reader::from_entry(entry)
        })
        .collect()
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct ClearLimitRequest {
    harness: String,
    profile: Option<String>,
}

pub(super) struct ClearUsageLimit;

impl command::Command for ClearUsageLimit {
    const NAME: &'static str = "usage.limit.clear";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/usage/limit/clear";
    type Path = ();
    type Input = ClearLimitRequest;
    type Output = Acknowledged;
    type Error = ApiError;
    type Cx = super::command::Cx;

    async fn handle(
        cx: command::Cx,
        (): (),
        request: ClearLimitRequest,
    ) -> std::result::Result<Acknowledged, ApiError> {
        let state = cx.state;
        if request.harness.trim().is_empty() {
            return Err(bad_request("A usage limit belongs to an agent."));
        }
        state
            .chat
            .clear_usage_limit((request.harness.as_str(), request.profile.as_deref()))
            .map_err(|error| {
                anyhow!(
                    "Could not clear {}'s usage limit: {error:#}",
                    request.harness
                )
            })?;
        Ok(Acknowledged { ok: true })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct ResetRequest {
    profile: Option<String>,
    credit_id: Option<String>,
    attempt: String,
}

pub(super) struct ResetUsage;

#[derive(Serialize, schemars::JsonSchema)]
pub(super) struct UsageReset {
    outcome: ResetOutcome,
}

impl command::Command for ResetUsage {
    const NAME: &'static str = "usage.reset";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/usage/reset";
    type Path = ();
    type Input = ResetRequest;
    type Output = UsageReset;
    type Error = ApiError;
    type Cx = super::command::Cx;

    async fn handle(
        cx: command::Cx,
        (): (),
        request: ResetRequest,
    ) -> std::result::Result<UsageReset, ApiError> {
        let state = cx.state;
        if request.attempt.trim().is_empty() {
            return Err(bad_request("A reset needs an attempt key."));
        }
        let profile = request.profile.as_deref();
        let Some(reader) = PLANS.reader("codex", profile) else {
            return Err(ApiError(
                StatusCode::NOT_FOUND,
                "This Codex account isn't signed in on this machine anymore.".into(),
            ));
        };
        let home = reader.home()?;
        let consumed = agents::codex::consume_reset(
            agents::codex::host::host(),
            profile,
            &reader.bin,
            home.as_deref(),
            request.credit_id.as_deref(),
            &request.attempt,
        )
        .await;

        let claimed = PLANS.claim(Some(("codex", profile)), std::time::Instant::now(), true);
        PLANS.read(claimed, agents::codex::host::host()).await;
        state.events.emit(UiEvent::UsageChanged {});

        let outcome = consumed.map_err(|error| match error {
            AccountError::Unsupported => ApiError(
                StatusCode::CONFLICT,
                match &reader.version {
                    Some(version) => {
                        format!("Codex {version} can't use resets. Update Codex, then try again.")
                    }
                    None => "This version of Codex can't use resets. Update Codex, then try again."
                        .into(),
                },
            ),
            AccountError::Rejected(message) => ApiError(
                StatusCode::BAD_GATEWAY,
                format!("Codex couldn't use the reset: {message}"),
            ),
            AccountError::Unanswered(message) => ApiError(
                StatusCode::BAD_GATEWAY,
                format!("{message} Try again; it won't use a second reset."),
            ),
        })?;
        if matches!(
            outcome,
            ResetOutcome::Reset | ResetOutcome::NothingToReset | ResetOutcome::AlreadyRedeemed
        ) {
            state.chat.lift_usage_limit(("codex", profile));
        }
        Ok(UsageReset { outcome })
    }
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AntigravityInvocation {
    pub(crate) payload: Value,
    pub(crate) execution_id: Option<String>,
}

pub(crate) struct RecordAntigravityInvocation;

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
pub(crate) struct InvocationRecorded {}

impl command::Command for RecordAntigravityInvocation {
    const NAME: &'static str = "usage.antigravityInvocation";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/usage/antigravity-invocations";
    type Path = ();
    type Input = AntigravityInvocation;
    type Output = InvocationRecorded;
    type Error = ApiError;
    type Cx = super::command::Cx;

    async fn handle(
        _: command::Cx,
        (): (),
        invocation: AntigravityInvocation,
    ) -> std::result::Result<InvocationRecorded, ApiError> {
        blocking_api(move || {
            crate::commands::mcp::record_post_invocation(
                &Store::open()?,
                &invocation.payload,
                invocation.execution_id.as_deref(),
            )?;
            Ok(InvocationRecorded {})
        })
        .await
    }
}
