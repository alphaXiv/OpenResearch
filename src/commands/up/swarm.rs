use std::collections::{HashMap, HashSet};

use axum::http::{Method, StatusCode};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{
    bad_request, check_agent, command, harnesses_payload, not_found, reject_if_moving, ApiError,
    ApiRun, AppState, HarnessQuery, OkReply, SessionPath, OK,
};
use agents::FailureCause;
use chats::swarm::{self, StartSwarmRequest, SwapBy};
use store::{
    is_terminal_status, Store, StoredAgentSelection, StoredSwarm, StoredSwarmMember,
    StoredSwarmPost, StoredSwarmQuestion, SwarmConfig,
};
use system::now_ms;

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct CreateSwarmBody {
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    source_session_id: Option<String>,
    #[serde(default)]
    title: Option<String>,
    goal: String,
    #[serde(default)]
    config: SwarmConfig,
    #[serde(default = "default_true")]
    launch_turns: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct CreatePostBody {
    body: String,
    #[serde(default)]
    reply_to: Option<i64>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct MarkReadBody {
    post_id: i64,
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct ControlSwarmBody {
    action: String,
    #[serde(default)]
    reason: Option<String>,
    #[serde(flatten)]
    limits: swarm::SwarmLimitChange,
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct CheckinControlBody {
    action: String,
    #[serde(default)]
    interval_ms: Option<i64>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct AnswerQuestionBody {
    #[serde(default)]
    answers: Vec<String>,
    #[serde(default)]
    note: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub(super) struct SwarmPath {
    id: String,
}

#[derive(Serialize, JsonSchema)]
pub(super) struct SwarmList {
    swarms: Vec<StoredSwarm>,
}

pub(super) struct ListProjectSwarms;

impl command::Command for ListProjectSwarms {
    const NAME: &'static str = "swarms.list";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/projects/{id}/swarms";
    type Path = SwarmPath;
    type Input = ();
    type Output = SwarmList;
    type Error = ApiError;
    type Cx = super::command::Cx;

    async fn handle(
        _: command::Cx,
        SwarmPath { id: project_id }: SwarmPath,
        (): (),
    ) -> Result<SwarmList, ApiError> {
        let store = Store::open()?;
        let swarms = store.list_project_swarms(&project_id)?;
        Ok(SwarmList { swarms })
    }
}

pub(super) struct CreateSwarm;

impl command::Command for CreateSwarm {
    const NAME: &'static str = "swarms.create";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/projects/{id}/swarms";
    type Path = SwarmPath;
    type Input = CreateSwarmBody;
    type Output = SwarmDetail;
    type Error = ApiError;
    type Cx = super::command::Cx;

    async fn handle(
        cx: command::Cx,
        SwarmPath { id: project_id }: SwarmPath,
        body: CreateSwarmBody,
    ) -> Result<SwarmDetail, ApiError> {
        let state = cx.state;
        let _admission = state.admit_project(&project_id)?;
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
        Ok(build_swarm_detail(&state, &swarm).await?)
    }
}

pub(super) struct GetSwarm;

impl command::Command for GetSwarm {
    const NAME: &'static str = "swarms.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/swarms/{id}";
    type Path = SwarmPath;
    type Input = ();
    type Output = SwarmDetail;
    type Error = ApiError;
    type Cx = super::command::Cx;

    async fn handle(
        cx: command::Cx,
        SwarmPath { id: swarm_id }: SwarmPath,
        (): (),
    ) -> Result<SwarmDetail, ApiError> {
        let store = Store::open()?;
        let Some(swarm) = store.get_swarm(&swarm_id)? else {
            return Err(not_found("swarm"));
        };
        Ok(build_swarm_detail(&cx.state, &swarm).await?)
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
pub(super) enum SessionSwarm {
    Found(Box<SwarmDetail>),
    Missing { swarm: () },
}

pub(super) struct GetSessionSwarm;

impl command::Command for GetSessionSwarm {
    const NAME: &'static str = "chats.swarm";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/chat/sessions/{id}/swarm";
    type Path = SessionPath;
    type Input = ();
    type Output = SessionSwarm;
    type Error = ApiError;
    type Cx = super::command::Cx;

    async fn handle(
        cx: command::Cx,
        SessionPath { id: session_id }: SessionPath,
        (): (),
    ) -> Result<SessionSwarm, ApiError> {
        let store = Store::open()?;
        let Some(swarm) = store.get_swarm_by_session(&session_id)? else {
            return Ok(SessionSwarm::Missing { swarm: () });
        };
        Ok(SessionSwarm::Found(Box::new(
            build_swarm_detail(&cx.state, &swarm).await?,
        )))
    }
}

#[derive(Serialize, JsonSchema)]
pub(super) struct PostReply {
    post: StoredSwarmPost,
}

pub(super) struct PostSwarmMessage;

impl command::Command for PostSwarmMessage {
    const NAME: &'static str = "swarms.post";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/swarms/{id}/posts";
    type Path = SwarmPath;
    type Input = CreatePostBody;
    type Output = PostReply;
    type Error = ApiError;
    type Cx = super::command::Cx;

    async fn handle(
        cx: command::Cx,
        SwarmPath { id: swarm_id }: SwarmPath,
        body: CreatePostBody,
    ) -> Result<PostReply, ApiError> {
        let state = cx.state;
        reject_if_moving(&state)?;
        let post = swarm::post_as_user(
            &state.chat,
            &state.swarm_coordinator,
            &swarm_id,
            &body.body,
            body.reply_to,
        )
        .await
        .map_err(|err| ApiError(StatusCode::BAD_REQUEST, err.to_string()))?;
        Ok(PostReply { post })
    }
}

pub(super) struct MarkSwarmRead;

impl command::Command for MarkSwarmRead {
    const NAME: &'static str = "swarms.markRead";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/swarms/{id}/read";
    type Path = SwarmPath;
    type Input = MarkReadBody;
    type Output = OkReply;
    type Error = ApiError;
    type Cx = super::command::Cx;

    async fn handle(
        cx: command::Cx,
        SwarmPath { id: swarm_id }: SwarmPath,
        body: MarkReadBody,
    ) -> Result<OkReply, ApiError> {
        let store = Store::open()?;
        let Some(swarm) = store.get_swarm(&swarm_id)? else {
            return Err(not_found("swarm"));
        };
        store.mark_swarm_user_read(&swarm_id, body.post_id)?;
        swarm::emit_swarm_updated(&cx.state.chat, &swarm);
        Ok(OK)
    }
}

pub(super) struct ControlSwarm;

impl command::Command for ControlSwarm {
    const NAME: &'static str = "swarms.control";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/swarms/{id}/control";
    type Path = SwarmPath;
    type Input = ControlSwarmBody;
    type Output = SwarmDetail;
    type Error = ApiError;
    type Cx = super::command::Cx;

    async fn handle(
        cx: command::Cx,
        SwarmPath { id: swarm_id }: SwarmPath,
        body: ControlSwarmBody,
    ) -> Result<SwarmDetail, ApiError> {
        let state = cx.state;
        reject_if_moving(&state)?;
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
        account::telemetry::capture_swarm_control(&body.action);
        Ok(build_swarm_detail(&state, &updated).await?)
    }
}

pub(super) struct ControlSwarmCheckin;

impl command::Command for ControlSwarmCheckin {
    const NAME: &'static str = "swarms.checkin";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/swarms/{id}/checkin";
    type Path = SwarmPath;
    type Input = CheckinControlBody;
    type Output = SwarmDetail;
    type Error = ApiError;
    type Cx = super::command::Cx;

    async fn handle(
        cx: command::Cx,
        SwarmPath { id: swarm_id }: SwarmPath,
        body: CheckinControlBody,
    ) -> Result<SwarmDetail, ApiError> {
        let state = cx.state;
        reject_if_moving(&state)?;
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
            account::telemetry::capture_swarm_control(action);
        }
        Ok(build_swarm_detail(&state, &updated).await?)
    }
}

#[derive(Deserialize, JsonSchema)]
pub(super) struct SwitchMemberAgentBody {
    agent: StoredAgentSelection,
}

#[derive(Deserialize, JsonSchema)]
pub(super) struct SwarmMemberPath {
    id: String,
    member_id: String,
}

pub(super) struct SwitchMemberAgent;

impl command::Command for SwitchMemberAgent {
    const NAME: &'static str = "swarms.switchMemberAgent";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/swarms/{id}/members/{member_id}/agent";
    type Path = SwarmMemberPath;
    type Input = SwitchMemberAgentBody;
    type Output = SwarmDetail;
    type Error = ApiError;
    type Cx = super::command::Cx;

    async fn handle(
        cx: command::Cx,
        SwarmMemberPath {
            id: swarm_id,
            member_id,
        }: SwarmMemberPath,
        body: SwitchMemberAgentBody,
    ) -> Result<SwarmDetail, ApiError> {
        let state = cx.state;
        reject_if_moving(&state)?;
        let mut agent = body.agent;
        check_agent(&agent)?;
        let catalog = harnesses_payload(&state, &HarnessQuery::default()).await;
        agent.model = agents::selected_model(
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
        Ok(build_swarm_detail(&state, &updated).await?)
    }
}

#[derive(Deserialize, JsonSchema)]
pub(super) struct SwarmQuestionPath {
    id: String,
    question_id: String,
}

#[derive(Serialize, JsonSchema)]
pub(super) struct AnsweredQuestion {
    question: StoredSwarmQuestion,
}

pub(super) struct AnswerSwarmQuestion;

impl command::Command for AnswerSwarmQuestion {
    const NAME: &'static str = "swarms.answerQuestion";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/swarms/{id}/questions/{question_id}/answer";
    type Path = SwarmQuestionPath;
    type Input = AnswerQuestionBody;
    type Output = AnsweredQuestion;
    type Error = ApiError;
    type Cx = super::command::Cx;

    async fn handle(
        cx: command::Cx,
        SwarmQuestionPath {
            id: swarm_id,
            question_id,
        }: SwarmQuestionPath,
        body: AnswerQuestionBody,
    ) -> Result<AnsweredQuestion, ApiError> {
        let state = cx.state;
        reject_if_moving(&state)?;
        let question = swarm::answer_question_as_operator(
            &state.chat,
            &state.swarm_coordinator,
            &swarm_id,
            &question_id,
            &body.answers,
            body.note.as_deref(),
        )
        .await
        .map_err(map_question_resolve_error)?;
        Ok(AnsweredQuestion { question })
    }
}

fn map_question_resolve_error(err: swarm::QuestionResolveError) -> ApiError {
    match err {
        swarm::QuestionResolveError::NotFound(msg) => ApiError(StatusCode::NOT_FOUND, msg),
        swarm::QuestionResolveError::AlreadyResolved(msg) => ApiError(StatusCode::CONFLICT, msg),
        swarm::QuestionResolveError::BadRequest(msg) => ApiError(StatusCode::BAD_REQUEST, msg),
        swarm::QuestionResolveError::Internal(err) => ApiError::from(err),
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct SwarmDetail {
    swarm: StoredSwarm,
    members: Vec<SwarmMemberRow>,
    posts: Vec<StoredSwarmPost>,
    questions: Vec<StoredSwarmQuestion>,
    spent_usd: Option<f64>,
    spend: SwarmSpendView,
    shown_runs: Vec<SwarmShownRun>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct SwarmMemberRow {
    #[serde(flatten)]
    member: StoredSwarmMember,
    busy: bool,
    spent_usd: f64,
    active_runs: usize,
    failing: Option<MemberFailing>,
    pending_agent: Option<StoredAgentSelection>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct MemberFailing {
    #[schemars(schema_with = "system::schema::nullable::<FailureCause>")]
    cause: Option<FailureCause>,
    #[schemars(schema_with = "system::schema::nullable::<i64>")]
    resets_at: Option<i64>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct SwarmSpendView {
    #[schemars(schema_with = "system::schema::nullable::<f64>")]
    agents_usd: Option<f64>,
    compute_usd: f64,
    agents_billed: bool,
    compute_billed: bool,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct SwarmShownRun {
    session_id: String,
    run: ApiRun,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    experiment_name: Option<String>,
    experiment_slug: String,
    run_no: i64,
    run_count: i64,
}

async fn build_swarm_detail(
    state: &AppState,
    swarm: &StoredSwarm,
) -> system::error::Result<SwarmDetail> {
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
            ::runs::spend::BILLED.contains(&kind.as_str())
        });
    let mut member_rows = Vec::with_capacity(members.len());
    for member in &members {
        let busy = state.chat.turns.is_busy(&member.session_id).await;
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
        let failing = swarm::member_failure(&store, member, now)?.map(|failure| MemberFailing {
            cause: failure.cause,
            resets_at: failure.resets_at,
        });
        let row = SwarmMemberRow {
            member: member.clone(),
            busy,
            spent_usd: listed_usd as f64 / 1e6,
            active_runs,
            failing,
            pending_agent: state.chat.queued_agent_switch(&member.session_id),
        };
        member_rows.push(row);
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
