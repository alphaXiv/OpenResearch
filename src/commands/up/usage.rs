use tokio::sync::broadcast::error::RecvError;

use super::*;
use crate::local::spend::{ChatSpend, UsageReport};
use agents::usage::{Reader, Sweep, PLANS};
use chats::db::ChatsDb;
use turns::db::TurnsDb;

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
                    agent: TurnsDb(&store).chat_cost(&id)?,
                    compute: ::runs::spend::chat_compute(&store, &id, now)?,
                })
            })
            .transpose()?;
        let week = local::spend::seven_days(&store, now, plans.as_deref())?;
        Ok(UsageReport {
            plans,
            chat,
            limits: ChatsDb(&store).usage_limits()?,
            ..week
        })
    })
    .await
    .map_err(|error| anyhow!("Reading usage stopped: {error}"))??;
    Ok(report)
}

async fn read_plans(state: AppState, force: bool, sweep: Sweep<'static>) {
    PLANS.sync(readers(&state).await);
    let started = std::time::Instant::now();
    let readers = PLANS.claim(None, started, force);
    let plans = PLANS.read(readers).await;
    for plan in plans {
        if let Err(error) = state.chat.usage_limit(chats::LimitChange::Reconcile {
            plan: &plan,
            started,
        }) {
            eprintln!(
                "orx up: could not reconcile {}'s usage limit: {error:#}",
                plan.harness
            );
        }
    }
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
            entry["off"] = json!(agents::models::routes::turned_off(entry, &hidden));
            agents::usage::reader(entry)
        })
        .collect()
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct ClearLimitRequest {
    model: Option<String>,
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
            .usage_limit(chats::LimitChange::Clear {
                account: (request.harness.as_str(), request.profile.as_deref()),
                model: request.model.as_deref(),
            })
            .map_err(|error| {
                anyhow!(
                    "Could not clear {}'s usage limit: {error:#}",
                    request.harness
                )
            })?;
        Ok(Acknowledged { ok: true })
    }
}
