use tokio::sync::broadcast::error::RecvError;

use super::*;
use agents::usage::{PlanUsage, Reader, Sweep, PLANS};

const LIMIT_CHECK: Duration = Duration::from_secs(5 * 60);
const SIGN_IN_CHECK: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct UsageReport {
    #[schemars(schema_with = "system::schema::nullable::<Vec<PlanUsage>>")]
    plans: Option<Vec<PlanUsage>>,
    days: Vec<String>,
    agents: Vec<::runs::spend::AgentSpend>,
    compute: Vec<::runs::spend::BackendSpend>,
    limits: Vec<chats::commands::UsageLimit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    chat: Option<ChatSpend>,
}

#[derive(Debug, Clone, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct ChatSpend {
    agent: Vec<system::usage::Cost>,
    #[schemars(schema_with = "system::schema::nullable::<::runs::spend::ChatCompute>")]
    compute: Option<::runs::spend::ChatCompute>,
}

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
    state: Server,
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
                    agent: turns::Turns::chat_cost(&store, &id)?,
                    compute: ::runs::spend::chat_compute(&store, &id, now)?,
                })
            })
            .transpose()?;
        let week = ::runs::spend::seven_days(crate::OWNERS, &store, now, plans.as_deref())?;
        Ok(UsageReport {
            plans,
            days: week.days,
            agents: week.agents,
            compute: week.compute,
            limits: chats::Chats::usage_limits(&store)?,
            chat,
        })
    })
    .await
    .map_err(|error| anyhow!("Reading usage stopped: {error}"))??;
    Ok(report)
}

pub(super) async fn keep_checking_limits(state: Server) {
    loop {
        tokio::time::sleep(system::clock::paced(LIMIT_CHECK)).await;
        match Store::open().and_then(|store| chats::Chats::usage_limits(&store)) {
            Ok(limits) if limits.is_empty() => continue,
            Ok(_) => {}
            Err(error) => {
                eprintln!("orx up: could not read the accounts out of usage: {error:#}");
                continue;
            }
        }
        if let Some(sweep) = PLANS.begin_sweep(std::time::Instant::now(), false) {
            read_plans(state.clone(), false, sweep).await;
        }
    }
}

async fn read_plans(state: Server, force: bool, sweep: Sweep<'static>) {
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

async fn readers(state: &Server) -> Vec<Reader> {
    let mut events = state.events.subscribe();
    let deadline = tokio::time::Instant::now() + SIGN_IN_CHECK;
    let query = HarnessQuery::default();
    let mut payload = state.harnesses.payload(&query).await;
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
        payload = state.harnesses.payload(&query).await;
    }
    let hidden = match Store::open().and_then(|store| account::ui_state(&store)) {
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
    #[schemars(with = "String")]
    harness: agents::Harness,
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
        state
            .chat
            .usage_limit(chats::LimitChange::Clear {
                account: (&request.harness, request.profile.as_deref()),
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
