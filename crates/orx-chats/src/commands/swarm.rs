use std::collections::{HashMap, HashSet};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::chats::check_agent;
use super::Cx;
use crate::harness;
use crate::store::{
    is_terminal_status, now_ms, Store, StoredAgentSelection, StoredSwarm, StoredSwarmMember,
    StoredSwarmPost, StoredSwarmQuestion, SwarmConfig, TurnStoreExt,
};
use crate::swarm::{self, StartSwarmRequest, SwapBy};
use orx_runs::commands::ApiRun;
use orx_store::api_error::{bad_request, not_found, ApiError};
use orx_system::command::StatusCode;
use orx_turns::commands::harnesses::{harnesses_payload, HarnessQuery};

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateSwarmBody {
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub source_session_id: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    pub goal: String,
    #[serde(default)]
    pub config: SwarmConfig,
    #[serde(default = "default_true")]
    pub launch_turns: bool,
}

pub fn default_true() -> bool {
    true
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreatePostBody {
    pub body: String,
    #[serde(default)]
    pub reply_to: Option<i64>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MarkReadBody {
    pub post_id: i64,
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ControlSwarmBody {
    pub action: String,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(flatten)]
    pub limits: swarm::SwarmLimitChange,
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CheckinControlBody {
    pub action: String,
    #[serde(default)]
    pub interval_ms: Option<i64>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AnswerQuestionBody {
    #[serde(default)]
    pub answers: Vec<String>,
    #[serde(default)]
    pub note: Option<String>,
}

pub async fn create_swarm(
    state: &Cx,
    project_id: String,
    body: CreateSwarmBody,
) -> Result<SwarmDetail, ApiError> {
    let _admission = state.gates.admit_project(&project_id)?;
    let (swarm, _members) = swarm::start_swarm(
        &state.chat,
        &state.swarm_coordinator,
        StartSwarmRequest {
            project_id,
            session_id: body.session_id,
            source_session_id: body.source_session_id,
            title: body.title,
            goal: body.goal,
            config: body.config,
        },
        body.launch_turns,
    )
    .await
    .map_err(|err| ApiError(StatusCode::BAD_REQUEST, err.to_string()))?;
    let detail = build_swarm_detail(state, &swarm).await?;
    Ok(detail)
}

pub async fn control_swarm(
    state: &Cx,
    swarm_id: String,
    body: ControlSwarmBody,
) -> Result<SwarmDetail, ApiError> {
    state.gates.reject_if_moving()?;
    let updated = swarm::control_swarm(
        &state.chat,
        &state.swarm_coordinator,
        &swarm_id,
        &body.action,
        body.reason.as_deref(),
        &body.limits,
    )
    .await
    .map_err(|err| ApiError(StatusCode::BAD_REQUEST, err.to_string()))?;
    crate::telemetry::capture_swarm_control(&body.action);
    let detail = build_swarm_detail(state, &updated).await?;
    Ok(detail)
}

pub async fn control_swarm_checkin(
    state: &Cx,
    swarm_id: String,
    body: CheckinControlBody,
) -> Result<SwarmDetail, ApiError> {
    state.gates.reject_if_moving()?;
    let updated = swarm::control_swarm_checkin(
        &state.chat,
        &state.swarm_coordinator,
        &swarm_id,
        &body.action,
        body.interval_ms,
    )
    .await
    .map_err(|err| ApiError(StatusCode::BAD_REQUEST, err.to_string()))?;
    if let Some(action) = match body.action.as_str() {
        "now" => Some("checkin_now"),
        "pause" => Some("checkin_pause"),
        "resume" => Some("checkin_resume"),
        "set_interval" => Some("checkin_interval"),
        _ => None,
    } {
        crate::telemetry::capture_swarm_control(action);
    }
    let detail = build_swarm_detail(state, &updated).await?;
    Ok(detail)
}

#[derive(Deserialize, JsonSchema)]
pub struct SwitchMemberAgentBody {
    pub agent: StoredAgentSelection,
}

pub async fn switch_member_agent(
    state: &Cx,
    swarm_id: String,
    member_id: String,
    body: SwitchMemberAgentBody,
) -> Result<SwarmDetail, ApiError> {
    state.gates.reject_if_moving()?;
    let mut agent = body.agent;
    check_agent(&agent)?;
    let catalog = harnesses_payload(&state.harnesses, &HarnessQuery::default()).await;
    agent.model = harness::selected_model(
        &catalog,
        &agent.harness,
        agent.profile.as_deref(),
        agent.model.as_deref(),
    )
    .map_err(bad_request)?;
    swarm::switch_member_agent(
        &state.chat,
        &state.swarm_coordinator,
        &swarm_id,
        &member_id,
        agent,
        SwapBy::User,
    )
    .await
    .map_err(bad_request)?;
    let updated = Store::open()?
        .get_swarm(&swarm_id)?
        .ok_or_else(|| not_found("swarm"))?;
    Ok(build_swarm_detail(state, &updated).await?)
}

pub async fn answer_swarm_question(
    state: &Cx,
    swarm_id: String,
    question_id: String,
    body: AnswerQuestionBody,
) -> Result<StoredSwarmQuestion, ApiError> {
    state.gates.reject_if_moving()?;
    swarm::answer_question_as_operator(
        &state.chat,
        &state.swarm_coordinator,
        &swarm_id,
        &question_id,
        &body.answers,
        body.note.as_deref(),
    )
    .await
    .map_err(map_question_resolve_error)
}

pub fn map_question_resolve_error(err: swarm::QuestionResolveError) -> ApiError {
    match err {
        swarm::QuestionResolveError::NotFound(msg) => ApiError(StatusCode::NOT_FOUND, msg),
        swarm::QuestionResolveError::AlreadyResolved(msg) => ApiError(StatusCode::CONFLICT, msg),
        swarm::QuestionResolveError::BadRequest(msg) => ApiError(StatusCode::BAD_REQUEST, msg),
        swarm::QuestionResolveError::Internal(err) => ApiError::from(err),
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SwarmDetail {
    pub swarm: StoredSwarm,
    pub members: Vec<SwarmMemberRow>,
    pub posts: Vec<StoredSwarmPost>,
    pub questions: Vec<StoredSwarmQuestion>,
    pub spent_usd: Option<f64>,
    pub spend: SwarmSpendView,
    pub shown_runs: Vec<SwarmShownRun>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(rename = "SwarmMemberRow")]
pub struct SwarmMemberRow {
    #[serde(flatten)]
    pub member: StoredSwarmMember,
    pub busy: bool,
    pub spent_usd: f64,
    pub active_runs: usize,
    pub failing: Option<MemberFailing>,
    pub pending_agent: Option<StoredAgentSelection>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemberFailing {
    pub cause: Option<crate::harness::FailureCause>,
    pub resets_at: Option<i64>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(rename = "SwarmSpend")]
pub struct SwarmSpendView {
    pub agents_usd: Option<f64>,
    pub compute_usd: f64,
    pub agents_billed: bool,
    pub compute_billed: bool,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SwarmShownRun {
    pub session_id: String,
    pub run: ApiRun,
    pub experiment_name: Option<String>,
    pub experiment_slug: String,
    pub run_no: i64,
    pub run_count: i64,
}

pub async fn build_swarm_detail(
    state: &Cx,
    swarm: &StoredSwarm,
) -> crate::error::Result<SwarmDetail> {
    let store = Store::open()?;
    let members = store.list_swarm_members(&swarm.id)?;
    let posts = store.list_recent_swarm_posts(&swarm.id, 5_000)?;
    let questions = store.list_swarm_questions(&swarm.id)?;
    let member_session_ids = swarm::swarm_member_session_ids(&members);

    let project_runs = store.list_runs_by_project(&swarm.project_id)?;
    let mut active_runs_by_session: HashMap<&str, usize> = HashMap::new();
    for run in &project_runs {
        if !is_terminal_status(&run.status) {
            if let Some(sid) = run.chat_session_id.as_deref() {
                *active_runs_by_session.entry(sid).or_default() += 1;
            }
        }
    }

    let now = now_ms();
    let subscriptions = swarm::subscription_accounts(&state.chat).await;
    let spend = swarm::swarm_spend(&store, swarm, subscriptions.as_ref(), now)?;
    let agents_billed = match &subscriptions {
        Some(subscriptions) => members
            .iter()
            .any(|member| !subscriptions.contains(&swarm::provider_of(member))),
        None => swarm.config.spend_limit_usd.is_some(),
    };
    let compute_billed = swarm
        .config
        .compute_backend
        .as_deref()
        .is_some_and(|backend| {
            let kind = if backend.ends_with("_job") {
                backend.to_string()
            } else {
                format!("{backend}_job")
            };
            crate::spend::BILLED.contains(&kind.as_str())
        });
    let mut member_rows = Vec::with_capacity(members.len());
    for member in &members {
        let busy = state.chat.is_busy(&member.session_id).await;
        let active_runs = active_runs_by_session
            .get(member.session_id.as_str())
            .copied()
            .unwrap_or(0);
        let listed_usd: u64 = store
            .chat_cost(&member.session_id)?
            .into_iter()
            .filter(|cost| cost.currency == "USD")
            .map(|cost| cost.micros)
            .sum();
        member_rows.push(SwarmMemberRow {
            member: member.clone(),
            busy,
            spent_usd: listed_usd as f64 / 1e6,
            active_runs,
            failing: swarm::member_failure(&store, member, now)?.map(|failure| MemberFailing {
                cause: failure.cause,
                resets_at: failure.resets_at,
            }),
            pending_agent: state.chat.queued_agent_switch(&member.session_id),
        });
    }

    let mut listed = HashSet::new();
    let shown_runs: Vec<SwarmShownRun> = store
        .chat_shown_runs()?
        .into_iter()
        .filter(|item| member_session_ids.contains(&item.session_id))
        .filter(|item| listed.insert(item.run.id.clone()))
        .filter_map(|item| {
            let run = ApiRun::new(&store, &item.run).ok()?;
            let session_id = item
                .run
                .chat_session_id
                .filter(|owner| member_session_ids.contains(owner))
                .unwrap_or(item.session_id);
            Some(SwarmShownRun {
                session_id,
                run,
                experiment_name: item.experiment_name,
                experiment_slug: item.experiment_slug,
                run_no: item.run_no,
                run_count: item.run_count,
            })
        })
        .collect();

    Ok(SwarmDetail {
        swarm: swarm.clone(),
        members: member_rows,
        posts,
        questions,
        spent_usd: spend.agents_usd,
        spend: SwarmSpendView {
            agents_usd: spend.agents_usd,
            compute_usd: spend.compute_usd,
            agents_billed,
            compute_billed,
        },
        shown_runs,
    })
}
