use crate::store::StoreExt;
use schemars::JsonSchema;
use tokio::sync::broadcast::error::RecvError;

use super::*;
use crate::local::harness::codex::{AccountError, ResetOutcome};
use crate::local::usage::{ChatSpend, Reader, Sweep, UsageReport, PLANS};
use crate::ui_event::UiEvent;

const SIGN_IN_CHECK: Duration = Duration::from_secs(120);

#[derive(Deserialize, JsonSchema)]
pub(crate) struct UsageQuery {
    chat: Option<String>,
}

pub(super) async fn report(
    state: &AppState,
    query: UsageQuery,
    force: bool,
) -> std::result::Result<UsageReport, ApiError> {
    if let Some(sweep) = PLANS.begin_sweep(std::time::Instant::now(), force) {
        tokio::spawn(read_plans(state.clone(), force, sweep));
    }

    let plans = PLANS.report();
    let now = crate::store::now_ms();
    let report = tokio::task::spawn_blocking(move || -> Result<UsageReport> {
        let store = Store::open()?;
        let chat = query
            .chat
            .map(|id| -> Result<ChatSpend> {
                Ok(ChatSpend {
                    agent: store.chat_cost(&id)?,
                    compute: local::spend::chat_compute(&store, &id, now)?,
                })
            })
            .transpose()?;
        let week = local::spend::seven_days(&store, now, plans.as_deref())?;
        Ok(UsageReport {
            plans,
            days: week.days,
            agents: week.agents,
            compute: week.compute,
            limits: store.usage_limits()?,
            chat,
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
            &state.chat.codex,
        )
        .await;
    drop(sweep);
    state.chat.emit_event(UiEvent::UsageChanged {});
}

async fn readers(state: &AppState) -> Vec<Reader> {
    let mut events = state.chat.subscribe();
    let deadline = tokio::time::Instant::now() + SIGN_IN_CHECK;
    let query = HarnessQuery::default();
    let mut payload = harnesses_payload(&state.catalog, &query).await;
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
        payload = harnesses_payload(&state.catalog, &query).await;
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
            entry["off"] = json!(local::model_routes::turned_off(entry, &hidden));
            Reader::from_entry(entry)
        })
        .collect()
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ClearLimitRequest {
    harness: String,
    profile: Option<String>,
}

pub(super) fn clear_limit(
    state: &AppState,
    request: ClearLimitRequest,
) -> std::result::Result<(), ApiError> {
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
    Ok(())
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ResetRequest {
    profile: Option<String>,
    credit_id: Option<String>,
    attempt: String,
}

#[derive(Serialize, JsonSchema)]
#[schemars(rename = "UsageReset")]
pub(crate) struct Reset {
    outcome: ResetOutcome,
}

pub(super) async fn reset(
    state: &AppState,
    request: ResetRequest,
) -> std::result::Result<Reset, ApiError> {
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
    let consumed = local::harness::codex::consume_reset(
        &state.chat.codex,
        profile,
        &reader.bin,
        home.as_deref(),
        request.credit_id.as_deref(),
        &request.attempt,
    )
    .await;

    let claimed = PLANS.claim(Some(("codex", profile)), std::time::Instant::now(), true);
    PLANS.read(claimed, &state.chat.codex).await;
    state.chat.emit_event(UiEvent::UsageChanged {});

    let outcome = consumed.map_err(|error| match error {
        AccountError::Unsupported => ApiError(
            StatusCode::CONFLICT,
            match &reader.version {
                Some(version) => {
                    format!("Codex {version} can't use resets. Update Codex, then try again.")
                }
                None => {
                    "This version of Codex can't use resets. Update Codex, then try again.".into()
                }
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
    Ok(Reset { outcome })
}
