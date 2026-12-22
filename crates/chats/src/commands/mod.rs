pub mod swarm;
pub mod tools;

use crate::db::ChatStore;
use std::collections::HashSet;
use std::sync::Arc;

use account::StoredAgentSelection;
use api::{
    bad_request, blocking_api, not_found, Admit, ApiError, Command, Host, Method, OkReply,
    StatusCode, OK,
};
use futures::future::BoxFuture;
use projects::routes::ProjectView;
use runs::run::ApiRun;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use store::{LocalProject, Store, StoredChatSession};
use system::error::{anyhow, Result};
use system::now_ms;

use crate::db::ChatsDb;
use crate::swarm::SwarmCoordinatorHandle;
use crate::{Chats, QueueMessageRequest};

pub use crate::db::UsageLimit;

impl Chats {
    pub fn agents_used() -> Result<Vec<(agents::Harness, Option<String>)>> {
        ChatsDb(&Store::open()?).chat_agents_used()
    }

    pub fn restore_project_move(
        store: &Store,
        session_id: &str,
        request: &store::ChatProjectMove,
    ) -> Result<()> {
        ChatsDb(store).set_chat_project_move(
            session_id,
            &request.name,
            &request.path,
            request.proposal.as_deref(),
            request.scratch,
        )?;
        Ok(())
    }

    pub fn messages(store: &Store, session_id: &str) -> Result<Vec<turns::db::StoredChatMessage>> {
        turns::Turns::messages(store, session_id)
    }

    pub fn usage_limits(store: &Store) -> Result<Vec<UsageLimit>> {
        ChatsDb(store).usage_limits()
    }

    pub fn clean_orphaned_attachments(
        store: &Store,
        leases: &system::lease::Leases,
    ) -> Result<bool> {
        ChatsDb(store).cleanup_orphaned_chat_attachments(leases)
    }

    pub fn clean_orphaned_native_sessions(
        store: &Store,
        leases: &system::lease::Leases,
    ) -> Result<bool> {
        ChatsDb(store).cleanup_orphaned_native_sessions(leases)
    }

    pub fn delete_project_rows(
        store: &Store,
        leases: &system::lease::Leases,
        project_id: &str,
        native_purge: Option<impl FnOnce() -> Result<()>>,
    ) -> Result<()> {
        ChatsDb(store).delete_local_project_with(leases, project_id, native_purge)
    }

    pub fn create_demo_snapshot(
        owners: store::Owners,
        store: &Store,
        project: &LocalProject,
        experiments: &[store::LocalExperiment],
        run: &compute::StoredRun,
        sessions: &[StoredChatSession],
        messages: &[turns::db::StoredChatMessage],
    ) -> Result<bool> {
        ChatsDb(store).create_demo_snapshot(owners, project, experiments, run, sessions, messages)
    }
}

pub struct Wiring {
    pub scratch: Arc<tokio::sync::Mutex<()>>,
    pub delete_unused_scratch: Box<dyn Fn(LocalProject) -> BoxFuture<'static, ()> + Send + Sync>,
    pub lit_sources: fn(Vec<String>) -> Result<Vec<String>>,
}

#[derive(Clone)]
pub struct Cx {
    pub(crate) chat: Arc<Chats>,
    pub(crate) swarm_coordinator: SwarmCoordinatorHandle,
    pub(crate) host: Arc<dyn Host>,
    pub(crate) catalog: Arc<agents::catalog::Catalog>,
    pub(crate) wiring: Arc<Wiring>,
    pub(crate) agent: Option<StoredChatSession>,
}

impl Cx {
    pub fn new(
        chat: Arc<Chats>,
        host: Arc<dyn Host>,
        catalog: Arc<agents::catalog::Catalog>,
        wiring: Arc<Wiring>,
        agent: Option<StoredChatSession>,
    ) -> Self {
        Self {
            swarm_coordinator: chat.swarm_coordinator.clone(),
            chat,
            host,
            catalog,
            wiring,
            agent,
        }
    }

    pub fn agent(&self) -> std::result::Result<&StoredChatSession, ApiError> {
        self.agent
            .as_ref()
            .ok_or_else(|| ApiError(StatusCode::UNAUTHORIZED, "unknown agent token".into()))
    }
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct SidebarTotals {
    pub active: i64,
    pub archived: i64,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct ChatProjectReq {
    name: String,
    path: String,
    project: Option<String>,
    scratch: Option<bool>,
    proposal: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum ChatProjectMove {
    Moved {
        project: Box<ProjectView>,
        pending: bool,
    },
    Pending {
        pending: bool,
    },
}

pub struct MoveChatToProject;

impl Command for MoveChatToProject {
    const NAME: &'static str = "chats.moveToProject";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/project";
    type Path = SessionPath;
    type Input = ChatProjectReq;
    type Output = ChatProjectMove;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        SessionPath { id }: SessionPath,
        req: ChatProjectReq,
    ) -> std::result::Result<ChatProjectMove, ApiError> {
        let state = cx;
        state.host.admit(Admit::DataDir)?;
        let moved = state
            .chat
            .move_to_new_project(
                &id,
                &req.name,
                &req.path,
                req.project.as_deref().zip(req.scratch),
                req.proposal.as_deref(),
            )
            .await
            .map_err(bad_request)?;
        Ok(match moved {
            Some(project) => ChatProjectMove::Moved {
                project: Box::new(ProjectView::of(project)),
                pending: false,
            },
            None => ChatProjectMove::Pending { pending: true },
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CancelChatProjectMoveQ {
    requested_at: Option<i64>,
}

pub struct CancelChatProjectMove;

impl Command for CancelChatProjectMove {
    const NAME: &'static str = "chats.cancelProjectMove";
    const METHOD: Option<Method> = Some(Method::DELETE);
    const PATH: &'static str = "/api/chat/sessions/{id}/project";
    type Path = SessionPath;
    type Input = CancelChatProjectMoveQ;
    type Output = OkReply;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        SessionPath { id }: SessionPath,
        q: CancelChatProjectMoveQ,
    ) -> std::result::Result<OkReply, ApiError> {
        let state = cx;
        if !state.chat.cancel_project_move(&id, q.requested_at).await? {
            return Err(bad_request(
                "No move is waiting for this chat; it may have started or been replaced.",
            ));
        }
        Ok(OK)
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeChanges {
    #[schemars(schema_with = "system::schema::always_true")]
    exists: bool,
    branch: Option<String>,
    baseline_branch: String,
    base_sha: String,
    files: Vec<projects::git::ChangedFile>,
    diff: projects::routes::DiffView,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum SessionWorktree {
    Found(Box<WorktreeChanges>),
    Missing {
        #[schemars(schema_with = "system::schema::always_false")]
        exists: bool,
    },
}

pub struct ChatWorktree;

impl Command for ChatWorktree {
    const NAME: &'static str = "chats.worktree";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/chat/sessions/{id}/worktree";
    type Path = SessionPath;
    type Input = ();
    type Output = SessionWorktree;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        SessionPath { id }: SessionPath,
        (): (),
    ) -> std::result::Result<SessionWorktree, ApiError> {
        let owners = cx.chat.owners;
        blocking_api(move || {
            let store = Store::open()?;
            let session = store
                .get_chat_session(&id)?
                .ok_or_else(|| not_found("chat session"))?;
            let project = runs::resolve::resolve_project(&store, &session.project_id)?;
            let checkout =
                projects::checkout(&store, owners, &project, Some(&id), projects::Create::No)?;
            if checkout.kind != projects::CheckoutKind::Worktree {
                return Ok(SessionWorktree::Missing { exists: false });
            }
            let root = projects::git::Repo::open(checkout.root);
            let branch = root.current_branch();
            let baseline = &project.baseline_branch;
            let base = root
                .merge_base(baseline, "HEAD")?
                .unwrap_or_else(|| "HEAD".to_string());
            let files = root.changed_files(&base)?;
            let payload = root.diff(projects::git::Diff::WorkingTree { base: Some(&base) })?;
            Ok(SessionWorktree::Found(Box::new(WorktreeChanges {
                exists: true,
                branch,
                baseline_branch: baseline.clone(),
                base_sha: base,
                files,
                diff: projects::routes::diff_view(payload),
            })))
        })
        .await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionsQuery {
    project_id: Option<String>,
    scope: Option<String>,
    archived: Option<bool>,
    before_updated_at: Option<i64>,
    before_id: Option<String>,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LastTurn {
    state: String,
    started_at: i64,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    error_kind: Option<String>,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    error: Option<String>,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SidebarSession {
    #[serde(flatten)]
    session: crate::ChatSessionView,
    #[schemars(schema_with = "system::schema::nullable::<crate::Background>")]
    background: Value,
    awaiting_input: bool,
    #[schemars(schema_with = "system::schema::nullable::<LastTurn>")]
    last_turn: Option<LastTurn>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<ApiRun>")]
    last_run: Option<ApiRun>,
}

pub fn sidebar_session_json(
    store: &Store,
    session: &StoredChatSession,
    busy: bool,
    background: Option<&Value>,
    catalog: &Value,
) -> Result<SidebarSession> {
    let mut view = crate::session_json_with(Some(store), session, busy);
    crate::project_model(&mut view, session, catalog);
    Ok(SidebarSession {
        session: view,
        background: background.cloned().unwrap_or(Value::Null),
        awaiting_input: ChatsDb(store).chat_session_awaiting_input(&session.id, busy)?,
        last_turn: turns::Turns::latest_turn(store, &session.id)?.map(|turn| LastTurn {
            state: turn.state,
            started_at: turn.created_at,
            error_kind: turn.error_kind,
            error: turn.error_message,
        }),
        last_run: None,
    })
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SidebarCard {
    pub session_id: String,
    pub session: Option<SidebarSession>,
    pub at_work: bool,
}

pub fn sidebar_cards(
    store: &Store,
    mut chats: HashSet<String>,
    busy: &[String],
    background: &std::collections::HashMap<String, Value>,
    catalog: &Value,
) -> Result<(Vec<SidebarCard>, SidebarTotals)> {
    let mut climbing: Vec<String> = chats.iter().cloned().collect();
    while let Some(id) = climbing.pop() {
        if let Some(parent) = store.delegation(&id)?.parent {
            if chats.insert(parent.clone()) {
                climbing.push(parent);
            }
        }
    }
    let totals = sidebar_totals(store)?;
    let live: Vec<&str> = busy
        .iter()
        .chain(background.keys())
        .map(String::as_str)
        .collect();
    let at_work: HashSet<String> = ChatsDb(store)
        .sidebar_chat_sessions_at_work(None, &live)?
        .into_iter()
        .map(|session| session.id)
        .collect();
    let cards = chats
        .into_iter()
        .map(|id| {
            let row = ChatsDb(store)
                .get_sidebar_chat_session(&id)?
                .map(|session| {
                    sidebar_session_json(
                        store,
                        &session,
                        busy.contains(&session.id),
                        background.get(&session.id),
                        catalog,
                    )
                })
                .transpose()?;
            Ok(SidebarCard {
                at_work: at_work.contains(&id),
                session_id: id,
                session: row,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok((cards, totals))
}

pub fn sidebar_totals(store: &Store) -> Result<SidebarTotals> {
    Ok(SidebarTotals {
        active: ChatsDb(store).count_sidebar_chat_sessions(Some(false))?,
        archived: ChatsDb(store).count_sidebar_chat_sessions(Some(true))?,
    })
}

pub struct ChatActiveRuns;

impl Command for ChatActiveRuns {
    const NAME: &'static str = "chats.activeRuns";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/chat/active-runs";
    type Path = ();
    type Input = ();
    type Output = Vec<runs::ChatActiveRun>;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        (): (),
        (): (),
    ) -> std::result::Result<Vec<runs::ChatActiveRun>, ApiError> {
        Ok(cx.chat.runs.chat_active_runs(&Store::open()?)?)
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum ShownRuns {
    Runs(Vec<runs::ChatShownRun>),
    WithFailures(runs::ChatShownRunList),
}

#[derive(Default, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChatShownRunsQuery {
    #[serde(default)]
    include_failures: bool,
}

pub struct ChatShownRuns;

impl Command for ChatShownRuns {
    const NAME: &'static str = "chats.shownRuns";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/chat/shown-runs";
    type Path = ();
    type Input = ChatShownRunsQuery;
    type Output = ShownRuns;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        (): (),
        query: ChatShownRunsQuery,
    ) -> std::result::Result<ShownRuns, ApiError> {
        let api = cx.chat.runs.clone();
        blocking_api(move || {
            let projection = api.shown_runs(&Store::open()?)?;
            Ok(if query.include_failures {
                ShownRuns::WithFailures(projection)
            } else {
                ShownRuns::Runs(projection.runs)
            })
        })
        .await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct ShownRunPath {
    id: String,
    run_id: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Dismissed {
    dismissed: bool,
}

pub struct DismissShownRun;

impl Command for DismissShownRun {
    const NAME: &'static str = "chats.dismissShownRun";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/shown-runs/{run_id}/dismiss";
    type Path = ShownRunPath;
    type Input = ();
    type Output = Dismissed;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        ShownRunPath {
            id: session_id,
            run_id,
        }: ShownRunPath,
        (): (),
    ) -> std::result::Result<Dismissed, ApiError> {
        let owners = cx.chat.owners;
        blocking_api(move || {
            runs::Runs::dismiss_shown(owners, &Store::open()?, &session_id, &run_id)?;
            Ok(Dismissed { dismissed: true })
        })
        .await
    }
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
pub struct SessionPath {
    pub id: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct SessionReply {
    session: crate::ChatSessionView,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SidebarCursor {
    updated_at: i64,
    id: String,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum ChatSessionList {
    Sidebar {
        sessions: Vec<SidebarSession>,
        #[schemars(schema_with = "system::schema::nullable::<SidebarCursor>")]
        next: Option<SidebarCursor>,
        total: i64,
        totals: SidebarTotals,
    },
    Sessions {
        sessions: Vec<SidebarSession>,
    },
}

pub struct ListChatSessions;

impl Command for ListChatSessions {
    const NAME: &'static str = "chats.list";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/chat/sessions";
    type Path = ();
    type Input = SessionsQuery;
    type Output = ChatSessionList;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        (): (),
        q: SessionsQuery,
    ) -> std::result::Result<ChatSessionList, ApiError> {
        let state = cx;
        let catalog = state
            .chat
            .harnesses
            .lock()
            .unwrap()
            .clone()
            .unwrap_or(Value::Null);
        let store = Store::open()?;
        if q.scope.as_deref() == Some("sidebar") {
            let before = match (q.before_updated_at, q.before_id.as_deref()) {
                (Some(at), Some(id)) => Some((at, id)),
                (None, None) => None,
                _ => return Err(bad_request("both cursor fields are required")),
            };
            let mut sessions = ChatsDb(&store).list_sidebar_chat_sessions(q.archived, before)?;
            let has_more = sessions.len() > 50;
            sessions.truncate(50);
            let next = sessions
                .last()
                .filter(|_| has_more)
                .map(|session| SidebarCursor {
                    updated_at: session.updated_at,
                    id: session.id.clone(),
                });
            let busy = state.chat.turns.busy().await;
            let background = state.chat.waiting_on().await?;
            if before.is_none() {
                let live: Vec<&str> = busy
                    .iter()
                    .chain(background.keys())
                    .map(String::as_str)
                    .collect();
                for session in ChatsDb(&store).sidebar_chat_sessions_at_work(q.archived, &live)? {
                    if !sessions.iter().any(|listed| listed.id == session.id) {
                        sessions.push(session);
                    }
                }
            }
            let sessions: Vec<SidebarSession> = sessions
                .iter()
                .map(|session| {
                    sidebar_session_json(
                        &store,
                        session,
                        busy.contains(&session.id),
                        background.get(&session.id),
                        &catalog,
                    )
                })
                .collect::<Result<_>>()?;
            return Ok(ChatSessionList::Sidebar {
                sessions,
                next,
                total: ChatsDb(&store).count_sidebar_chat_sessions(q.archived)?,
                totals: sidebar_totals(&store)?,
            });
        }
        let sessions = match (q.project_id.as_deref(), q.scope.as_deref()) {
            (Some(project_id), _) => store.list_chat_sessions_by_project(project_id)?,
            (None, Some("all")) => ChatsDb(&store).list_all_chat_sessions()?,
            (None, _) => return Err(bad_request("projectId or scope=all is required")),
        };
        let busy = state.chat.turns.busy().await;
        let background = state.chat.waiting_on().await?;
        let sessions: Vec<SidebarSession> = sessions
            .iter()
            .map(|s| {
                sidebar_session_json(
                    &store,
                    s,
                    busy.contains(&s.id),
                    background.get(&s.id),
                    &catalog,
                )
            })
            .collect::<Result<_>>()?;
        Ok(ChatSessionList::Sessions { sessions })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateChatSessionReq {
    profile: Option<String>,
    project_id: String,
    #[schemars(with = "Option<String>")]
    harness: Option<agents::Harness>,
    model: Option<String>,
    service_tier: Option<String>,
    permission_mode: Option<String>,
    #[serde(default)]
    plan_mode: bool,
    reasoning_level: Option<String>,
    #[serde(default)]
    disabled_lit_sources: Option<Vec<String>>,
}

pub fn new_chat_settings(
    project_id: String,
    preferences: account::StoredUiState,
    catalog: &Value,
) -> Result<CreateChatSessionReq> {
    let harnesses = catalog
        .get("harnesses")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("OpenResearch could not load New Chat settings."))?;
    let saved = preferences.preferred_agent;
    let selected = match saved.as_ref() {
        Some(saved) => harnesses.iter().find(|h| {
            h.get("id")
                .and_then(Value::as_str)
                .map(str::parse)
                .and_then(Result::ok)
                .as_ref()
                == Some(&saved.harness)
                && h.get("profile")
                    .and_then(|p| p.get("id"))
                    .and_then(Value::as_str)
                    == saved.profile.as_deref()
        }),
        None => harnesses.iter().find(|h| {
            h.get("agentReady").and_then(Value::as_bool) == Some(true)
                && h["defaultModel"].is_string()
        }),
    }
    .ok_or_else(|| {
        anyhow!("Your New Chat agent is unavailable. Select an available agent in New Chat.")
    })?;
    if selected.get("agentReady").and_then(Value::as_bool) != Some(true) {
        return Err(anyhow!("Your New Chat agent is unavailable. Check its installation and sign-in in OpenResearch."));
    }
    let string = |value: Option<&Value>| value.and_then(Value::as_str).map(str::to_string);
    let harness: Option<agents::Harness> = selected
        .get("id")
        .and_then(Value::as_str)
        .map(str::parse)
        .transpose()?;
    let models = selected.get("models").and_then(Value::as_array);
    let model = saved
        .as_ref()
        .and_then(|s| s.model.clone())
        .filter(|model| agents::concrete_model(model))
        .or_else(|| string(selected.get("defaultModel")));
    let metadata = models.and_then(|models| {
        models
            .iter()
            .find(|m| m.get("id").and_then(Value::as_str) == model.as_deref())
    });
    let options = selected.get("options");
    let choices = metadata
        .and_then(|m| m.get("reasoningLevels"))
        .or_else(|| options.and_then(|o| o.get("reasoningLevels")))
        .and_then(Value::as_array);
    let has = |choices: Option<&Vec<Value>>, id: &str| {
        choices.is_some_and(|choices| {
            choices
                .iter()
                .any(|c| c.get("id").and_then(Value::as_str) == Some(id))
        })
    };
    let model_default = string(metadata.and_then(|m| m.get("defaultReasoningLevel")));
    let default_reasoning = model_default
        .filter(|id| has(choices, id))
        .or_else(|| has(choices, "default").then(|| "default".to_string()))
        .or_else(|| string(options.and_then(|o| o.get("defaultReasoningLevel"))))
        .or_else(|| string(choices.and_then(|c| c.first()).and_then(|c| c.get("id"))));
    let reasoning_level = if choices.is_none_or(Vec::is_empty) {
        (!harness.as_ref().is_some_and(agents::Harness::is_acp)).then(|| "default".to_string())
    } else {
        saved
            .as_ref()
            .and_then(|s| s.reasoning_level.clone())
            .filter(|id| has(choices, id))
            .or(default_reasoning)
    };
    let tiers = metadata
        .and_then(|m| m.get("serviceTiers"))
        .and_then(Value::as_array);
    let service_tier = if harness
        .as_ref()
        .and_then(agents::agent)
        .is_some_and(|agent| agent.spec().caps.service_tiers)
        && tiers.is_some()
    {
        Some(
            saved
                .as_ref()
                .and_then(|s| s.service_tier.clone())
                .filter(|id| id == "default" || has(tiers, id))
                .unwrap_or_else(|| "default".to_string()),
        )
    } else {
        None
    };
    let permission_mode = match saved.as_ref() {
        Some(saved) => saved.permission_mode.clone(),
        None => string(options.and_then(|o| o.get("defaultPermissionMode"))),
    };
    Ok(CreateChatSessionReq {
        profile: string(selected.get("profile").and_then(|p| p.get("id"))),
        project_id,
        harness,
        model,
        service_tier,
        permission_mode,
        plan_mode: false,
        reasoning_level,
        disabled_lit_sources: None,
    })
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChatSessionDetail {
    session: crate::ChatSessionView,
    pub reported_model: Option<String>,
}

pub struct GetChatSession;

impl Command for GetChatSession {
    const NAME: &'static str = "chats.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/chat/sessions/{id}";
    const AGENT: api::Agent = api::Agent::CLI;
    type Path = SessionPath;
    type Input = ();
    type Output = ChatSessionDetail;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        SessionPath { id }: SessionPath,
        (): (),
    ) -> std::result::Result<ChatSessionDetail, ApiError> {
        let (session, reported_model) = {
            let store = Store::open()?;
            let session = store
                .get_chat_session(&id)?
                .ok_or_else(|| not_found("chat session"))?;
            let reported_model = turns::Turns::last_reported_model(&store, &id)?;
            (
                session,
                reported_model.map(|model| agents::models::routes::canonical(&model)),
            )
        };
        let busy = cx.chat.turns.state().occupied(&id).await.is_some();
        Ok(ChatSessionDetail {
            session: cx.chat.session_json(&session, busy).await,
            reported_model,
        })
    }
}

pub struct ChatReport;

impl Command for ChatReport {
    const NAME: &'static str = "chats.report";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/chat/sessions/{id}/report";
    type Path = SessionPath;
    type Input = ();
    type Output = Option<crate::report::ReportView>;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        SessionPath { id }: SessionPath,
        (): (),
    ) -> std::result::Result<Option<crate::report::ReportView>, ApiError> {
        let owners = cx.chat.owners;
        blocking_api(move || {
            let store = Store::open()?;
            store
                .get_chat_session(&id)?
                .ok_or_else(|| not_found("chat session"))?;
            Ok(crate::report::report_json(owners, &store, &id)?)
        })
        .await
    }
}

pub struct RefreshChatReport;

impl Command for RefreshChatReport {
    const NAME: &'static str = "chats.report.refresh";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/report/refresh";
    type Path = SessionPath;
    type Input = ();
    type Output = Option<crate::report::ReportView>;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        SessionPath { id }: SessionPath,
        (): (),
    ) -> std::result::Result<Option<crate::report::ReportView>, ApiError> {
        let state = cx;
        blocking_api(move || {
            let store = Store::open()?;
            let chat = store
                .get_chat_session(&id)?
                .ok_or_else(|| not_found("chat session"))?;
            crate::report::retry(&state.chat, &store, &chat)?
                .map_err(|why| ApiError(StatusCode::CONFLICT, why))
        })
        .await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct ReportReadReq {
    version: i64,
}

pub struct MarkChatReportRead;

impl Command for MarkChatReportRead {
    const NAME: &'static str = "chats.report.markRead";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/report/read";
    type Path = SessionPath;
    type Input = ReportReadReq;
    type Output = Option<crate::report::ReportView>;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        SessionPath { id }: SessionPath,
        req: ReportReadReq,
    ) -> std::result::Result<Option<crate::report::ReportView>, ApiError> {
        let state = cx;
        blocking_api(move || {
            let store = Store::open()?;
            store
                .get_chat_session(&id)?
                .ok_or_else(|| not_found("chat session"))?;
            crate::report::mark_read(&state.chat, &store, &id, req.version)?
                .map_err(|why| ApiError(StatusCode::CONFLICT, why))
        })
        .await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct ReportEnabledReq {
    enabled: bool,
}

pub struct SetChatReportEnabled;

impl Command for SetChatReportEnabled {
    const NAME: &'static str = "chats.report.setEnabled";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/report/enabled";
    type Path = SessionPath;
    type Input = ReportEnabledReq;
    type Output = Option<crate::report::ReportView>;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        SessionPath { id }: SessionPath,
        req: ReportEnabledReq,
    ) -> std::result::Result<Option<crate::report::ReportView>, ApiError> {
        let state = cx;
        blocking_api(move || {
            let store = Store::open()?;
            let chat = store
                .get_chat_session(&id)?
                .ok_or_else(|| not_found("chat session"))?;
            crate::report::set_enabled(&state.chat, &store, &chat, req.enabled)?
                .map_err(|why| ApiError(StatusCode::CONFLICT, why))
        })
        .await
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct ReportRoute {
    harness: agents::Harness,
    profile: Option<String>,
    model: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct ReportRoutes {
    models: Vec<ReportRoute>,
}

pub struct ChatReportModels;

impl Command for ChatReportModels {
    const NAME: &'static str = "chats.report.models";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/chat/sessions/{id}/report/models";
    type Path = SessionPath;
    type Input = ();
    type Output = ReportRoutes;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        SessionPath { id }: SessionPath,
        (): (),
    ) -> std::result::Result<ReportRoutes, ApiError> {
        let catalog = cx.catalog.payload(&Default::default()).await;
        blocking_api(move || {
            let store = Store::open()?;
            store
                .get_chat_session(&id)?
                .ok_or_else(|| not_found("chat session"))?;
            let models = report_routes(&store, &catalog)?
                .into_iter()
                .map(|route| ReportRoute {
                    harness: route.harness,
                    profile: route.profile,
                    model: route.model,
                })
                .collect();
            Ok(ReportRoutes { models })
        })
        .await
    }
}

pub fn report_routes(
    store: &Store,
    catalog: &Value,
) -> std::result::Result<Vec<runs::watch::WatchRoute>, ApiError> {
    runs::watch::watch_routes(catalog, &account::ui_state(store)?)?.ok_or_else(|| {
        ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "orx is still reading which models your agents offer. Try again in a moment.".into(),
        )
    })
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct ReportModelReq {
    #[serde(default)]
    same: bool,
    #[schemars(with = "Option<String>")]
    harness: Option<agents::Harness>,
    profile: Option<String>,
    model: Option<String>,
}

pub struct SetChatReportModel;

impl Command for SetChatReportModel {
    const NAME: &'static str = "chats.report.setModel";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/report/model";
    type Path = SessionPath;
    type Input = ReportModelReq;
    type Output = Option<crate::report::ReportView>;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        SessionPath { id }: SessionPath,
        req: ReportModelReq,
    ) -> std::result::Result<Option<crate::report::ReportView>, ApiError> {
        let state = cx;
        let pick = match (req.same, req.harness, req.model) {
            (true, None, None) => None,
            (false, Some(harness), Some(model)) => Some(runs::watch::route_id(
                &harness,
                req.profile.as_deref(),
                &model,
            )),
            _ => {
                return Err(bad_request(
                    "Send either `same: true` or a `harness` and `model`.",
                ))
            }
        };
        let catalog = state.catalog.payload(&Default::default()).await;
        blocking_api(move || {
            let store = Store::open()?;
            let chat = store
                .get_chat_session(&id)?
                .ok_or_else(|| not_found("chat session"))?;
            let routes = report_routes(&store, &catalog)?;
            runs::watch::check_pick(&chat, pick.as_deref(), &routes).map_err(bad_request)?;
            ChatsDb(&store).set_chat_watch_route(&chat.id, pick.as_deref())?;
            runs::watch::remember_routes(&catalog);
            Ok(crate::report::picked_model(&state.chat, &store, &chat.id)?)
        })
        .await
    }
}

pub struct ChatSessionExperiments;

impl Command for ChatSessionExperiments {
    const NAME: &'static str = "chats.experiments";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/chat/sessions/{id}/experiments";
    type Path = SessionPath;
    type Input = ();
    type Output = runs::SessionExperiments;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        SessionPath { id }: SessionPath,
        (): (),
    ) -> std::result::Result<runs::SessionExperiments, ApiError> {
        cx.chat.runs.session_experiments(&Store::open()?, &id)
    }
}

pub struct CreateChatSession;

impl Command for CreateChatSession {
    const NAME: &'static str = "chats.create";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions";
    type Path = ();
    type Input = CreateChatSessionReq;
    type Output = SessionReply;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        (): (),
        mut req: CreateChatSessionReq,
    ) -> std::result::Result<SessionReply, ApiError> {
        let owners = cx.chat.owners;
        let state = cx;
        let _admission = state.host.admit(Admit::Project(&req.project_id))?;
        let store = Store::open()?;
        let project = runs::resolve::resolve_project(&store, &req.project_id)?;
        let _scratch_guard = if project.is_unnamed_scratch() {
            let guard = state.wiring.scratch.clone().lock_owned().await;
            if !store.list_chat_sessions_by_project(&project.id)?.is_empty() {
                req.project_id = projects::scratch(&store, owners)?.id;
            }
            Some(guard)
        } else {
            None
        };
        let catalog = state.catalog.payload(&Default::default()).await;
        if req.harness.is_none() {
            if let Some(profile) = req.profile.as_deref() {
                req.harness = Some(
                    agents::profiles::harness_of(profile)
                        .ok_or_else(|| bad_request("Choose an existing agent account"))?,
                );
            }
        }
        if req.harness.is_none() {
            let mut preferences = account::ui_state(&store)?;
            let project = projects::settings(&store, &req.project_id)?;
            let pinned = project.agent;
            let from_project = pinned.is_some();
            if pinned.is_some() {
                preferences.preferred_agent = pinned;
            }
            let disabled_lit_sources = req.disabled_lit_sources.take();
            req = new_chat_settings(req.project_id, preferences, &catalog).map_err(|error| {
                if from_project {
                    bad_request("This project's agent for new chats is unavailable. Check its installation and sign-in, or choose another agent in Project settings.")
                } else {
                    bad_request(error)
                }
            })?;
            req.disabled_lit_sources = disabled_lit_sources;
        }
        let harness = req
            .harness
            .ok_or_else(|| bad_request("no agent selected"))?;
        agents::require_requested(&harness).map_err(|error| bad_request(error.to_string()))?;
        let nonempty = |s: Option<String>| s.filter(|v| !v.trim().is_empty());
        let permission_mode = nonempty(req.permission_mode);
        let service_tier = nonempty(req.service_tier);
        if permission_mode.as_deref().is_some_and(|mode| {
            agents::harness_options(&harness)
                .and_then(|options| options.permission_mode(mode))
                .is_none()
        }) {
            return Err(bad_request(
                "invalid permission mode for the selected agent",
            ));
        }
        if service_tier.as_deref().is_some_and(|tier| {
            agents::agent(&harness)
                .and_then(|agent| agent.spec().caps.service_tier(tier))
                .is_none()
        }) {
            return Err(bad_request("invalid speed for the selected agent"));
        }
        if req.plan_mode
            && !agents::agent(&harness).is_some_and(|agent| {
                (agent.spec().options)().plan_activation == Some(agents::PlanActivation::Command)
            })
        {
            return Err(bad_request("this agent activates Plan through permissions"));
        }
        if let Some(id) = &req.profile {
            agents::profiles::home(id, &harness).map_err(bad_request)?;
        }
        let model = agents::selected_model(
            &catalog,
            &harness,
            req.profile.as_deref(),
            req.model.as_deref(),
        )
        .map_err(bad_request)?;
        let disabled_lit_sources = req
            .disabled_lit_sources
            .map(state.wiring.lit_sources)
            .transpose()
            .map_err(bad_request)?;
        let session = StoredChatSession {
            profile_id: req.profile,
            id: format!("chat_{}", uuid::Uuid::new_v4()),
            project_id: req.project_id,
            harness,
            native_session_id: None,
            native_fork_at: None,
            title: None,
            title_source: None,
            model,
            service_tier,
            permission_mode,
            plan_mode: req.plan_mode,
            plan_reset_pending: false,
            reasoning_level: nonempty(req.reasoning_level),
            archived: false,
            context_usage_json: None,
            bootstrap_context: None,
            goal: None,
            active_leaf_id: None,
            side_parent_session_id: None,
            side_parent_leaf_id: None,
            created_at: now_ms(),
            updated_at: now_ms(),
        };
        ChatsDb(&store).create_chat_session(&session)?;
        if let Some(disabled) = &disabled_lit_sources {
            ChatsDb(&store).set_chat_lit_sources(&session.id, Some(disabled))?;
        }
        state.chat.emit_session(Some(session.clone())).await;
        Ok(SessionReply {
            session: state.chat.session_json(&session, false).await,
        })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeChatView {
    harness: agents::Harness,
    native_id: String,
    title: Option<String>,
    cwd: Option<String>,
    updated_at: i64,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct NativeChats {
    chats: Vec<NativeChatView>,
}

pub struct ListNativeChats;

impl Command for ListNativeChats {
    const NAME: &'static str = "chats.native.list";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/chat/native-sessions";
    type Path = ();
    type Input = ();
    type Output = NativeChats;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(_: Cx, (): (), (): ()) -> std::result::Result<NativeChats, ApiError> {
        let chats = tokio::task::spawn_blocking(|| {
            let owned = ChatsDb(&Store::open()?).native_ids_outside(&[])?;
            Ok::<_, system::error::Error>(agents::native_chats::list(
                &owned,
                agents::native_chats::LISTING_LIMIT,
            ))
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("native chat scan failed: {e}")))??;
        let chats = chats
            .into_iter()
            .map(|chat| NativeChatView {
                harness: chat.harness,
                native_id: chat.native_id,
                title: chat.title,
                cwd: chat.cwd,
                updated_at: chat.updated_at,
            })
            .collect();
        Ok(NativeChats { chats })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ImportNativeChatReq {
    project_id: String,
    #[schemars(with = "String")]
    harness: agents::Harness,
    native_id: String,
    title: Option<String>,
}

pub struct ImportNativeChat;

impl Command for ImportNativeChat {
    const NAME: &'static str = "chats.native.import";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/native-sessions/import";
    type Path = ();
    type Input = ImportNativeChatReq;
    type Output = SessionReply;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        (): (),
        req: ImportNativeChatReq,
    ) -> std::result::Result<SessionReply, ApiError> {
        let owners = cx.chat.owners;
        let state = cx;
        state.host.admit(Admit::DataDir)?;
        if !agents::native_chats::is_importable(&req.harness) {
            return Err(bad_request("that agent's chats cannot be adopted"));
        }
        let catalog = state.catalog.payload(&Default::default()).await;
        let native_model =
            agents::native_chats::selection_model(&catalog, &req.harness, None, &req.native_id)?;
        let model = agents::selected_model(&catalog, &req.harness, None, native_model.as_deref())
            .map_err(bad_request)?;
        let _admission = state.host.admit(Admit::Project(&req.project_id))?;
        let session = tokio::task::spawn_blocking(move || {
            crate::import_native_chat(
                owners,
                &Store::open()?,
                &req.project_id,
                &req.harness,
                &req.native_id,
                req.title,
                model,
            )
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("import failed: {e}")))??;
        let session = state
            .chat
            .emit_session(Some(session))
            .await
            .ok_or_else(|| not_found("chat session"))?;
        Ok(SessionReply {
            session: state.chat.session_json(&session, false).await,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct OpenSideChatReq {
    agent: Option<account::StoredAgentSelection>,
}

pub struct OpenSideChat;

impl Command for OpenSideChat {
    const NAME: &'static str = "chats.openSide";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/side";
    type Path = SessionPath;
    type Input = OpenSideChatReq;
    type Output = SessionReply;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        SessionPath { id }: SessionPath,
        req: OpenSideChatReq,
    ) -> std::result::Result<SessionReply, ApiError> {
        let state = cx;
        state.host.admit(Admit::DataDir)?;
        if let Some(agent) = &req.agent {
            check_agent(agent)?;
        }
        let parent = Store::open()?
            .get_chat_session(&id)?
            .ok_or_else(|| not_found("chat session"))?;
        if parent.side_parent_session_id.is_some() {
            return Err(bad_request("a side chat cannot open its own side chat"));
        }
        let _admission = state.host.admit(Admit::Project(&parent.project_id))?;
        state.catalog.payload(&Default::default()).await;
        let session = state
            .chat
            .open_side_chat(&parent, req.agent)
            .await
            .map_err(|error| {
                if error.is::<agents::ModelSelectionError>() {
                    bad_request(error)
                } else {
                    ApiError::from(error)
                }
            })?;
        Ok(SessionReply {
            session: state.chat.session_json(&session, false).await,
        })
    }
}

pub struct DeleteChatSession;

impl Command for DeleteChatSession {
    const NAME: &'static str = "chats.delete";
    const METHOD: Option<Method> = Some(Method::DELETE);
    const PATH: &'static str = "/api/chat/sessions/{id}";
    type Path = SessionPath;
    type Input = ();
    type Output = OkReply;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        SessionPath { id }: SessionPath,
        (): (),
    ) -> std::result::Result<OkReply, ApiError> {
        let state = cx;
        state.host.admit(Admit::DataDir)?;
        let chat = state.chat.clone();
        let store = Store::open()?;
        let scratch = store
            .get_chat_session(&id)?
            .map(|session| ::projects::get_local_project(&store, &session.project_id))
            .transpose()?
            .flatten()
            .filter(store::LocalProject::is_unnamed_scratch);
        drop(store);
        tokio::spawn(async move {
            chat.delete_session(&id).await?;
            let Some(project) = scratch else {
                return Ok(());
            };
            (state.wiring.delete_unused_scratch)(project).await;
            Ok::<_, system::error::Error>(())
        })
        .await
        .map_err(|error| anyhow!("chat deletion task failed: {error}"))??;
        Ok(OK)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateChatSessionReq {
    agent: Option<account::StoredAgentSelection>,
    #[schemars(with = "Option<String>")]
    harness: Option<agents::Harness>,
    #[serde(default, deserialize_with = "present_nullable_string")]
    #[schemars(with = "Option<String>")]
    profile: Option<Option<String>>,
    #[serde(default, deserialize_with = "present_nullable_string")]
    #[schemars(with = "Option<String>")]
    model: Option<Option<String>>,
    service_tier: Option<String>,
    reasoning_level: Option<String>,
    archived: Option<bool>,
    title: Option<String>,
    plan_mode: Option<bool>,
    permission_mode: Option<String>,
    #[serde(default, deserialize_with = "present_nullable_string")]
    #[schemars(with = "Option<String>")]
    goal: Option<Option<String>>,
    #[schemars(with = "Option<Value>")]
    autonomy: Option<serde::de::IgnoredAny>,
    notify_parent: Option<bool>,
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeConfigurationInput {
    option_id: String,
    value: String,
}

pub struct SetChatConfiguration;

impl Command for SetChatConfiguration {
    const NAME: &'static str = "chats.configure";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/configuration";
    type Path = SessionPath;
    type Input = NativeConfigurationInput;
    type Output = crate::ChatSessionView;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        SessionPath { id }: SessionPath,
        input: NativeConfigurationInput,
    ) -> std::result::Result<crate::ChatSessionView, ApiError> {
        let state = cx;
        state.host.admit(Admit::DataDir)?;
        let store = Store::open()?;
        let session = store
            .get_chat_session(&id)?
            .ok_or_else(|| not_found("chat session"))?;
        state
            .chat
            .turns
            .steering()
            .configure(&session, &input.option_id, &input.value)
            .await
            .map_err(bad_request)?;
        let session = Store::open()?.get_chat_session(&id)?;
        let session = state
            .chat
            .emit_session(session)
            .await
            .ok_or_else(|| bad_request("Chat session no longer exists"))?;
        Ok(state
            .chat
            .session_json(
                &session,
                state.chat.turns.state().occupied(&id).await.is_some(),
            )
            .await)
    }
}

pub fn check_agent(agent: &account::StoredAgentSelection) -> Result<(), ApiError> {
    if agents::agent(&agent.harness).is_none() {
        return Err(bad_request("Choose an available agent"));
    }
    if let Some(profile) = &agent.profile {
        agents::profiles::home(profile, &agent.harness).map_err(bad_request)?;
    }
    if agent.permission_mode.as_deref().is_some_and(|mode| {
        agents::harness_options(&agent.harness)
            .and_then(|options| options.permission_mode(mode))
            .is_none()
    }) {
        return Err(bad_request(
            "invalid permission mode for the selected agent",
        ));
    }
    if agent.service_tier.as_deref().is_some_and(|tier| {
        agents::agent(&agent.harness)
            .and_then(|agent| agent.spec().caps.service_tier(tier))
            .is_none()
    }) {
        return Err(bad_request("invalid speed for the selected agent"));
    }
    Ok(())
}

pub struct UpdateChatSession;

impl Command for UpdateChatSession {
    const NAME: &'static str = "chats.update";
    const METHOD: Option<Method> = Some(Method::PATCH);
    const PATH: &'static str = "/api/chat/sessions/{id}";
    type Path = SessionPath;
    type Input = UpdateChatSessionReq;
    type Output = SessionReply;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        SessionPath { id }: SessionPath,
        req: UpdateChatSessionReq,
    ) -> std::result::Result<SessionReply, ApiError> {
        let state = cx;
        state.host.admit(Admit::DataDir)?;
        let session = if req.agent.is_some() || req.harness.is_some() || req.profile.is_some() {
            let current = Store::open()?
                .get_chat_session(&id)?
                .ok_or_else(|| not_found("chat session"))?;
            let mut selection = if let Some(agent) = req.agent {
                agent
            } else {
                let harness = req.harness.unwrap_or_else(|| current.harness.clone());
                let same_harness = harness == current.harness;
                let profile = req.profile.unwrap_or_else(|| {
                    if same_harness {
                        current.profile_id.clone()
                    } else {
                        None
                    }
                });
                let same_agent = same_harness && profile == current.profile_id;
                StoredAgentSelection {
                    profile,
                    harness,
                    model: req.model.unwrap_or_else(|| {
                        if same_agent {
                            current.model.clone()
                        } else {
                            None
                        }
                    }),
                    service_tier: req.service_tier.or_else(|| {
                        if same_harness {
                            current.service_tier.clone()
                        } else {
                            None
                        }
                    }),
                    permission_mode: req.permission_mode.or_else(|| {
                        if same_harness {
                            current.permission_mode.clone()
                        } else {
                            None
                        }
                    }),
                    reasoning_level: req.reasoning_level.or_else(|| {
                        if same_harness {
                            current.reasoning_level.clone()
                        } else {
                            None
                        }
                    }),
                }
            };
            check_agent(&selection)?;
            let catalog = state.catalog.payload(&Default::default()).await;
            selection.model = agents::selected_model(
                &catalog,
                &selection.harness,
                selection.profile.as_deref(),
                selection.model.as_deref(),
            )
            .map_err(bad_request)?;
            state
                .chat
                .set_agent(&id, selection)
                .await
                .map_err(bad_request)?
        } else if let Some(title) = req.title {
            let title = title.trim();
            if title.is_empty() {
                return Err(bad_request("title cannot be empty"));
            }
            state
                .chat
                .set_title(&id, title)
                .await?
                .ok_or_else(|| not_found("chat session"))?
        } else if let Some(archived) = req.archived {
            if archived {
                if let Some(swarm) = ChatsDb(&Store::open()?).get_swarm_by_session(&id)? {
                    if matches!(swarm.status.as_str(), "running" | "paused") {
                        let _ = crate::swarm::control_swarm(
                            &state.chat,
                            &state.swarm_coordinator,
                            &swarm.id,
                            "stop",
                            Some(crate::swarm::ARCHIVED_REASON),
                            &crate::swarm::SwarmLimitChange::default(),
                        )
                        .await;
                    }
                }
            }
            let store = Store::open()?;
            ChatsDb(&store).set_chat_session_archived(&id, archived)?;
            state
                .chat
                .emit_session(store.get_chat_session(&id)?)
                .await
                .ok_or_else(|| not_found("chat session"))?
        } else if let Some(plan_mode) = req.plan_mode {
            state
                .chat
                .set_plan_mode(&id, plan_mode)
                .await?
                .ok_or_else(|| not_found("chat session"))?
        } else if let Some(goal) = req.goal {
            let goal = goal
                .map(|goal| goal.trim().to_string())
                .filter(|goal| !goal.is_empty());
            state
                .chat
                .set_goal(&id, goal.as_deref())
                .await?
                .ok_or_else(|| not_found("chat session"))?
        } else if let Some(permission_mode) = req.permission_mode {
            let harness = Store::open()?
                .get_chat_session(&id)?
                .ok_or_else(|| not_found("chat session"))?
                .harness;
            if let (Some(agent), Some(mode)) = (
                agents::agent(&harness),
                agents::harness_options(&harness)
                    .and_then(|options| options.permission_mode(&permission_mode)),
            ) {
                agent.check_mode(mode).map_err(bad_request)?;
            }
            state
                .chat
                .set_permission_mode(&id, &permission_mode)
                .await?
                .ok_or_else(|| not_found("chat session"))?
        } else if req.autonomy.is_some() {
            Store::open()?
                .get_chat_session(&id)?
                .ok_or_else(|| not_found("chat session"))?
        } else if req.notify_parent == Some(false) {
            let store = Store::open()?;
            let parent = store.delegation(&id)?.parent;
            let session = crate::delegation::release_delegate(&store, &id)?
                .ok_or_else(|| not_found("chat session"))?;
            state.chat.emit_session(Some(session.clone())).await;
            if let Some(parent) = parent {
                state
                    .chat
                    .emit(turns::TurnEvent::ChatBackground { session_id: parent });
            }
            session
        } else {
            return Err(bad_request("nothing to update"));
        };
        let busy = state.chat.turns.state().occupied(&id).await.is_some();
        Ok(SessionReply {
            session: state.chat.session_json(&session, busy).await,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SubagentQuery {
    part_id: String,
}

pub struct ChatSubagent;

impl Command for ChatSubagent {
    const NAME: &'static str = "chats.subagent";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/chat/sessions/{id}/subagent";
    type Path = SessionPath;
    type Input = SubagentQuery;
    type Output = Option<agents::transcript::WirePart>;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        _: Cx,
        SessionPath { id }: SessionPath,
        query: SubagentQuery,
    ) -> std::result::Result<Option<agents::transcript::WirePart>, ApiError> {
        let session = Store::open()?
            .get_chat_session(&id)?
            .ok_or_else(|| not_found("chat session"))?;
        let mut messages = crate::list_messages(&id)?;
        let spawn = messages
            .iter_mut()
            .find_map(|message| {
                agents::transcript::find_part_mut(&mut message.parts, &query.part_id)
            })
            .ok_or_else(|| not_found("subagent"))?;
        Ok(agents::subagents::snapshot(
            session.native_session_id.as_deref(),
            spawn,
        )?)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct CitedPath {
    cited: String,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CitedMessage {
    project_id: Option<String>,
    session_id: String,
    message_id: String,
    harness: Option<agents::Harness>,
    preview: String,
}

pub struct CitedChatMessage;

impl Command for CitedChatMessage {
    const NAME: &'static str = "chats.citedMessage";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/chat/messages/{cited}";
    type Path = CitedPath;
    type Input = ();
    type Output = CitedMessage;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        _: Cx,
        CitedPath { cited }: CitedPath,
        (): (),
    ) -> std::result::Result<CitedMessage, ApiError> {
        let store = Store::open()?;
        let message = crate::delegation::cited_message(&store, &cited)?
            .ok_or_else(|| not_found("message"))?;
        let source = turns::transcript::stored_to_wire(&message)
            .parts
            .into_iter()
            .find_map(|part| part.orx);
        let agent_chat = match &source {
            Some(source) => source.from.clone().filter(|from| from.starts_with("chat_")),
            None => (message.role == "assistant").then(|| message.session_id.clone()),
        };
        let harness = message
            .native_harness
            .clone()
            .filter(|_| message.role == "assistant")
            .or(agent_chat
                .map(|id| store.get_chat_session(&id))
                .transpose()?
                .flatten()
                .map(|session| session.harness));
        let preview = crate::delegation::preview(&crate::delegation::message_text(&message));
        let project_id = store
            .get_chat_session(&message.session_id)?
            .map(|session| session.project_id);
        Ok(CitedMessage {
            project_id,
            session_id: message.session_id,
            message_id: message.id,
            harness,
            preview,
        })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessages {
    messages: Vec<agents::transcript::WireMessage>,
    #[schemars(with = "Vec<crate::QueuedItem>")]
    queued: Vec<Value>,
    active_leaf_id: Option<String>,
}

pub struct ChatMessagesList;

impl Command for ChatMessagesList {
    const NAME: &'static str = "chats.messages";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/chat/sessions/{id}/messages";
    type Path = SessionPath;
    type Input = ();
    type Output = ChatMessages;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        SessionPath { id }: SessionPath,
        (): (),
    ) -> std::result::Result<ChatMessages, ApiError> {
        let state = cx;
        // Messages first: these are two connections, so a turn writing between them
        // can only leave the leaf *ahead* of the list, which the client falls back on
        // safely — the other order hides a reply that is already in the list.
        let messages = crate::list_messages(&id)?;
        let session = Store::open()?
            .get_chat_session(&id)?
            .ok_or_else(|| not_found("chat session"))?;
        let queued = state.chat.queued_items(&id);
        Ok(ChatMessages {
            messages,
            queued,
            active_leaf_id: session.active_leaf_id,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct SubmissionPath {
    id: String,
    client_id: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Submission {
    accepted: bool,
}

pub struct ChatSubmission;

impl Command for ChatSubmission {
    const NAME: &'static str = "chats.submission";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/chat/sessions/{id}/submissions/{client_id}";
    type Path = SubmissionPath;
    type Input = ();
    type Output = Submission;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        SubmissionPath { id, client_id }: SubmissionPath,
        (): (),
    ) -> std::result::Result<Submission, ApiError> {
        let _submission = cx.chat.lock_submission(&id).await;
        let store = Store::open()?;
        if store.get_chat_session(&id)?.is_none() {
            return Err(not_found("chat session"));
        }
        Ok(Submission {
            accepted: ChatsDb(&store).has_chat_submission(&id, &client_id)?,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SendChatReq {
    text: String,
    client_turn_id: Option<String>,
    #[serde(default, deserialize_with = "present_nullable_string")]
    #[schemars(with = "Option<String>")]
    model: Option<Option<String>>,
    service_tier: Option<String>,
    permission_mode: Option<String>,
    plan_mode: Option<bool>,
    #[serde(default, deserialize_with = "present_nullable_string")]
    #[schemars(with = "Option<String>")]
    reasoning_level: Option<Option<String>>,
    #[serde(default)]
    attachments: Vec<crate::attachments::AttachmentRef>,
    #[serde(default)]
    images: Vec<crate::attachments::LegacyImageAttachment>,
    #[serde(default)]
    annotations: Vec<agents::transcript::TextAnnotation>,
    mode: Option<SendMode>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct TakeOverChatReq {
    agent: account::StoredAgentSelection,
    #[serde(flatten)]
    message: SendChatReq,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum SendMode {
    Steer,
    Queue,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct ShellCommandReq {
    command: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct MessageReply {
    message: agents::transcript::WireMessage,
}

pub struct RunShellCommand;

impl Command for RunShellCommand {
    const NAME: &'static str = "chats.shell";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/shell";
    type Path = SessionPath;
    type Input = ShellCommandReq;
    type Output = MessageReply;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        SessionPath { id }: SessionPath,
        req: ShellCommandReq,
    ) -> std::result::Result<MessageReply, ApiError> {
        let owners = cx.chat.owners;
        let state = cx;
        state.host.admit(Admit::Server)?;
        state.host.admit(Admit::DataDir)?;
        let command = req.command.trim().to_string();
        if command.is_empty() {
            return Err(bad_request("command is required"));
        }
        if state.chat.turns.state().occupied(&id).await.is_some() {
            return Err(ApiError(StatusCode::CONFLICT, "session is busy".into()));
        }
        let Some(_move_hold) = state
            .chat
            .leases()
            .at(&system::paths::data_dir())
            .hold_off_data_dir_move()
            .map_err(ApiError::from)?
        else {
            return Err(ApiError(
                StatusCode::CONFLICT,
                "A data-directory move is in progress. Try again once it finishes.".into(),
            ));
        };
        let session_id = id.clone();
        let root = tokio::task::spawn_blocking(move || {
            let store = Store::open()?;
            let session = store
                .get_chat_session(&session_id)?
                .ok_or_else(|| not_found("chat session"))?;
            let project = runs::resolve::resolve_project(&store, &session.project_id)?;
            projects::checkout(
                &store,
                owners,
                &project,
                Some(&session.id),
                projects::Create::Yes,
            )
            .map(|checkout| system::paths::canonicalize(&checkout.root).unwrap_or(checkout.root))
            .or_else(|error| {
                eprintln!("orx up: session worktree unavailable, using the clone: {error}");
                projects::checkout(
                    &store,
                    owners,
                    &project,
                    Some(&session.id),
                    projects::Create::No,
                )
                .map(|checkout| checkout.root)
            })
            .map_err(ApiError::from)
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("shell task failed: {e}")))??;
        let message = state
            .chat
            .run_shell_command(&id, command, root)
            .await
            .map_err(ApiError::from)?;
        Ok(MessageReply { message })
    }
}

pub struct CompactChatSession;

impl Command for CompactChatSession {
    const NAME: &'static str = "chats.compact";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/compact";
    type Path = SessionPath;
    type Input = ();
    type Output = MessageReply;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        SessionPath { id }: SessionPath,
        (): (),
    ) -> std::result::Result<MessageReply, ApiError> {
        let state = cx;
        state.host.admit(Admit::Server)?;
        state.host.admit(Admit::DataDir)?;
        if state.chat.turns.state().occupied(&id).await.is_some() {
            return Err(ApiError(StatusCode::CONFLICT, "session is busy".into()));
        }
        let probe = id.clone();
        tokio::task::spawn_blocking(move || {
            Store::open()?
                .get_chat_session(&probe)?
                .ok_or_else(|| not_found("chat session"))
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("compact task failed: {e}")))??;
        let message = state
            .chat
            .turns
            .compact(&id, turns::Compact::Chat)
            .await
            .map_err(ApiError::from)?
            .ok_or_else(|| ApiError::from(anyhow!("compaction of chat {id} did not start")))?;
        Ok(MessageReply { message })
    }
}

pub struct SendChatMessage;

impl Command for SendChatMessage {
    const NAME: &'static str = "chats.send";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/message";
    type Path = SessionPath;
    type Input = SendChatReq;
    type Output = Submitted;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        SessionPath { id }: SessionPath,
        req: SendChatReq,
    ) -> std::result::Result<Submitted, ApiError> {
        submit_chat_message(cx, id, req, None).await
    }
}

pub struct TakeOverChat;

impl Command for TakeOverChat {
    const NAME: &'static str = "chats.takeOver";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/takeover";
    type Path = SessionPath;
    type Input = TakeOverChatReq;
    type Output = Submitted;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        SessionPath { id }: SessionPath,
        req: TakeOverChatReq,
    ) -> std::result::Result<Submitted, ApiError> {
        submit_chat_message(cx, id, req.message, Some(req.agent)).await
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum Submitted {
    Turn {
        ok: bool,
        turn: crate::SendMessageResult,
    },
    Steered {
        ok: bool,
        steered: bool,
    },
}

pub async fn submit_chat_message(
    state: Cx,
    id: String,
    req: SendChatReq,
    agent: Option<account::StoredAgentSelection>,
) -> std::result::Result<Submitted, ApiError> {
    state.host.admit(Admit::Server)?;
    state.host.admit(Admit::DataDir)?;
    if !req.images.is_empty() {
        return Err(bad_request(
            "This window is out of date for attachments. Reload the page and send again.",
        ));
    }
    let submission = state.chat.lock_submission(&id).await;
    let store = Store::open()?;
    let session = store
        .get_chat_session(&id)?
        .ok_or_else(|| not_found("chat session"))?;
    let project = runs::resolve::resolve_project(&store, &session.project_id)?;
    let takeover = agent
        .filter(|agent| agent.harness != session.harness || agent.profile != session.profile_id);
    let harness = takeover
        .as_ref()
        .map_or(session.harness, |agent| agent.harness.clone());
    let slash_skills = crate::builtin_slash_skill_names(&project, &req.text);
    let text = req.text.trim().to_string();
    let annotations = req
        .annotations
        .into_iter()
        .filter(|annotation| !annotation.text.trim().is_empty())
        .collect::<Vec<_>>();
    if text.is_empty() && req.attachments.is_empty() && annotations.is_empty() {
        return Err(bad_request("text is required"));
    }
    if !req.attachments.is_empty() {
        let refs = req.attachments.clone();
        tokio::task::spawn_blocking(move || crate::attachments::resolve_attachments(&refs))
            .await
            .map_err(|e| ApiError::from(anyhow!("attachment check failed: {e}")))?
            .map_err(bad_request)?;
    }
    let overrides = turns::TurnOverrides {
        clear_model: req.model == Some(None),
        model: req.model.flatten(),
        service_tier: req.service_tier,
        permission_mode: req.permission_mode,
        permission_revision: None,
        plan_mode: req.plan_mode,
        plan_revision: None,
        clear_reasoning_level: harness.is_acp() && req.reasoning_level == Some(None),
        reasoning_level: req.reasoning_level.flatten(),
    };
    let conflict_or = |error: system::error::Error| {
        if crate::is_client_turn_conflict(&error) {
            ApiError(StatusCode::CONFLICT, error.to_string())
        } else {
            ApiError::from(error)
        }
    };
    let message = QueueMessageRequest {
        text,
        overrides,
        attachments: req.attachments,
        annotations,
        client_turn_id: req.client_turn_id,
        orx: None,
    };
    let turn = if let Some(mut agent) = takeover {
        check_agent(&agent)?;
        crate::switch::refuse_acp_switch(&store, &id, &agent.harness).map_err(bad_request)?;
        let catalog = state.catalog.payload(&Default::default()).await;
        agent.model = agents::selected_model(
            &catalog,
            &agent.harness,
            agent.profile.as_deref(),
            agent.model.as_deref(),
        )
        .map_err(bad_request)?;
        state.chat.user_wrote(&id).await?;
        let result = state
            .chat
            .take_over(submission, agent, message, true)
            .await
            .map_err(conflict_or)?;
        if result.existing {
            state.chat.kick_queue(id.clone(), std::time::Duration::ZERO);
        }
        Some(result)
    } else if matches!(req.mode, Some(SendMode::Steer)) {
        state
            .chat
            .steer_message_locked(submission, message)
            .await
            .map_err(conflict_or)?
    } else {
        let admission = if matches!(req.mode, Some(SendMode::Queue)) {
            crate::TurnAdmission::Queue
        } else {
            crate::TurnAdmission::QueueIfBusy
        };
        Some(
            state
                .chat
                .send_message_locked(submission, message, admission)
                .await
                .map_err(conflict_or)?,
        )
    };
    if turn.as_ref().is_none_or(|turn| !turn.existing) {
        account::telemetry::capture(account::telemetry::Event::ChatMessageSent {
            harness: agents::telemetry_harness(&harness),
        });
        for skill in slash_skills {
            account::telemetry::capture(account::telemetry::Event::SkillInvoked {
                skill,
                source: "slash",
                harness: Some(agents::telemetry_harness(&harness)),
            });
        }
    }
    Ok(match turn {
        Some(turn) => Submitted::Turn { ok: true, turn },
        None => Submitted::Steered {
            ok: true,
            steered: true,
        },
    })
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RecoverChatReq {
    action: String,
    #[serde(default, deserialize_with = "present_nullable_string")]
    #[schemars(with = "Option<String>")]
    model: Option<Option<String>>,
    #[serde(default, deserialize_with = "present_nullable_string")]
    #[schemars(with = "Option<String>")]
    service_tier: Option<Option<String>>,
    #[serde(default, deserialize_with = "present_nullable_string")]
    #[schemars(with = "Option<String>")]
    permission_mode: Option<Option<String>>,
    plan_mode: Option<bool>,
    #[serde(default, deserialize_with = "present_nullable_string")]
    #[schemars(with = "Option<String>")]
    reasoning_level: Option<Option<String>>,
}

pub fn present_nullable_string<'de, D>(
    deserializer: D,
) -> std::result::Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer).map(Some)
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct TurnPath {
    id: String,
    #[serde(rename = "turnId")]
    turn_id: String,
}

pub struct RecoverChatTurn;

impl Command for RecoverChatTurn {
    const NAME: &'static str = "chats.recoverTurn";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/turns/{turnId}/recover";
    type Path = TurnPath;
    type Input = RecoverChatReq;
    type Output = Submitted;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        TurnPath { id, turn_id }: TurnPath,
        req: RecoverChatReq,
    ) -> std::result::Result<Submitted, ApiError> {
        let state = cx;
        state.host.admit(Admit::Server)?;
        state.host.admit(Admit::DataDir)?;
        let latest = Store::open()
            .and_then(|store| turns::Turns::latest_turn(&store, &id))
            .map_err(|error| ApiError(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
        if latest.is_some_and(|turn| turn.id != turn_id) {
            return Err(ApiError(
                StatusCode::CONFLICT,
                "A later message replaced this turn.".into(),
            ));
        }
        let result = state
            .chat
            .recover_turn(
                &id,
                &turn_id,
                &req.action,
                crate::RecoveryOverrides {
                    model: req.model,
                    service_tier: req.service_tier,
                    permission_mode: req.permission_mode,
                    plan_mode: req.plan_mode,
                    reasoning_level: req.reasoning_level,
                },
            )
            .await
            .map_err(|error| ApiError(StatusCode::CONFLICT, error.to_string()))?;
        ChatsDb(&Store::open()?).note_user_resumed(&id, now_ms())?;
        Ok(Submitted::Turn {
            ok: true,
            turn: result,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ForkChatReq {
    message_id: String,
    text: Option<String>,
}

pub struct ForkChatTurn;

impl Command for ForkChatTurn {
    const NAME: &'static str = "chats.fork";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/fork";
    type Path = SessionPath;
    type Input = ForkChatReq;
    type Output = OkReply;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        SessionPath { id }: SessionPath,
        req: ForkChatReq,
    ) -> std::result::Result<OkReply, ApiError> {
        let state = cx;
        state.host.admit(Admit::Server)?;
        state.host.admit(Admit::DataDir)?;
        let edit_text = match req.text {
            Some(text) if !text.trim().is_empty() => Some(text),
            Some(_) => return Err(bad_request("text is required")),
            None => None,
        };
        let invocation = if let Some(text) = edit_text.as_deref() {
            let store = Store::open()?;
            let session = store
                .get_chat_session(&id)?
                .ok_or_else(|| not_found("chat session"))?;
            let project = runs::resolve::resolve_project(&store, &session.project_id)?;
            let skills = crate::builtin_slash_skill_names(&project, text);
            Some((session.harness, skills))
        } else {
            None
        };
        let kind = edit_text
            .map(crate::forks::ForkKind::Edit)
            .unwrap_or(crate::forks::ForkKind::Retry);
        let started = state
            .chat
            .fork_turn(&id, &req.message_id, kind)
            .await
            .map_err(bad_request)?;
        if started {
            if let Some((harness, skills)) = invocation {
                account::telemetry::capture(account::telemetry::Event::ChatMessageSent {
                    harness: agents::telemetry_harness(&harness),
                });
                for skill in skills {
                    account::telemetry::capture(account::telemetry::Event::SkillInvoked {
                        skill,
                        source: "slash",
                        harness: Some(agents::telemetry_harness(&harness)),
                    });
                }
            }
        }
        Ok(OK)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SelectBranchReq {
    leaf_id: String,
}

pub struct SelectChatBranch;

impl Command for SelectChatBranch {
    const NAME: &'static str = "chats.selectBranch";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/branch";
    type Path = SessionPath;
    type Input = SelectBranchReq;
    type Output = OkReply;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        SessionPath { id }: SessionPath,
        req: SelectBranchReq,
    ) -> std::result::Result<OkReply, ApiError> {
        let state = cx;
        state.host.admit(Admit::DataDir)?;
        state
            .chat
            .select_branch(&id, &req.leaf_id)
            .await
            .map_err(bad_request)?;
        Ok(OK)
    }
}

#[derive(Deserialize, Default, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ResumeChatReq {
    #[serde(default, deserialize_with = "present_nullable_string")]
    #[schemars(with = "Option<String>")]
    model: Option<Option<String>>,
    #[serde(default, deserialize_with = "present_nullable_string")]
    #[schemars(with = "Option<String>")]
    service_tier: Option<Option<String>>,
    #[serde(default, deserialize_with = "present_nullable_string")]
    #[schemars(with = "Option<String>")]
    permission_mode: Option<Option<String>>,
    plan_mode: Option<bool>,
    #[serde(default, deserialize_with = "present_nullable_string")]
    #[schemars(with = "Option<String>")]
    reasoning_level: Option<Option<String>>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Resumed {
    ok: bool,
    turn: Option<crate::SendMessageResult>,
}

pub struct ResumeChat;

impl Command for ResumeChat {
    const NAME: &'static str = "chats.resume";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/resume";
    type Path = SessionPath;
    type Input = ResumeChatReq;
    type Output = Resumed;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        SessionPath { id }: SessionPath,
        req: ResumeChatReq,
    ) -> std::result::Result<Resumed, ApiError> {
        let state = cx;
        state.host.admit(Admit::Server)?;
        state.host.admit(Admit::DataDir)?;
        let result = state
            .chat
            .resume_chat(
                &id,
                crate::RecoveryOverrides {
                    model: req.model,
                    service_tier: req.service_tier,
                    permission_mode: req.permission_mode,
                    plan_mode: req.plan_mode,
                    reasoning_level: req.reasoning_level,
                },
            )
            .await
            .map_err(|error| ApiError(StatusCode::CONFLICT, error.to_string()))?;
        Ok(Resumed {
            ok: true,
            turn: result,
        })
    }
}

pub struct InterruptChat;

impl Command for InterruptChat {
    const NAME: &'static str = "chats.interrupt";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/interrupt";
    type Path = SessionPath;
    type Input = ();
    type Output = OkReply;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        SessionPath { id }: SessionPath,
        (): (),
    ) -> std::result::Result<OkReply, ApiError> {
        let state = cx;
        state.chat.interrupt_by_user(&id).await?;
        Ok(OK)
    }
}

pub struct StartResearch;

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
pub struct StartResearchRequest {
    pub goal: String,
}

impl Command for StartResearch {
    const NAME: &'static str = "chats.startResearch";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/start-research";
    const AGENT: api::Agent = api::Agent::CLI;
    type Path = SessionPath;
    type Input = StartResearchRequest;
    type Output = OkReply;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        SessionPath { id }: SessionPath,
        StartResearchRequest { goal }: StartResearchRequest,
    ) -> std::result::Result<OkReply, ApiError> {
        let goal = goal.split_whitespace().collect::<Vec<_>>().join(" ");
        if goal.is_empty() || goal.chars().count() > crate::report::MAX_NOTE {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                format!(
                    "Name the goal in at most {} characters: `orx research start \"<goal>\"`.",
                    crate::report::MAX_NOTE
                ),
            ));
        }
        let refused = |message: &str| ApiError(StatusCode::CONFLICT, message.to_owned());
        let session = {
            let store = Store::open()?;
            if store.get_chat_session(&id)?.is_none() {
                return Err(ApiError(
                    StatusCode::GONE,
                    format!("Chat {id} no longer exists, so it can't keep researching."),
                ));
            }
            if !account::ui_state(&store)?.keep_researching {
                return Err(refused("The user turned off \"Let agents keep researching between messages\" in Settings, so orx won't ask for reviews between turns. Carry on without them: run results and delegates' answers still arrive in this chat."));
            }
            if !ChatsDb(&store).is_main_chat(&id)? {
                return Err(refused("Only a main chat outside a swarm can keep researching. A delegate, side chat or swarm member finishes its task and ends its turn."));
            }
            if !ChatsDb(&store).start_chat_research(&id, &goal, now_ms())? {
                return Err(refused("The user stopped this chat, so research can't start until they write or resume it. End your turn."));
            }
            store.get_chat_session(&id)?
        };
        cx.chat.emit_session(session).await;
        Ok(OK)
    }
}

pub struct StopResearch;

impl Command for StopResearch {
    const NAME: &'static str = "chats.stopResearch";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/stop-research";
    type Path = SessionPath;
    type Input = ();
    type Output = OkReply;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        SessionPath { id }: SessionPath,
        (): (),
    ) -> std::result::Result<OkReply, ApiError> {
        let session = {
            let store = Store::open()?;
            ChatsDb(&store).stop_chat_research(&id, now_ms())?;
            store.get_chat_session(&id)?
        };
        cx.chat.stop_delegates_of_stopped(&id).await;
        cx.chat.emit_session(session).await;
        Ok(OK)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct LimitTimerReq {
    stopped: bool,
}

pub struct SetChatLimitTimer;

impl Command for SetChatLimitTimer {
    const NAME: &'static str = "chats.setLimitTimer";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/limit-timer";
    type Path = SessionPath;
    type Input = LimitTimerReq;
    type Output = OkReply;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        SessionPath { id }: SessionPath,
        req: LimitTimerReq,
    ) -> std::result::Result<OkReply, ApiError> {
        let state = cx;
        state.host.admit(Admit::Server)?;
        Store::open()?
            .get_chat_session(&id)?
            .ok_or_else(|| not_found("chat session"))?;
        state.chat.set_limit_timer(&id, req.stopped).await?;
        Ok(OK)
    }
}

pub struct StopAndArchiveChat;

impl Command for StopAndArchiveChat {
    const NAME: &'static str = "chats.stopAndArchive";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/stop-and-archive";
    type Path = SessionPath;
    type Input = ();
    type Output = crate::ChatSessionView;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        SessionPath { id }: SessionPath,
        (): (),
    ) -> std::result::Result<crate::ChatSessionView, ApiError> {
        let state = cx;
        state.host.admit(Admit::DataDir)?;
        let chat = state.chat;
        let swarm_coordinator = state.swarm_coordinator;
        tokio::spawn(async move {
            let store = Store::open()?;
            store
                .get_chat_session(&id)?
                .ok_or_else(|| not_found("chat session"))?;
            if !chat.queued_items(&id).is_empty() {
                return Err(ApiError(
                    StatusCode::CONFLICT,
                    "This chat has queued messages. Remove them, then mark it done.".into(),
                ));
            }
            chat.turns.stop(&id, turns::Stop::Cancel).await?;
            let guard = chat
                .turns
                .reserve(&id, turns::Reserve::Turn(None))
                .await
                .ok_or_else(|| {
                    ApiError(
                        StatusCode::CONFLICT,
                        "The chat took on another turn. Try marking it done again.".into(),
                    )
                })?;
            chat.turns.interrupt_agent(&id).await?;
            chat.stop_delegates(&id).await?;

            let mut cancel_sessions = HashSet::from([id.clone()]);
            if let Some(swarm) = ChatsDb(&store).get_swarm_by_session(&id)? {
                if matches!(swarm.status.as_str(), "running" | "paused") {
                    crate::swarm::control_swarm(
                        &chat,
                        &swarm_coordinator,
                        &swarm.id,
                        "stop",
                        Some(crate::swarm::ARCHIVED_REASON),
                        &crate::swarm::SwarmLimitChange::default(),
                    )
                    .await
                    .map_err(|error| anyhow!("Could not stop swarm {}: {error}", swarm.id))?;
                }
                let fresh_swarm = ChatsDb(&store).get_swarm(&swarm.id)?.unwrap_or(swarm);
                for member in ChatsDb(&store).list_swarm_members(&fresh_swarm.id)? {
                    cancel_sessions.insert(member.session_id);
                }
                if let Some(companion_id) = fresh_swarm.companion_session_id.as_deref() {
                    cancel_sessions.insert(companion_id.to_string());
                    if companion_id != id {
                        let _ = chat.turns.stop(companion_id, turns::Stop::Cancel).await;
                    }
                }
            }

            let reason = format!("Cancel requested by marking chat {id} done in the dashboard.");
            let owned = runs::Runs::find(&store, runs::Find::StartedInChats)?
                .into_iter()
                .filter(|run| {
                    run.chat_session_id
                        .as_ref()
                        .is_some_and(|chat| cancel_sessions.contains(chat))
                })
                .map(|run| (run.chat_session_id.clone(), run))
                .collect();
            let failures = chat
                .runs
                .cancel_all(
                    owned,
                    &reason,
                    Some(&runs::StopContext::by(runs::StopBy::User)),
                )
                .await?;
            if let Some(failure) = failures.first() {
                return Err(anyhow!("Could not stop experiment run {failure}").into());
            }
            ChatsDb(&store).set_chat_session_archived(&id, true)?;
            guard.release().await;
            let session = chat
                .emit_session(store.get_chat_session(&id)?)
                .await
                .ok_or_else(|| not_found("chat session"))?;
            Ok(chat
                .session_json(&session, chat.turns.state().occupied(&id).await.is_some())
                .await)
        })
        .await
        .map_err(|error| anyhow!("Could not finish marking the chat done: {error}"))?
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct BackgroundTaskPath {
    id: String,
    task: String,
}

pub struct StopBackgroundTask;

impl Command for StopBackgroundTask {
    const NAME: &'static str = "chats.stopBackground";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/background/{task}/stop";
    type Path = BackgroundTaskPath;
    type Input = ();
    type Output = OkReply;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        BackgroundTaskPath { id, task }: BackgroundTaskPath,
        (): (),
    ) -> std::result::Result<OkReply, ApiError> {
        let state = cx;
        state.host.admit(Admit::DataDir)?;
        if !state.chat.stop_background(&id, &task).await? {
            return Err(ApiError(
                StatusCode::NOT_FOUND,
                "That background task has already finished.".into(),
            ));
        }
        Ok(OK)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct QueueItemPath {
    id: String,
    #[serde(rename = "itemId")]
    item_id: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct QueueRemoved {
    ok: bool,
    removed: bool,
}

pub struct CancelQueuedChat;

impl Command for CancelQueuedChat {
    const NAME: &'static str = "chats.queue.cancel";
    const METHOD: Option<Method> = Some(Method::DELETE);
    const PATH: &'static str = "/api/chat/sessions/{id}/queue/{itemId}";
    type Path = QueueItemPath;
    type Input = ();
    type Output = QueueRemoved;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        QueueItemPath { id, item_id }: QueueItemPath,
        (): (),
    ) -> std::result::Result<QueueRemoved, ApiError> {
        let state = cx;
        let removed = state.chat.cancel_queued(&id, &item_id)?;
        Ok(QueueRemoved { ok: true, removed })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct QueueRetried {
    ok: bool,
    retried: bool,
}

pub struct RetryQueuedChat;

impl Command for RetryQueuedChat {
    const NAME: &'static str = "chats.queue.retry";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/queue/{itemId}";
    type Path = QueueItemPath;
    type Input = ();
    type Output = QueueRetried;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        QueueItemPath { id, item_id }: QueueItemPath,
        (): (),
    ) -> std::result::Result<QueueRetried, ApiError> {
        let state = cx;
        state.host.admit(Admit::Server)?;
        state.host.admit(Admit::DataDir)?;
        let retried = state.chat.retry_queued(&id, &item_id)?;
        if !retried {
            return Err(ApiError(
                StatusCode::CONFLICT,
                "queued message is no longer available for retry".into(),
            ));
        }
        Ok(QueueRetried { ok: true, retried })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct EditQueuedReq {
    text: String,
}

pub struct EditQueuedChat;

impl Command for EditQueuedChat {
    const NAME: &'static str = "chats.queue.edit";
    const METHOD: Option<Method> = Some(Method::PATCH);
    const PATH: &'static str = "/api/chat/sessions/{id}/queue/{itemId}";
    type Path = QueueItemPath;
    type Input = EditQueuedReq;
    type Output = OkReply;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        QueueItemPath { id, item_id }: QueueItemPath,
        EditQueuedReq { text }: EditQueuedReq,
    ) -> std::result::Result<OkReply, ApiError> {
        let state = cx;
        state.host.admit(Admit::Server)?;
        state.host.admit(Admit::DataDir)?;
        match state.chat.edit_queued(&id, &item_id, &text).await? {
            crate::queue::EditQueuedOutcome::Edited => Ok(OK),
            crate::queue::EditQueuedOutcome::Conflict(reason) => {
                Err(ApiError(StatusCode::CONFLICT, reason.into()))
            }
        }
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct QueueSteered {
    ok: bool,
    steered: bool,
}

pub struct SteerQueuedChat;

impl Command for SteerQueuedChat {
    const NAME: &'static str = "chats.queue.steer";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/queue/{itemId}/steer";
    type Path = QueueItemPath;
    type Input = ();
    type Output = QueueSteered;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        QueueItemPath { id, item_id }: QueueItemPath,
        (): (),
    ) -> std::result::Result<QueueSteered, ApiError> {
        let state = cx;
        state.host.admit(Admit::Server)?;
        state.host.admit(Admit::DataDir)?;
        match state.chat.steer_queued(&id, &item_id).await? {
            crate::queue::SteerQueuedOutcome::Steered => Ok(QueueSteered {
                ok: true,
                steered: true,
            }),
            crate::queue::SteerQueuedOutcome::Started => Ok(QueueSteered {
                ok: true,
                steered: false,
            }),
            crate::queue::SteerQueuedOutcome::Conflict(reason) => {
                Err(ApiError(StatusCode::CONFLICT, reason.into()))
            }
        }
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RespondReq {
    prompt_id: String,
    #[serde(default = "default_true")]
    approve: bool,
    #[serde(default)]
    resume_mode: Option<String>,
    #[serde(default)]
    answers: Vec<String>,
    #[serde(default)]
    note: Option<String>,
    #[serde(default)]
    annotations: Vec<agents::transcript::TextAnnotation>,
    #[serde(default)]
    env: Vec<agents::transcript::EnvAnswer>,
}

pub fn default_true() -> bool {
    true
}

pub struct RespondChat;

impl Command for RespondChat {
    const NAME: &'static str = "chats.respond";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/respond";
    type Path = SessionPath;
    type Input = RespondReq;
    type Output = OkReply;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        SessionPath { id }: SessionPath,
        req: RespondReq,
    ) -> std::result::Result<OkReply, ApiError> {
        let state = cx;
        state.host.admit(Admit::Server)?;
        state
            .chat
            .respond(agents::transcript::PromptAnswer {
                session_id: id,
                prompt_id: req.prompt_id,
                approve: req.approve,
                resume_mode: req.resume_mode,
                answers: req.answers,
                note: req.note,
                annotations: req
                    .annotations
                    .into_iter()
                    .filter(|annotation| !annotation.text.trim().is_empty())
                    .collect(),
                from: None,
                env: req.env,
            })
            .await
            .map_err(bad_request)?;
        Ok(OK)
    }
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChatLitSources {
    disabled_lit_sources: Option<Vec<String>>,
}

pub struct GetChatLitSources;

impl Command for GetChatLitSources {
    const NAME: &'static str = "chats.litSources.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/chat/sessions/{id}/lit-sources";
    type Path = SessionPath;
    type Input = ();
    type Output = ChatLitSources;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        _: Cx,
        SessionPath { id }: SessionPath,
        (): (),
    ) -> std::result::Result<ChatLitSources, ApiError> {
        let store = Store::open()?;
        store
            .get_chat_session(&id)?
            .ok_or_else(|| not_found("chat"))?;
        Ok(ChatLitSources {
            disabled_lit_sources: ChatsDb(&store).chat_lit_sources(&id)?,
        })
    }
}

pub struct SetChatLitSources;

impl Command for SetChatLitSources {
    const NAME: &'static str = "chats.litSources.set";
    const METHOD: Option<Method> = Some(Method::PUT);
    const PATH: &'static str = "/api/chat/sessions/{id}/lit-sources";
    type Path = SessionPath;
    type Input = ChatLitSources;
    type Output = ChatLitSources;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        SessionPath { id }: SessionPath,
        req: ChatLitSources,
    ) -> std::result::Result<ChatLitSources, ApiError> {
        let disabled = req
            .disabled_lit_sources
            .map(cx.wiring.lit_sources)
            .transpose()
            .map_err(bad_request)?;
        if !ChatsDb(&Store::open()?).set_chat_lit_sources(&id, disabled.as_deref())? {
            return Err(not_found("chat"));
        }
        Ok(ChatLitSources {
            disabled_lit_sources: disabled,
        })
    }
}

pub struct Milestone;

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
pub struct MilestoneRequest {
    pub note: String,
    #[serde(default)]
    pub stop: bool,
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum MilestoneNoted {
    Skipped { noted: bool, why: String },
    Noted { noted: bool },
}

impl Command for Milestone {
    const NAME: &'static str = "chat.milestone";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/milestone";
    const AGENT: api::Agent = api::Agent::CLI;
    type Path = SessionPath;
    type Input = MilestoneRequest;
    type Output = MilestoneNoted;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        SessionPath { id }: SessionPath,
        request: MilestoneRequest,
    ) -> std::result::Result<MilestoneNoted, ApiError> {
        use crate::report;
        let note = request
            .note
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if note.is_empty() || note.chars().count() > report::MAX_NOTE {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                if request.stop {
                    format!(
                        "Research wasn't stopped. Say why it ends in at most {} characters: `orx research stop \"<why>\"`.",
                        report::MAX_NOTE
                    )
                } else {
                    format!(
                        "Say what changed in at most {} characters: `orx milestone \"<what changed>\"`.",
                        report::MAX_NOTE
                    )
                },
            ));
        }
        let (noted, stopped) = {
            let store = Store::open()?;
            // Not 404, which `orx milestone` reads as an `orx up` older than this route.
            let chat = store.get_chat_session(&id)?.ok_or_else(|| {
                ApiError(
                    StatusCode::GONE,
                    format!("Chat {id} no longer exists, so it has no status report."),
                )
            })?;
            if request.stop && !ChatsDb(&store).end_chat_research(&id)? {
                return Err(ApiError(
                    StatusCode::CONFLICT,
                    "This chat isn't researching on its own, so there is nothing to stop and nothing was noted. To note a change, run `orx milestone \"<what changed>\"`.".into(),
                ));
            }
            let noted = match report::milestone(&store, &chat, &note)? {
                report::Milestone::Noted => MilestoneNoted::Noted { noted: true },
                report::Milestone::Skipped(why) => MilestoneNoted::Skipped { noted: false, why },
            };
            if !request.stop {
                return Ok(noted);
            }
            (noted, store.get_chat_session(&id)?)
        };
        cx.chat.emit_session(stopped).await;
        Ok(noted)
    }
}

pub struct Search;

impl Command for Search {
    const NAME: &'static str = "search";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/search";
    type Path = ();
    type Input = crate::db::SearchRequest;
    type Output = crate::db::SearchPage;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        _: Cx,
        (): (),
        request: crate::db::SearchRequest,
    ) -> std::result::Result<crate::db::SearchPage, ApiError> {
        let query = request.prepare().map_err(bad_request)?;
        tokio::task::spawn_blocking(move || {
            ChatsDb(&Store::open()?)
                .search_chat_messages(&query)
                .map_err(ApiError::from)
        })
        .await
        .map_err(|err| ApiError::from(anyhow!("Search task stopped: {err}")))?
    }
}
