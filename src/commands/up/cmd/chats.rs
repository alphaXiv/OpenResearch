use crate::store::StoreExt;
use std::collections::{BTreeSet, HashMap, HashSet};

use axum::http::StatusCode;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::projects::Project;
use super::{Command, Cx, Method, ENGINE_BODY_LIMIT};
use orx_projects::commands::files::{resolve_checkout_root, session_checkout_root, CheckoutRoot};
use crate::commands::up::{
    api_v2, bad_request, blocking_api, check_agent, delete_project_inner, diff_json,
    harnesses_payload, new_chat_settings, not_found, present_nullable_string, project_settings,
    reject_if_moving, reject_if_stopping, report_routes, 
    sidebar_row_json, sidebar_session_json, sidebar_totals, swarm,
    ApiError, ApiRun, DeleteProjectQuery, HarnessQuery,
};
use crate::error::{anyhow, Result};
use crate::local;
use crate::store::{now_ms, Store, StoredAgentSelection, StoredChatSession};
use crate::ui_event::UiEvent;

commands!(
    List,
    Create,
    Get,
    Update,
    Delete,
    Messages,
    Cited,
    Submission,
    Experiments,
    Subagent,
    Configure,
    Worktree,
    Send,
    TakeOver,
    Shell,
    Move,
    CancelMove,
    Compact,
    Report,
    RefreshReport,
    MarkReportRead,
    SetReportEnabled,
    ReportModels,
    SetReportModel,
    ActiveRuns,
    ShownRuns,
    DismissShownRun,
    NativeList,
    NativeImport,
    RecoverTurn,
    Side,
    Fork,
    Branch,
    Interrupt,
    LimitTimer,
    StopAndArchive,
    StopBackground,
    CancelQueued,
    RetryQueued,
    SteerQueued,
    Respond,
    LitSources,
    SetLitSources,
    Milestone,
    SessionSwarm,
    ProjectSwarms,
    CreateSwarm,
    GetSwarm,
    PostToSwarm,
    MarkSwarmRead,
    ControlSwarm,
    SwitchSwarmMemberAgent,
    SwarmCheckin,
    AnswerSwarmQuestion,
);

#[derive(Serialize, Deserialize, JsonSchema)]
pub(crate) struct Acknowledged {
    pub(crate) ok: bool,
}

const OK: Acknowledged = Acknowledged { ok: true };

#[derive(Serialize, Deserialize, JsonSchema)]
pub(crate) struct SessionReply {
    pub(crate) session: Value,
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SessionsQuery {
    project_id: Option<String>,
    scope: Option<String>,
    archived: Option<bool>,
    before_updated_at: Option<i64>,
    before_id: Option<String>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SidebarCursor {
    updated_at: i64,
    id: String,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct SidebarPage {
    sessions: Vec<Value>,
    next: Option<SidebarCursor>,
    total: i64,
    totals: Value,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct SessionList {
    sessions: Vec<Value>,
}

#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
pub(crate) enum ChatList {
    Sidebar(SidebarPage),
    Sessions(SessionList),
}

pub(crate) struct List;

impl Command for List {
    const NAME: &'static str = "chats.list";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/chat/sessions";
    type Cx = Cx;
    type Path = ();
    type Input = SessionsQuery;
    type Output = ChatList;
    type Error = ApiError;

    async fn handle(cx: Cx, (): (), q: SessionsQuery) -> Result<ChatList, ApiError> {
        let state = cx.app();
        let catalog = state
            .harnesses
            .lock()
            .await
            .as_ref()
            .map(|(_, catalog)| catalog.clone())
            .unwrap_or(Value::Null);
        let store = Store::open()?;
        if q.scope.as_deref() == Some("sidebar") {
            let before = match (q.before_updated_at, q.before_id.as_deref()) {
                (Some(at), Some(id)) => Some((at, id)),
                (None, None) => None,
                _ => return Err(bad_request("both cursor fields are required")),
            };
            let mut sessions = store.list_sidebar_chat_sessions(q.archived, before)?;
            let has_more = sessions.len() > 50;
            sessions.truncate(50);
            let next = sessions
                .last()
                .filter(|_| has_more)
                .map(|session| SidebarCursor {
                    updated_at: session.updated_at,
                    id: session.id.clone(),
                });
            let busy = state.chat.busy_sessions().await;
            let background = state.chat.waiting_on().await?;
            if before.is_none() {
                let live: Vec<&str> = busy
                    .iter()
                    .chain(background.keys())
                    .map(String::as_str)
                    .collect();
                for session in store.sidebar_chat_sessions_at_work(q.archived, &live)? {
                    if !sessions.iter().any(|listed| listed.id == session.id) {
                        sessions.push(session);
                    }
                }
            }
            let sessions: Vec<Value> = sessions
                .iter()
                .map(|session| {
                    sidebar_row_json(
                        &store,
                        session,
                        busy.contains(&session.id),
                        background.get(&session.id),
                        &catalog,
                    )
                })
                .collect::<Result<_>>()?;
            return Ok(ChatList::Sidebar(SidebarPage {
                sessions,
                next,
                total: store.count_sidebar_chat_sessions(q.archived)?,
                totals: sidebar_totals(&store)?,
            }));
        }
        let sessions = match (q.project_id.as_deref(), q.scope.as_deref()) {
            (Some(project_id), _) => store.list_chat_sessions_by_project(project_id)?,
            (None, Some("all")) => store.list_all_chat_sessions()?,
            (None, _) => return Err(bad_request("projectId or scope=all is required")),
        };
        let busy = state.chat.busy_sessions().await;
        let background = state.chat.waiting_on().await?;
        let sessions: Vec<Value> = sessions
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
        Ok(ChatList::Sessions(SessionList { sessions }))
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NewChat {
    pub(crate) profile: Option<String>,
    pub(crate) project_id: String,
    pub(crate) harness: Option<String>,
    pub(crate) model: Option<String>,
    pub(crate) service_tier: Option<String>,
    pub(crate) permission_mode: Option<String>,
    #[serde(default)]
    pub(crate) plan_mode: bool,
    pub(crate) reasoning_level: Option<String>,
    #[serde(default)]
    #[schemars(with = "Option<Vec<crate::LitSource>>")]
    pub(crate) disabled_lit_sources: Option<Vec<String>>,
}

pub(crate) struct Create;

impl Command for Create {
    const NAME: &'static str = "chats.create";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/chat/sessions";
    type Cx = Cx;
    type Path = ();
    type Input = NewChat;
    type Output = SessionReply;
    type Error = ApiError;

    async fn handle(cx: Cx, (): (), mut req: NewChat) -> Result<SessionReply, ApiError> {
        let state = cx.app();
        let _admission = state.admit_project(&req.project_id)?;
        let store = Store::open()?;
        let project = local::resolve::resolve_project(&store, &req.project_id)?;
        let _scratch_guard = if project.is_unnamed_scratch() {
            let guard = state.project_creation_lock.clone().lock_owned().await;
            if !store.list_chat_sessions_by_project(&project.id)?.is_empty() {
                req.project_id = local::projects::scratch_project(&store)?.id;
            }
            Some(guard)
        } else {
            None
        };
        let catalog = harnesses_payload(&state.catalog, &HarnessQuery::default()).await;
        if req.harness.is_none() {
            if let Some(profile) = req.profile.as_deref() {
                req.harness = Some(
                    local::agent_profiles::harness_of(profile)
                        .ok_or_else(|| bad_request("Choose an existing agent account"))?
                        .to_string(),
                );
            }
        }
        if req.harness.is_none() {
            let mut preferences = store.ui_state()?;
            let project = store.project_settings(&req.project_id)?;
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
        if !local::harness::is_chat_harness(&harness) {
            return Err(bad_request(format!("unknown harness: {harness}")));
        }
        let nonempty = |s: Option<String>| s.filter(|v| !v.trim().is_empty());
        let permission_mode = nonempty(req.permission_mode);
        let service_tier = nonempty(req.service_tier);
        if permission_mode
            .as_deref()
            .is_some_and(|mode| local::harness::permission_mode_for(&harness, mode).is_none())
        {
            return Err(bad_request(
                "invalid permission mode for the selected agent",
            ));
        }
        if service_tier
            .as_deref()
            .is_some_and(|tier| local::harness::service_tier_for(&harness, tier).is_none())
        {
            return Err(bad_request("invalid speed for the selected agent"));
        }
        if req.plan_mode && !local::harness::supports_command_plan(&harness) {
            return Err(bad_request("this agent activates Plan through permissions"));
        }
        if let Some(id) = &req.profile {
            local::agent_profiles::home(id, &harness).map_err(bad_request)?;
        }
        let model = local::harness::selected_model(
            &catalog,
            &harness,
            req.profile.as_deref(),
            req.model.as_deref(),
        )
        .map_err(bad_request)?;
        let disabled_lit_sources = req
            .disabled_lit_sources
            .map(project_settings::lit_sources)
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
        store.create_chat_session(&session)?;
        if let Some(disabled) = &disabled_lit_sources {
            store.set_chat_lit_sources(&session.id, Some(disabled))?;
        }
        state.chat.emit_session(Some(session.clone())).await;
        Ok(SessionReply {
            session: state.chat.session_json(&session, false).await,
        })
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChatReply {
    pub(crate) session: Value,
    pub(crate) reported_model: Option<String>,
}

pub(crate) struct Get;

impl Command for Get {
    const NAME: &'static str = "chats.get";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/chat/sessions/{id}";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = ChatReply;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, (): ()) -> Result<ChatReply, ApiError> {
        let state = cx.app();
        let (session, reported_model) = {
            let store = Store::open()?;
            let session = store
                .get_chat_session(&id)?
                .ok_or_else(|| not_found("chat session"))?;
            let reported_model = store.last_reported_chat_model(&id)?;
            (
                session,
                reported_model.map(|model| crate::local::model_routes::canonical(&model)),
            )
        };
        let busy = state.chat.is_busy(&id).await;
        Ok(ChatReply {
            session: state.chat.session_json(&session, busy).await,
            reported_model,
        })
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChatEdit {
    #[schemars(with = "Option<Value>")]
    agent: Option<StoredAgentSelection>,
    harness: Option<String>,
    #[serde(default, deserialize_with = "present_nullable_string")]
    profile: Option<Option<String>>,
    #[serde(default, deserialize_with = "present_nullable_string")]
    model: Option<Option<String>>,
    service_tier: Option<String>,
    reasoning_level: Option<String>,
    archived: Option<bool>,
    title: Option<String>,
    plan_mode: Option<bool>,
    permission_mode: Option<String>,
    #[serde(default, deserialize_with = "present_nullable_string")]
    goal: Option<Option<String>>,
    #[schemars(with = "Option<Value>")]
    autonomy: Option<serde::de::IgnoredAny>,
    notify_parent: Option<bool>,
}

pub(crate) struct Update;

impl Command for Update {
    const NAME: &'static str = "chats.update";
    const METHOD: Method = Method::Patch;
    const PATH: &'static str = "/api/chat/sessions/{id}";
    type Cx = Cx;
    type Path = String;
    type Input = ChatEdit;
    type Output = SessionReply;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, req: ChatEdit) -> Result<SessionReply, ApiError> {
        let state = cx.app();
        reject_if_moving(state)?;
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
            let catalog = harnesses_payload(&state.catalog, &HarnessQuery::default()).await;
            selection.model = local::harness::selected_model(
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
                if let Some(swarm) = Store::open()?.get_swarm_by_session(&id)? {
                    if matches!(swarm.status.as_str(), "running" | "paused") {
                        let _ = crate::local::swarm::control_swarm(
                            &state.chat,
                            &state.swarm_coordinator,
                            &swarm.id,
                            "stop",
                            Some(crate::local::swarm::ARCHIVED_REASON),
                            &crate::local::swarm::SwarmLimitChange::default(),
                        )
                        .await;
                    }
                }
            }
            let store = Store::open()?;
            store.set_chat_session_archived(&id, archived)?;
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
            if harness == "claude-code" {
                local::harness::claude::check_full_access(local::harness::permission_mode_for(
                    &harness,
                    &permission_mode,
                ))
                .map_err(bad_request)?;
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
            let session = local::chat::delegation::release_delegate(&store, &id)?
                .ok_or_else(|| not_found("chat session"))?;
            state.chat.emit_session(Some(session.clone())).await;
            if let Some(parent) = parent {
                state
                    .chat
                    .emit_event(UiEvent::ChatBackground { session_id: parent });
            }
            session
        } else {
            return Err(bad_request("nothing to update"));
        };
        let busy = state.chat.is_busy(&id).await;
        Ok(SessionReply {
            session: state.chat.session_json(&session, busy).await,
        })
    }
}

pub(crate) struct Delete;

impl Command for Delete {
    const NAME: &'static str = "chats.delete";
    const METHOD: Method = Method::Delete;
    const PATH: &'static str = "/api/chat/sessions/{id}";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = Acknowledged;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, (): ()) -> Result<Acknowledged, ApiError> {
        let state = cx.app().clone();
        reject_if_moving(&state)?;
        let chat = state.chat.clone();
        let store = Store::open()?;
        let scratch = store
            .get_chat_session(&id)?
            .map(|session| store.get_local_project(&session.project_id))
            .transpose()?
            .flatten()
            .filter(local::model::LocalProject::is_unnamed_scratch);
        drop(store);
        tokio::spawn(async move {
            chat.delete_session(&id).await?;
            let Some(project) = scratch else {
                return Ok(());
            };
            let query = DeleteProjectQuery {
                delete_artifacts: true,
                only_unused_scratch: true,
            };
            match delete_project_inner(state, project.id.clone(), query).await {
                Ok(deleted) if !deleted.ok => {}
                Ok(deleted) => {
                    if let Some(Some(error)) = deleted.artifacts_error {
                        eprintln!("orx up: {error}");
                    }
                    if let Err(error) = std::fs::remove_dir_all(&project.repo_path) {
                        eprintln!("orx up: could not remove {}: {error}", project.repo_path);
                    }
                }
                Err(error) => eprintln!(
                    "orx up: kept the scratch project {} after its last chat: {}",
                    project.id, error.1
                ),
            }
            Ok::<_, crate::error::Error>(())
        })
        .await
        .map_err(|error| anyhow!("chat deletion task failed: {error}"))??;
        Ok(OK)
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChatMessages {
    #[schemars(with = "Vec<Value>")]
    messages: Vec<local::chat::WireMessage>,
    queued: Vec<Value>,
    active_leaf_id: Option<String>,
}

pub(crate) struct Messages;

impl Command for Messages {
    const NAME: &'static str = "chats.messages";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/chat/sessions/{id}/messages";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = ChatMessages;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, (): ()) -> Result<ChatMessages, ApiError> {
        // Messages first: these are two connections, so a turn writing between them
        // can only leave the leaf *ahead* of the list, which the client falls back on
        // safely — the other order hides a reply that is already in the list.
        let messages = local::chat::list_messages(&id)?;
        let session = Store::open()?
            .get_chat_session(&id)?
            .ok_or_else(|| not_found("chat session"))?;
        let queued = cx.chat().queued_items(&id);
        Ok(ChatMessages {
            messages,
            queued,
            active_leaf_id: session.active_leaf_id,
        })
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CitedMessage {
    project_id: Option<String>,
    session_id: String,
    message_id: String,
    harness: Option<String>,
    preview: String,
}

pub(crate) struct Cited;

impl Command for Cited {
    const NAME: &'static str = "chats.cited";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/chat/messages/{cited}";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = CitedMessage;
    type Error = ApiError;

    async fn handle(_: Cx, cited: String, (): ()) -> Result<CitedMessage, ApiError> {
        let store = Store::open()?;
        let message = local::chat::delegation::cited_message(&store, &cited)?
            .ok_or_else(|| not_found("message"))?;
        let source = local::chat::stored_to_wire(&message)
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
        let preview =
            local::chat::delegation::preview(&local::chat::delegation::message_text(&message));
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

#[derive(Serialize, JsonSchema)]
pub(crate) struct SubmissionState {
    accepted: bool,
}

pub(crate) struct Submission;

impl Command for Submission {
    const NAME: &'static str = "chats.submission";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/chat/sessions/{id}/submissions/{client_id}";
    type Cx = Cx;
    type Path = (String, String);
    type Input = ();
    type Output = SubmissionState;
    type Error = ApiError;

    async fn handle(
        _: Cx,
        (id, client_id): (String, String),
        (): (),
    ) -> Result<SubmissionState, ApiError> {
        let store = Store::open()?;
        if store.get_chat_session(&id)?.is_none() {
            return Err(not_found("chat session"));
        }
        Ok(SubmissionState {
            accepted: store.has_chat_submission(&id, &client_id)?,
        })
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChatExperiment {
    #[schemars(with = "Value")]
    experiment: local::model::LocalExperiment,
    project_name: String,
    current_run: Option<Value>,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct ChatExperiments {
    experiments: Vec<ChatExperiment>,
}

pub(crate) struct Experiments;

impl Command for Experiments {
    const NAME: &'static str = "chats.experiments";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/chat/sessions/{id}/experiments";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = ChatExperiments;
    type Error = ApiError;

    async fn handle(_: Cx, id: String, (): ()) -> Result<ChatExperiments, ApiError> {
        let store = Store::open()?;
        store
            .get_chat_session(&id)?
            .ok_or_else(|| not_found("chat session"))?;
        let experiments = store
            .list_experiments_by_chat_session(&id)?
            .into_iter()
            .map(|row| {
                let current_run = row
                    .current_run
                    .map(|run| {
                        let mut value = serde_json::to_value(ApiRun::new(&store, &run)?)?;
                        value["cancelRequested"] = json!(run.cancel_requested);
                        value["endedAt"] = json!(run.ended_at);
                        Ok::<_, crate::error::Error>(value)
                    })
                    .transpose()?;

                Ok(ChatExperiment {
                    experiment: row.experiment,
                    project_name: row.project_name,
                    current_run,
                })
            })
            .collect::<Result<Vec<_>>>()?;

        Ok(ChatExperiments { experiments })
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SubagentQuery {
    part_id: String,
}

pub(crate) struct Subagent;

impl Command for Subagent {
    const NAME: &'static str = "chats.subagent";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/chat/sessions/{id}/subagent";
    type Cx = Cx;
    type Path = String;
    type Input = SubagentQuery;
    type Output = Value;
    type Error = ApiError;

    async fn handle(_: Cx, id: String, query: SubagentQuery) -> Result<Value, ApiError> {
        let session = Store::open()?
            .get_chat_session(&id)?
            .ok_or_else(|| not_found("chat session"))?;
        let mut messages = local::chat::list_messages(&id)?;
        let spawn = messages
            .iter_mut()
            .find_map(|message| local::chat::find_part_mut(&mut message.parts, &query.part_id))
            .ok_or_else(|| not_found("subagent"))?;
        Ok(json!(local::chat::subagent::snapshot(&session, spawn)?))
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NativeConfiguration {
    option_id: String,
    value: String,
}

pub(crate) struct Configure;

impl Command for Configure {
    const NAME: &'static str = "chats.configure";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/chat/sessions/{id}/configuration";
    type Cx = Cx;
    type Path = String;
    type Input = NativeConfiguration;
    type Output = Value;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, input: NativeConfiguration) -> Result<Value, ApiError> {
        let state = cx.app();
        reject_if_moving(state)?;
        let store = Store::open()?;
        let session = store
            .get_chat_session(&id)?
            .ok_or_else(|| not_found("chat session"))?;
        let saved = store
            .acp_session_state(&id)?
            .ok_or_else(|| bad_request("This chat is not an ACP session"))?;
        let _reservation;
        let client = match state.chat.acp.connected(&id).await {
            Ok(client) => {
                _reservation = None;
                client
            }
            Err(_) => {
                _reservation = Some(
                    local::chat::TurnGuard::claim(&state.chat, &id, None)
                        .await
                        .ok_or_else(|| {
                            bad_request(
                                "Chat is busy; try changing the option again after the turn finishes",
                            )
                        })?,
                );
                let native_id = session.native_session_id.as_deref().ok_or_else(|| {
                    bad_request("Start the conversation before changing agent options")
                })?;
                let project = local::resolve::resolve_project(&store, &session.project_id)?;
                let session_id = id.clone();
                let (cwd, _) = tokio::task::spawn_blocking(move || {
                    local::opencode::ensure_playbook(
                        &project,
                        &session_id,
                        Some(local::harness::acp::SESSION_SKILLS_DIR),
                    )
                })
                .await
                .map_err(bad_request)?
                .map_err(bad_request)?;
                let client = state
                    .chat
                    .acp
                    .get(&id, &saved.launch, &cwd)
                    .await
                    .map_err(bad_request)?;
                let mcp_servers = local::harness::acp::orx_mcp_servers(&id, state.chat.up_port())
                    .map_err(bad_request)?;
                match client.restore(native_id, &cwd, mcp_servers).await {
                    Ok(configuration) => store.set_acp_configuration(&id, &configuration)?,
                    Err(error) => {
                        state.chat.acp.stop(&id).await;
                        return Err(bad_request(error));
                    }
                }
                client.end_turn();
                client
            }
        };
        client
            .configure(&id, &input.option_id, &input.value)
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
            .session_json(&session, state.chat.is_busy(&id).await)
            .await)
    }
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct NoWorktree {
    exists: bool,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SessionWorktree {
    exists: bool,
    branch: Option<String>,
    baseline_branch: String,
    base_sha: String,
    #[schemars(with = "Value")]
    files: Vec<local::git::ChangedFile>,
    diff: Value,
}

#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
pub(crate) enum ChatWorktree {
    Missing(NoWorktree),
    Found(SessionWorktree),
}

pub(crate) struct Worktree;

impl Command for Worktree {
    const NAME: &'static str = "chats.worktree";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/chat/sessions/{id}/worktree";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = ChatWorktree;
    type Error = ApiError;

    async fn handle(_: Cx, id: String, (): ()) -> Result<ChatWorktree, ApiError> {
        blocking_api(move || {
            let store = Store::open()?;
            let session = store
                .get_chat_session(&id)?
                .ok_or_else(|| not_found("chat session"))?;
            let project = local::resolve::resolve_project(&store, &session.project_id)?;
            let (root, root_kind) = resolve_checkout_root(&store, &project, Some(&id))?;
            if root_kind != CheckoutRoot::Worktree {
                return Ok(ChatWorktree::Missing(NoWorktree { exists: false }));
            }
            let branch = local::git::current_branch(&root);
            let baseline = project.baseline_branch;
            let base = local::git::merge_base(&root, &baseline, "HEAD")?
                .unwrap_or_else(|| "HEAD".to_string());
            let files = local::git::changed_files(&root, &base)?;
            let payload = local::git::working_tree_diff_against(&root, Some(&base))?;
            Ok(ChatWorktree::Found(SessionWorktree {
                exists: true,
                branch,
                baseline_branch: baseline,
                base_sha: base,
                files,
                diff: diff_json(payload),
            }))
        })
        .await
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChatSend {
    text: String,
    client_turn_id: Option<String>,
    #[serde(default, deserialize_with = "present_nullable_string")]
    model: Option<Option<String>>,
    service_tier: Option<String>,
    permission_mode: Option<String>,
    plan_mode: Option<bool>,
    reasoning_level: Option<String>,
    #[serde(default)]
    #[schemars(with = "Vec<Value>")]
    images: Vec<local::chat::ImageAttachment>,
    #[serde(default)]
    #[schemars(with = "Vec<Value>")]
    annotations: Vec<local::chat::TextAnnotation>,
    mode: Option<SendMode>,
}

#[derive(Deserialize, JsonSchema)]
pub(crate) struct ChatTakeOver {
    #[schemars(with = "Value")]
    agent: StoredAgentSelection,
    #[serde(flatten)]
    message: ChatSend,
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum SendMode {
    Steer,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct TurnReply {
    ok: bool,
    turn: Value,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct Steered {
    ok: bool,
    steered: bool,
}

#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
pub(crate) enum Sent {
    Turn(TurnReply),
    Steered(Steered),
}

fn turn(result: impl Serialize) -> Result<Sent> {
    Ok(Sent::Turn(TurnReply {
        ok: true,
        turn: serde_json::to_value(result)?,
    }))
}

async fn submit_chat_message(
    cx: &Cx,
    id: String,
    req: ChatSend,
    agent: Option<StoredAgentSelection>,
) -> Result<Sent, ApiError> {
    let state = cx.app();
    reject_if_stopping(state)?;
    reject_if_moving(state)?;
    let store = Store::open()?;
    let session = store
        .get_chat_session(&id)?
        .ok_or_else(|| not_found("chat session"))?;
    let project = local::resolve::resolve_project(&store, &session.project_id)?;
    let takeover = agent
        .filter(|agent| agent.harness != session.harness || agent.profile != session.profile_id);
    let harness = takeover
        .as_ref()
        .map_or(session.harness, |agent| agent.harness.clone());
    let slash_skills = local::chat::builtin_slash_skill_names(&project, &req.text);
    let text = req.text.trim().to_string();
    let annotations = req
        .annotations
        .into_iter()
        .filter(|annotation| !annotation.text.trim().is_empty())
        .collect::<Vec<_>>();
    if text.is_empty() && req.images.is_empty() && annotations.is_empty() {
        return Err(bad_request("text is required"));
    }
    let overrides = local::chat::TurnOverrides {
        clear_model: req.model == Some(None),
        model: req.model.flatten(),
        service_tier: req.service_tier,
        permission_mode: req.permission_mode,
        permission_revision: None,
        plan_mode: req.plan_mode,
        plan_revision: None,
        reasoning_level: req.reasoning_level,
    };
    let conflict_or = |error: anyhow::Error| {
        if local::chat::is_client_turn_conflict(&error) {
            ApiError(StatusCode::CONFLICT, error.to_string())
        } else {
            ApiError::from(error)
        }
    };
    let (response, capture_message) = if let Some(mut agent) = takeover {
        check_agent(&agent)?;
        local::chat::refuse_acp_switch(&store, &id, &agent.harness).map_err(bad_request)?;
        let catalog = harnesses_payload(&state.catalog, &HarnessQuery::default()).await;
        agent.model = local::harness::selected_model(
            &catalog,
            &agent.harness,
            agent.profile.as_deref(),
            agent.model.as_deref(),
        )
        .map_err(bad_request)?;
        let result = state
            .chat
            .take_over(
                &id,
                agent,
                text,
                overrides,
                req.images,
                annotations,
                req.client_turn_id,
                None,
                true,
            )
            .await
            .map_err(conflict_or)?;
        let capture = !result.existing;
        (turn(result)?, capture)
    } else if matches!(req.mode, Some(SendMode::Steer)) {
        let result = state
            .chat
            .steer_message(
                &id,
                text,
                overrides,
                req.images,
                annotations,
                req.client_turn_id,
                None,
            )
            .await
            .map_err(conflict_or)?;
        match result {
            Some(started) => {
                let capture = !started.existing;
                (turn(started)?, capture)
            }
            None => (
                Sent::Steered(Steered {
                    ok: true,
                    steered: true,
                }),
                true,
            ),
        }
    } else {
        let result = state
            .chat
            .send_message(
                &id,
                text,
                overrides,
                req.images,
                annotations,
                req.client_turn_id,
                None,
            )
            .await
            .map_err(conflict_or)?;
        let capture = !result.existing;
        (turn(result)?, capture)
    };
    if capture_message {
        crate::telemetry::capture_chat_message_sent(&harness);
        for skill in slash_skills {
            crate::telemetry::capture_skill_invoked(skill, "slash", Some(&harness));
        }
    }
    Ok(response)
}

pub(crate) struct Send;

impl Command for Send {
    const NAME: &'static str = "chats.send";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/chat/sessions/{id}/message";
    type Cx = Cx;
    type Path = String;
    type Input = ChatSend;
    type Output = Sent;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, req: ChatSend) -> Result<Sent, ApiError> {
        submit_chat_message(&cx, id, req, None).await
    }
}

pub(crate) struct TakeOver;

impl Command for TakeOver {
    const NAME: &'static str = "chats.takeOver";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/chat/sessions/{id}/takeover";
    type Cx = Cx;
    type Path = String;
    type Input = ChatTakeOver;
    type Output = Sent;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, req: ChatTakeOver) -> Result<Sent, ApiError> {
        submit_chat_message(&cx, id, req.message, Some(req.agent)).await
    }
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct MessageReply {
    #[schemars(with = "Value")]
    message: local::chat::WireMessage,
}

#[derive(Deserialize, JsonSchema)]
pub(crate) struct ShellCommand {
    command: String,
}

pub(crate) struct Shell;

impl Command for Shell {
    const NAME: &'static str = "chats.shell";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/chat/sessions/{id}/shell";
    type Cx = Cx;
    type Path = String;
    type Input = ShellCommand;
    type Output = MessageReply;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, req: ShellCommand) -> Result<MessageReply, ApiError> {
        let state = cx.app();
        reject_if_stopping(state)?;
        reject_if_moving(state)?;
        let command = req.command.trim().to_string();
        if command.is_empty() {
            return Err(bad_request("command is required"));
        }
        if state.chat.is_busy(&id).await {
            return Err(ApiError(StatusCode::CONFLICT, "session is busy".into()));
        }
        let session_id = id.clone();
        let root = tokio::task::spawn_blocking(move || {
            let store = Store::open()?;
            let session = store
                .get_chat_session(&session_id)?
                .ok_or_else(|| not_found("chat session"))?;
            let project = local::resolve::resolve_project(&store, &session.project_id)?;
            session_checkout_root(&store, &project, &session.id)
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

#[derive(Deserialize, JsonSchema)]
pub(crate) struct ChatProjectMove {
    name: String,
    path: String,
    project: Option<String>,
    scratch: Option<bool>,
    proposal: Option<String>,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct MovedChat {
    project: Project,
    pending: bool,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct PendingMove {
    pending: bool,
}

#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
pub(crate) enum ChatMoved {
    Moved(Box<MovedChat>),
    Pending(PendingMove),
}

pub(crate) struct Move;

impl Command for Move {
    const NAME: &'static str = "chats.move";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/chat/sessions/{id}/project";
    type Cx = Cx;
    type Path = String;
    type Input = ChatProjectMove;
    type Output = ChatMoved;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, req: ChatProjectMove) -> Result<ChatMoved, ApiError> {
        let state = cx.app();
        reject_if_moving(state)?;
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
            Some(project) => ChatMoved::Moved(Box::new(MovedChat {
                project: Project::of(&project),
                pending: false,
            })),
            None => ChatMoved::Pending(PendingMove { pending: true }),
        })
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CancelMoveQuery {
    requested_at: Option<i64>,
}

pub(crate) struct CancelMove;

impl Command for CancelMove {
    const NAME: &'static str = "chats.cancelMove";
    const METHOD: Method = Method::Delete;
    const PATH: &'static str = "/api/chat/sessions/{id}/project";
    type Cx = Cx;
    type Path = String;
    type Input = CancelMoveQuery;
    type Output = Acknowledged;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, q: CancelMoveQuery) -> Result<Acknowledged, ApiError> {
        if !cx.chat().cancel_project_move(&id, q.requested_at).await? {
            return Err(bad_request(
                "No move is waiting for this chat; it may have started or been replaced.",
            ));
        }
        Ok(OK)
    }
}

pub(crate) struct Compact;

impl Command for Compact {
    const NAME: &'static str = "chats.compact";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/chat/sessions/{id}/compact";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = MessageReply;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, (): ()) -> Result<MessageReply, ApiError> {
        let state = cx.app();
        reject_if_stopping(state)?;
        reject_if_moving(state)?;
        if state.chat.is_busy(&id).await {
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
            .compact_session(&id)
            .await
            .map_err(ApiError::from)?;
        Ok(MessageReply { message })
    }
}

pub(crate) struct Report;

impl Command for Report {
    const NAME: &'static str = "chats.report";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/chat/sessions/{id}/report";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = Value;
    type Error = ApiError;

    async fn handle(_: Cx, id: String, (): ()) -> Result<Value, ApiError> {
        blocking_api(move || {
            let store = Store::open()?;
            store
                .get_chat_session(&id)?
                .ok_or_else(|| not_found("chat session"))?;
            Ok(crate::engine::watch::report::report_json(&store, &id)?)
        })
        .await
    }
}

pub(crate) struct RefreshReport;

impl Command for RefreshReport {
    const NAME: &'static str = "chats.refreshReport";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/chat/sessions/{id}/report/refresh";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = Value;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, (): ()) -> Result<Value, ApiError> {
        let state = cx.app().clone();
        blocking_api(move || {
            let store = Store::open()?;
            let chat = store
                .get_chat_session(&id)?
                .ok_or_else(|| not_found("chat session"))?;
            crate::engine::watch::report::retry(&state.chat, &store, &chat)?
                .map_err(|why| ApiError(StatusCode::CONFLICT, why))
        })
        .await
    }
}

#[derive(Deserialize, JsonSchema)]
pub(crate) struct ReportRead {
    version: i64,
}

pub(crate) struct MarkReportRead;

impl Command for MarkReportRead {
    const NAME: &'static str = "chats.markReportRead";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/chat/sessions/{id}/report/read";
    type Cx = Cx;
    type Path = String;
    type Input = ReportRead;
    type Output = Value;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, req: ReportRead) -> Result<Value, ApiError> {
        let state = cx.app().clone();
        blocking_api(move || {
            let store = Store::open()?;
            store
                .get_chat_session(&id)?
                .ok_or_else(|| not_found("chat session"))?;
            crate::engine::watch::report::mark_read(&state.chat, &store, &id, req.version)?
                .map_err(|why| ApiError(StatusCode::CONFLICT, why))
        })
        .await
    }
}

#[derive(Deserialize, JsonSchema)]
pub(crate) struct ReportEnabled {
    enabled: bool,
}

pub(crate) struct SetReportEnabled;

impl Command for SetReportEnabled {
    const NAME: &'static str = "chats.setReportEnabled";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/chat/sessions/{id}/report/enabled";
    type Cx = Cx;
    type Path = String;
    type Input = ReportEnabled;
    type Output = Value;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, req: ReportEnabled) -> Result<Value, ApiError> {
        let state = cx.app().clone();
        blocking_api(move || {
            let store = Store::open()?;
            let chat = store
                .get_chat_session(&id)?
                .ok_or_else(|| not_found("chat session"))?;
            crate::engine::watch::report::set_enabled(&state.chat, &store, &chat, req.enabled)?
                .map_err(|why| ApiError(StatusCode::CONFLICT, why))
        })
        .await
    }
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct ReportModel {
    harness: String,
    profile: Option<String>,
    model: String,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct ReportModelList {
    models: Vec<ReportModel>,
}

pub(crate) struct ReportModels;

impl Command for ReportModels {
    const NAME: &'static str = "chats.reportModels";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/chat/sessions/{id}/report/models";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = ReportModelList;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, (): ()) -> Result<ReportModelList, ApiError> {
        let catalog = harnesses_payload(&cx.app().catalog, &HarnessQuery::default()).await;
        blocking_api(move || {
            let store = Store::open()?;
            store
                .get_chat_session(&id)?
                .ok_or_else(|| not_found("chat session"))?;
            let models = report_routes(&store, &catalog)?
                .into_iter()
                .map(|route| ReportModel {
                    harness: route.harness,
                    profile: route.profile,
                    model: route.model,
                })
                .collect();
            Ok(ReportModelList { models })
        })
        .await
    }
}

#[derive(Deserialize, JsonSchema)]
pub(crate) struct ReportModelPick {
    #[serde(default)]
    same: bool,
    harness: Option<String>,
    profile: Option<String>,
    model: Option<String>,
}

pub(crate) struct SetReportModel;

impl Command for SetReportModel {
    const NAME: &'static str = "chats.setReportModel";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/chat/sessions/{id}/report/model";
    type Cx = Cx;
    type Path = String;
    type Input = ReportModelPick;
    type Output = Value;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, req: ReportModelPick) -> Result<Value, ApiError> {
        let state = cx.app().clone();
        let pick = match (req.same, req.harness, req.model) {
            (true, None, None) => None,
            (false, Some(harness), Some(model)) => Some(crate::engine::watch::route_id(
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
        let catalog = harnesses_payload(&state.catalog, &HarnessQuery::default()).await;
        blocking_api(move || {
            let store = Store::open()?;
            let chat = store
                .get_chat_session(&id)?
                .ok_or_else(|| not_found("chat session"))?;
            let routes = report_routes(&store, &catalog)?;
            crate::engine::watch::check_pick(&chat, pick.as_deref(), &routes)
                .map_err(bad_request)?;
            store.set_chat_watch_route(&chat.id, pick.as_deref())?;
            crate::engine::watch::remember_routes(&catalog);
            Ok(crate::engine::watch::report::picked_model(
                &state.chat,
                &store,
                &chat.id,
            )?)
        })
        .await
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ActiveRun {
    session_id: String,
    #[schemars(with = "Value")]
    run: ApiRun,
    experiment_name: Option<String>,
}

pub(crate) struct ActiveRuns;

impl Command for ActiveRuns {
    const NAME: &'static str = "chats.activeRuns";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/chat/active-runs";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = Vec<ActiveRun>;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<Vec<ActiveRun>, ApiError> {
        let store = Store::open()?;
        let mut rows = Vec::new();
        for (session_id, run) in store.chat_active_runs()? {
            let experiment_name = store
                .get_local_experiment(&run.experiment_id)?
                .map(|experiment| experiment.display_name().to_string());
            rows.push(ActiveRun {
                session_id,
                run: ApiRun::new(&store, &run)?,
                experiment_name,
            });
        }
        Ok(rows)
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ShownRun {
    session_id: String,
    #[schemars(with = "Value")]
    run: ApiRun,
    experiment_name: Option<String>,
    experiment_slug: String,
    run_no: i64,
    run_count: i64,
    watch: Value,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ShownRunsWithFailures {
    runs: Vec<ShownRun>,
    failed_sessions: BTreeSet<String>,
}

#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
pub(crate) enum ShownRunList {
    WithFailures(ShownRunsWithFailures),
    Runs(Vec<ShownRun>),
}

#[derive(Default, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ShownRunsQuery {
    #[serde(default)]
    include_failures: bool,
}

pub(crate) fn shown_runs(store: &Store) -> Result<ShownRunsWithFailures> {
    let mut failed_sessions = BTreeSet::new();
    let mut rows = store
        .chat_shown_runs()?
        .into_iter()
        .filter_map(|item| {
            let run = match ApiRun::new(store, &item.run) {
                Ok(run) => run,
                Err(error) => {
                    eprintln!(
                        "orx up: could not show run {} above the composer: {error:#}",
                        item.run.id
                    );
                    failed_sessions.insert(item.session_id);
                    return None;
                }
            };
            Some(ShownRun {
                session_id: item.session_id,
                run,
                experiment_name: item.experiment_name,
                experiment_slug: item.experiment_slug,
                run_no: item.run_no,
                run_count: item.run_count,
                watch: Value::Null,
            })
        })
        .collect::<Vec<_>>();
    let mut watched = HashMap::new();
    for row in &mut rows {
        let chat = row.session_id.clone();
        if !watched.contains_key(&chat) {
            let watch = crate::engine::watch::chat_summary(store, &chat).unwrap_or_else(|error| {
                eprintln!("orx up: could not read chat {chat}'s watcher summary: {error:#}");
                Value::Null
            });
            watched.insert(chat.clone(), watch);
        }
        row.watch = watched[&chat].clone();
    }
    Ok(ShownRunsWithFailures {
        runs: rows,
        failed_sessions,
    })
}

pub(crate) struct ShownRuns;

impl Command for ShownRuns {
    const NAME: &'static str = "chats.shownRuns";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/chat/shown-runs";
    type Cx = Cx;
    type Path = ();
    type Input = ShownRunsQuery;
    type Output = ShownRunList;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), query: ShownRunsQuery) -> Result<ShownRunList, ApiError> {
        blocking_api(move || {
            let projection = shown_runs(&Store::open()?)?;
            Ok(if query.include_failures {
                ShownRunList::WithFailures(projection)
            } else {
                ShownRunList::Runs(projection.runs)
            })
        })
        .await
    }
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct Dismissed {
    dismissed: bool,
}

pub(crate) struct DismissShownRun;

impl Command for DismissShownRun {
    const NAME: &'static str = "chats.dismissShownRun";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/chat/sessions/{id}/shown-runs/{run_id}/dismiss";
    type Cx = Cx;
    type Path = (String, String);
    type Input = ();
    type Output = Dismissed;
    type Error = ApiError;

    async fn handle(
        _: Cx,
        (session_id, run_id): (String, String),
        (): (),
    ) -> Result<Dismissed, ApiError> {
        blocking_api(move || {
            let store = Store::open()?;
            if store.get_chat_session(&session_id)?.is_none() {
                return Err(not_found("chat"));
            }
            local::resolve::resolve_run(&store, &run_id)?;
            match store.dismiss_chat_run(&session_id, &run_id)? {
                crate::store::RunDismissal::Dismissed => Ok(Dismissed { dismissed: true }),
                crate::store::RunDismissal::NotAssociated => Err(not_found("run in this chat")),
                crate::store::RunDismissal::Refused(reason) => {
                    Err(ApiError(StatusCode::CONFLICT, reason.into()))
                }
            }
        })
        .await
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NativeChat {
    harness: String,
    native_id: String,
    title: Option<String>,
    cwd: Option<String>,
    updated_at: i64,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct NativeChats {
    chats: Vec<NativeChat>,
}

pub(crate) struct NativeList;

impl Command for NativeList {
    const NAME: &'static str = "chats.nativeList";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/chat/native-sessions";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = NativeChats;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<NativeChats, ApiError> {
        let chats = tokio::task::spawn_blocking(|| {
            let owned = Store::open()?.native_ids_outside(&[])?;
            Ok::<_, crate::error::Error>(local::native_chats::list(
                &owned,
                local::native_chats::LISTING_LIMIT,
            ))
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("native chat scan failed: {e}")))??;
        Ok(NativeChats {
            chats: chats
                .into_iter()
                .map(|chat| NativeChat {
                    harness: chat.harness.to_string(),
                    native_id: chat.native_id,
                    title: chat.title,
                    cwd: chat.cwd,
                    updated_at: chat.updated_at,
                })
                .collect(),
        })
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NativeImportRequest {
    project_id: String,
    harness: String,
    native_id: String,
    title: Option<String>,
}

pub(crate) struct NativeImport;

impl Command for NativeImport {
    const NAME: &'static str = "chats.nativeImport";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/chat/native-sessions/import";
    type Cx = Cx;
    type Path = ();
    type Input = NativeImportRequest;
    type Output = SessionReply;
    type Error = ApiError;

    async fn handle(cx: Cx, (): (), req: NativeImportRequest) -> Result<SessionReply, ApiError> {
        let state = cx.app();
        reject_if_moving(state)?;
        if !local::native_chats::is_importable(&req.harness) {
            return Err(bad_request("that agent's chats cannot be adopted"));
        }
        let catalog = harnesses_payload(&state.catalog, &HarnessQuery::default()).await;
        let native_model =
            local::native_chats::selection_model(&catalog, &req.harness, None, &req.native_id)?;
        let model =
            local::harness::selected_model(&catalog, &req.harness, None, native_model.as_deref())
                .map_err(bad_request)?;
        let _admission = state.admit_project(&req.project_id)?;
        let session = tokio::task::spawn_blocking(move || {
            local::chat::import_native_chat(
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

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RecoverRequest {
    action: String,
    #[serde(default, deserialize_with = "present_nullable_string")]
    model: Option<Option<String>>,
    #[serde(default, deserialize_with = "present_nullable_string")]
    service_tier: Option<Option<String>>,
    #[serde(default, deserialize_with = "present_nullable_string")]
    permission_mode: Option<Option<String>>,
    plan_mode: Option<bool>,
    #[serde(default, deserialize_with = "present_nullable_string")]
    reasoning_level: Option<Option<String>>,
}

pub(crate) struct RecoverTurn;

impl Command for RecoverTurn {
    const NAME: &'static str = "chats.recoverTurn";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/chat/sessions/{id}/turns/{turnId}/recover";
    type Cx = Cx;
    type Path = (String, String);
    type Input = RecoverRequest;
    type Output = TurnReply;
    type Error = ApiError;

    async fn handle(
        cx: Cx,
        (id, turn_id): (String, String),
        req: RecoverRequest,
    ) -> Result<TurnReply, ApiError> {
        let state = cx.app();
        reject_if_stopping(state)?;
        reject_if_moving(state)?;
        let latest = Store::open()
            .and_then(|store| store.latest_chat_turn(&id))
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
                local::chat::RecoveryOverrides {
                    model: req.model,
                    service_tier: req.service_tier,
                    permission_mode: req.permission_mode,
                    plan_mode: req.plan_mode,
                    reasoning_level: req.reasoning_level,
                },
            )
            .await
            .map_err(|error| ApiError(StatusCode::CONFLICT, error.to_string()))?;
        Ok(TurnReply {
            ok: true,
            turn: serde_json::to_value(result).map_err(crate::error::Error::from)?,
        })
    }
}

#[derive(Deserialize, JsonSchema)]
pub(crate) struct SideChat {
    #[schemars(with = "Option<Value>")]
    agent: Option<StoredAgentSelection>,
}

pub(crate) struct Side;

impl Command for Side {
    const NAME: &'static str = "chats.side";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/chat/sessions/{id}/side";
    type Cx = Cx;
    type Path = String;
    type Input = SideChat;
    type Output = SessionReply;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, req: SideChat) -> Result<SessionReply, ApiError> {
        let state = cx.app();
        reject_if_moving(state)?;
        if let Some(agent) = &req.agent {
            check_agent(agent)?;
        }
        let parent = Store::open()?
            .get_chat_session(&id)?
            .ok_or_else(|| not_found("chat session"))?;
        if parent.side_parent_session_id.is_some() {
            return Err(bad_request("a side chat cannot open its own side chat"));
        }
        let _admission = state.admit_project(&parent.project_id)?;
        harnesses_payload(&state.catalog, &HarnessQuery::default()).await;
        let session = state
            .chat
            .open_side_chat(&parent, req.agent)
            .await
            .map_err(|error| {
                if error.is::<local::harness::ModelSelectionError>() {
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

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ForkRequest {
    message_id: String,
    text: Option<String>,
}

pub(crate) struct Fork;

impl Command for Fork {
    const NAME: &'static str = "chats.fork";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/chat/sessions/{id}/fork";
    type Cx = Cx;
    type Path = String;
    type Input = ForkRequest;
    type Output = Acknowledged;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, req: ForkRequest) -> Result<Acknowledged, ApiError> {
        let state = cx.app();
        reject_if_stopping(state)?;
        reject_if_moving(state)?;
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
            let project = local::resolve::resolve_project(&store, &session.project_id)?;
            let skills = local::chat::builtin_slash_skill_names(&project, text);
            Some((session.harness, skills))
        } else {
            None
        };
        let kind = edit_text
            .map(local::chat::ForkKind::Edit)
            .unwrap_or(local::chat::ForkKind::Retry);
        let started = state
            .chat
            .fork_turn(&id, &req.message_id, kind)
            .await
            .map_err(bad_request)?;
        if started {
            if let Some((harness, skills)) = invocation {
                crate::telemetry::capture_chat_message_sent(&harness);
                for skill in skills {
                    crate::telemetry::capture_skill_invoked(skill, "slash", Some(&harness));
                }
            }
        }
        Ok(OK)
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BranchPick {
    leaf_id: String,
}

pub(crate) struct Branch;

impl Command for Branch {
    const NAME: &'static str = "chats.branch";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/chat/sessions/{id}/branch";
    type Cx = Cx;
    type Path = String;
    type Input = BranchPick;
    type Output = Acknowledged;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, req: BranchPick) -> Result<Acknowledged, ApiError> {
        reject_if_moving(cx.app())?;
        cx.chat()
            .select_branch(&id, &req.leaf_id)
            .await
            .map_err(bad_request)?;
        Ok(OK)
    }
}

pub(crate) struct Interrupt;

impl Command for Interrupt {
    const NAME: &'static str = "chats.interrupt";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/chat/sessions/{id}/interrupt";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = Acknowledged;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, (): ()) -> Result<Acknowledged, ApiError> {
        cx.chat().interrupt_by_user(&id).await?;
        Ok(OK)
    }
}

#[derive(Deserialize, JsonSchema)]
pub(crate) struct LimitTimerState {
    stopped: bool,
}

pub(crate) struct LimitTimer;

impl Command for LimitTimer {
    const NAME: &'static str = "chats.limitTimer";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/chat/sessions/{id}/limit-timer";
    type Cx = Cx;
    type Path = String;
    type Input = LimitTimerState;
    type Output = Acknowledged;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, req: LimitTimerState) -> Result<Acknowledged, ApiError> {
        reject_if_stopping(cx.app())?;
        Store::open()?
            .get_chat_session(&id)?
            .ok_or_else(|| not_found("chat session"))?;
        cx.chat().set_limit_timer(&id, req.stopped).await?;
        Ok(OK)
    }
}

pub(crate) struct StopAndArchive;

impl Command for StopAndArchive {
    const NAME: &'static str = "chats.stopAndArchive";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/chat/sessions/{id}/stop-and-archive";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = Value;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, (): ()) -> Result<Value, ApiError> {
        let state = cx.app();
        reject_if_moving(state)?;
        let chat = state.chat.clone();
        let swarm_coordinator = state.swarm_coordinator.clone();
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
            chat.interrupt(&id).await?;
            let mut guard = local::chat::TurnGuard::claim(&chat, &id, None)
                .await
                .ok_or_else(|| {
                    ApiError(
                        StatusCode::CONFLICT,
                        "The chat took on another turn. Try marking it done again.".into(),
                    )
                })?;
            chat.claude.interrupt_session(&id).await;
            chat.stop_delegates(&id).await?;

            let mut cancel_sessions = HashSet::from([id.clone()]);
            if let Some(swarm) = store.get_swarm_by_session(&id)? {
                if matches!(swarm.status.as_str(), "running" | "paused") {
                    local::swarm::control_swarm(
                        &chat,
                        &swarm_coordinator,
                        &swarm.id,
                        "stop",
                        Some(crate::local::swarm::ARCHIVED_REASON),
                        &local::swarm::SwarmLimitChange::default(),
                    )
                    .await
                    .map_err(|error| anyhow!("Could not stop swarm {}: {error}", swarm.id))?;
                }
                let fresh_swarm = store.get_swarm(&swarm.id)?.unwrap_or(swarm);
                for member in store.list_swarm_members(&fresh_swarm.id)? {
                    cancel_sessions.insert(member.session_id);
                }
                if let Some(companion_id) = fresh_swarm.companion_session_id.as_deref() {
                    cancel_sessions.insert(companion_id.to_string());
                    if companion_id != id {
                        let _ = chat.interrupt(companion_id).await;
                    }
                }
            }

            let reason = format!("Cancel requested by marking chat {id} done in the dashboard.");
            for (session, run) in store.chat_active_runs()? {
                if cancel_sessions.contains(&session)
                    && run.chat_session_id.as_deref() == Some(session.as_str())
                {
                    api_v2::cancel_run(
                        &run,
                        &reason,
                        Some(&crate::store::StopContext::by(crate::store::StopBy::User)),
                    )
                    .await
                    .map_err(|error| {
                        anyhow!("Could not stop experiment run {}: {error}", run.id)
                    })?;
                    store.dismiss_run_notices(&run.id, &session, now_ms())?;
                }
            }
            store.set_chat_session_archived(&id, true)?;
            guard.release().await;
            let session = chat
                .emit_session(store.get_chat_session(&id)?)
                .await
                .ok_or_else(|| not_found("chat session"))?;
            Ok(chat.session_json(&session, chat.is_busy(&id).await).await)
        })
        .await
        .map_err(|error| anyhow!("Could not finish marking the chat done: {error}"))?
    }
}

pub(crate) struct StopBackground;

impl Command for StopBackground {
    const NAME: &'static str = "chats.stopBackground";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/chat/sessions/{id}/background/{task}/stop";
    type Cx = Cx;
    type Path = (String, String);
    type Input = ();
    type Output = Acknowledged;
    type Error = ApiError;

    async fn handle(
        cx: Cx,
        (id, task): (String, String),
        (): (),
    ) -> Result<Acknowledged, ApiError> {
        reject_if_moving(cx.app())?;
        if !cx.chat().stop_background(&id, &task).await? {
            return Err(ApiError(
                StatusCode::NOT_FOUND,
                "That background task has already finished.".into(),
            ));
        }
        Ok(OK)
    }
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct QueueRemoved {
    ok: bool,
    removed: bool,
}

pub(crate) struct CancelQueued;

impl Command for CancelQueued {
    const NAME: &'static str = "chats.cancelQueued";
    const METHOD: Method = Method::Delete;
    const PATH: &'static str = "/api/chat/sessions/{id}/queue/{itemId}";
    type Cx = Cx;
    type Path = (String, String);
    type Input = ();
    type Output = QueueRemoved;
    type Error = ApiError;

    async fn handle(
        cx: Cx,
        (id, item_id): (String, String),
        (): (),
    ) -> Result<QueueRemoved, ApiError> {
        let removed = cx.chat().cancel_queued(&id, &item_id)?;
        Ok(QueueRemoved { ok: true, removed })
    }
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct QueueRetried {
    ok: bool,
    retried: bool,
}

pub(crate) struct RetryQueued;

impl Command for RetryQueued {
    const NAME: &'static str = "chats.retryQueued";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/chat/sessions/{id}/queue/{itemId}";
    type Cx = Cx;
    type Path = (String, String);
    type Input = ();
    type Output = QueueRetried;
    type Error = ApiError;

    async fn handle(
        cx: Cx,
        (id, item_id): (String, String),
        (): (),
    ) -> Result<QueueRetried, ApiError> {
        reject_if_stopping(cx.app())?;
        reject_if_moving(cx.app())?;
        let retried = cx.chat().retry_queued(&id, &item_id)?;
        if !retried {
            return Err(ApiError(
                StatusCode::CONFLICT,
                "queued message is no longer available for retry".into(),
            ));
        }
        Ok(QueueRetried { ok: true, retried })
    }
}

pub(crate) struct SteerQueued;

impl Command for SteerQueued {
    const NAME: &'static str = "chats.steerQueued";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/chat/sessions/{id}/queue/{itemId}/steer";
    type Cx = Cx;
    type Path = (String, String);
    type Input = ();
    type Output = Steered;
    type Error = ApiError;

    async fn handle(
        cx: Cx,
        (id, item_id): (String, String),
        (): (),
    ) -> Result<Steered, ApiError> {
        reject_if_stopping(cx.app())?;
        reject_if_moving(cx.app())?;
        match cx.chat().steer_queued(&id, &item_id).await? {
            local::chat::SteerQueuedOutcome::Steered => Ok(Steered {
                ok: true,
                steered: true,
            }),
            local::chat::SteerQueuedOutcome::Conflict(reason) => {
                Err(ApiError(StatusCode::CONFLICT, reason.into()))
            }
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PromptResponse {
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
    #[schemars(with = "Vec<Value>")]
    annotations: Vec<local::chat::TextAnnotation>,
    #[serde(default)]
    #[schemars(with = "Vec<Value>")]
    env: Vec<local::chat::env_request::EnvAnswer>,
}

pub(crate) struct Respond;

impl Command for Respond {
    const NAME: &'static str = "chats.respond";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/chat/sessions/{id}/respond";
    type Cx = Cx;
    type Path = String;
    type Input = PromptResponse;
    type Output = Acknowledged;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, req: PromptResponse) -> Result<Acknowledged, ApiError> {
        reject_if_stopping(cx.app())?;
        cx.chat()
            .respond(local::chat::PromptAnswer {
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

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChatLitSourceSettings {
    #[schemars(with = "Option<Vec<crate::LitSource>>")]
    disabled_lit_sources: Option<Vec<String>>,
}

pub(crate) struct LitSources;

impl Command for LitSources {
    const NAME: &'static str = "chats.litSources";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/chat/sessions/{id}/lit-sources";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = ChatLitSourceSettings;
    type Error = ApiError;

    async fn handle(_: Cx, id: String, (): ()) -> Result<ChatLitSourceSettings, ApiError> {
        let store = Store::open()?;
        store
            .get_chat_session(&id)?
            .ok_or_else(|| not_found("chat"))?;
        Ok(ChatLitSourceSettings {
            disabled_lit_sources: store.chat_lit_sources(&id)?,
        })
    }
}

pub(crate) struct SetLitSources;

impl Command for SetLitSources {
    const NAME: &'static str = "chats.setLitSources";
    const METHOD: Method = Method::Put;
    const PATH: &'static str = "/api/chat/sessions/{id}/lit-sources";
    type Cx = Cx;
    type Path = String;
    type Input = ChatLitSourceSettings;
    type Output = ChatLitSourceSettings;
    type Error = ApiError;

    async fn handle(
        _: Cx,
        id: String,
        req: ChatLitSourceSettings,
    ) -> Result<ChatLitSourceSettings, ApiError> {
        let disabled = req
            .disabled_lit_sources
            .map(project_settings::lit_sources)
            .transpose()
            .map_err(bad_request)?;
        if !Store::open()?.set_chat_lit_sources(&id, disabled.as_deref())? {
            return Err(not_found("chat"));
        }
        Ok(ChatLitSourceSettings {
            disabled_lit_sources: disabled,
        })
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub(crate) struct MilestoneNote {
    pub(crate) note: String,
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub(crate) struct MilestoneAnswer {
    pub(crate) noted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) why: Option<String>,
}

pub(crate) struct Milestone;

impl Command for Milestone {
    const NAME: &'static str = "chats.milestone";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/chat/sessions/{id}/milestone";
    const BODY_LIMIT: Option<usize> = Some(ENGINE_BODY_LIMIT);
    type Cx = Cx;
    type Path = String;
    type Input = MilestoneNote;
    type Output = MilestoneAnswer;
    type Error = ApiError;

    async fn handle(_: Cx, id: String, request: MilestoneNote) -> Result<MilestoneAnswer, ApiError> {
        use crate::engine::watch::report;
        let note = request
            .note
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if note.is_empty() || note.chars().count() > report::MAX_NOTE {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                format!(
                    "Say what changed in at most {} characters: `orx milestone \"<what changed>\"`.",
                    report::MAX_NOTE
                ),
            ));
        }
        let store = Store::open()?;
        // Not 404, which `orx milestone` reads as an `orx up` older than this route.
        let chat = store.get_chat_session(&id)?.ok_or_else(|| {
            ApiError(
                StatusCode::GONE,
                format!("Chat {id} no longer exists, so it has no status report."),
            )
        })?;
        Ok(match report::milestone(&store, &chat, &note)? {
            report::Milestone::Noted => MilestoneAnswer {
                noted: true,
                why: None,
            },
            report::Milestone::Skipped(why) => MilestoneAnswer {
                noted: false,
                why: Some(why),
            },
        })
    }
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct NoSwarm {
    swarm: Option<Value>,
}

#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
pub(crate) enum MaybeSwarm {
    Swarm(Value),
    None(NoSwarm),
}

pub(crate) struct SessionSwarm;

impl Command for SessionSwarm {
    const NAME: &'static str = "chats.swarm";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/chat/sessions/{id}/swarm";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = MaybeSwarm;
    type Error = ApiError;

    async fn handle(cx: Cx, session_id: String, (): ()) -> Result<MaybeSwarm, ApiError> {
        let store = Store::open()?;
        let Some(swarm) = store.get_swarm_by_session(&session_id)? else {
            return Ok(MaybeSwarm::None(NoSwarm { swarm: None }));
        };
        Ok(MaybeSwarm::Swarm(
            swarm::build_swarm_detail(cx.app(), &swarm).await?,
        ))
    }
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct SwarmList {
    #[schemars(with = "Vec<Value>")]
    swarms: Vec<crate::store::StoredSwarm>,
}

pub(crate) struct ProjectSwarms;

impl Command for ProjectSwarms {
    const NAME: &'static str = "swarms.list";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/projects/{id}/swarms";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = SwarmList;
    type Error = ApiError;

    async fn handle(_: Cx, project_id: String, (): ()) -> Result<SwarmList, ApiError> {
        let store = Store::open()?;
        let swarms = store.list_project_swarms(&project_id)?;
        Ok(SwarmList { swarms })
    }
}

pub(crate) struct CreateSwarm;

impl Command for CreateSwarm {
    const NAME: &'static str = "swarms.create";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/projects/{id}/swarms";
    type Cx = Cx;
    type Path = String;
    type Input = swarm::CreateSwarmBody;
    type Output = Value;
    type Error = ApiError;

    async fn handle(
        cx: Cx,
        project_id: String,
        body: swarm::CreateSwarmBody,
    ) -> Result<Value, ApiError> {
        swarm::create_swarm(cx.app(), project_id, body).await
    }
}

pub(crate) struct GetSwarm;

impl Command for GetSwarm {
    const NAME: &'static str = "swarms.get";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/swarms/{id}";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = Value;
    type Error = ApiError;

    async fn handle(cx: Cx, swarm_id: String, (): ()) -> Result<Value, ApiError> {
        let store = Store::open()?;
        let Some(swarm) = store.get_swarm(&swarm_id)? else {
            return Err(not_found("swarm"));
        };
        Ok(swarm::build_swarm_detail(cx.app(), &swarm).await?)
    }
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct SwarmPostReply {
    #[schemars(with = "Value")]
    post: crate::store::StoredSwarmPost,
}

pub(crate) struct PostToSwarm;

impl Command for PostToSwarm {
    const NAME: &'static str = "swarms.post";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/swarms/{id}/posts";
    type Cx = Cx;
    type Path = String;
    type Input = swarm::CreatePostBody;
    type Output = SwarmPostReply;
    type Error = ApiError;

    async fn handle(
        cx: Cx,
        swarm_id: String,
        body: swarm::CreatePostBody,
    ) -> Result<SwarmPostReply, ApiError> {
        let state = cx.app();
        reject_if_moving(state)?;
        let post = local::swarm::post_as_user(
            &state.chat,
            &state.swarm_coordinator,
            &swarm_id,
            &body.body,
            body.reply_to,
        )
        .await
        .map_err(|err| ApiError(StatusCode::BAD_REQUEST, err.to_string()))?;
        Ok(SwarmPostReply { post })
    }
}

pub(crate) struct MarkSwarmRead;

impl Command for MarkSwarmRead {
    const NAME: &'static str = "swarms.markRead";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/swarms/{id}/read";
    type Cx = Cx;
    type Path = String;
    type Input = swarm::MarkReadBody;
    type Output = Acknowledged;
    type Error = ApiError;

    async fn handle(
        cx: Cx,
        swarm_id: String,
        body: swarm::MarkReadBody,
    ) -> Result<Acknowledged, ApiError> {
        let store = Store::open()?;
        let Some(swarm) = store.get_swarm(&swarm_id)? else {
            return Err(not_found("swarm"));
        };
        store.mark_swarm_user_read(&swarm_id, body.post_id)?;
        local::swarm::emit_swarm_updated(cx.chat(), &swarm);
        Ok(OK)
    }
}

pub(crate) struct ControlSwarm;

impl Command for ControlSwarm {
    const NAME: &'static str = "swarms.control";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/swarms/{id}/control";
    type Cx = Cx;
    type Path = String;
    type Input = swarm::ControlSwarmBody;
    type Output = Value;
    type Error = ApiError;

    async fn handle(
        cx: Cx,
        swarm_id: String,
        body: swarm::ControlSwarmBody,
    ) -> Result<Value, ApiError> {
        swarm::control_swarm(cx.app(), swarm_id, body).await
    }
}

pub(crate) struct SwitchSwarmMemberAgent;

impl Command for SwitchSwarmMemberAgent {
    const NAME: &'static str = "swarms.switchMemberAgent";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/swarms/{id}/members/{member_id}/agent";
    type Cx = Cx;
    type Path = (String, String);
    type Input = swarm::SwitchMemberAgentBody;
    type Output = Value;
    type Error = ApiError;

    async fn handle(
        cx: Cx,
        (swarm_id, member_id): (String, String),
        body: swarm::SwitchMemberAgentBody,
    ) -> Result<Value, ApiError> {
        swarm::switch_member_agent(cx.app(), swarm_id, member_id, body).await
    }
}

pub(crate) struct SwarmCheckin;

impl Command for SwarmCheckin {
    const NAME: &'static str = "swarms.checkin";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/swarms/{id}/checkin";
    type Cx = Cx;
    type Path = String;
    type Input = swarm::CheckinControlBody;
    type Output = Value;
    type Error = ApiError;

    async fn handle(
        cx: Cx,
        swarm_id: String,
        body: swarm::CheckinControlBody,
    ) -> Result<Value, ApiError> {
        swarm::control_swarm_checkin(cx.app(), swarm_id, body).await
    }
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct SwarmQuestionReply {
    #[schemars(with = "Value")]
    question: crate::store::StoredSwarmQuestion,
}

pub(crate) struct AnswerSwarmQuestion;

impl Command for AnswerSwarmQuestion {
    const NAME: &'static str = "swarms.answerQuestion";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/swarms/{id}/questions/{question_id}/answer";
    type Cx = Cx;
    type Path = (String, String);
    type Input = swarm::AnswerQuestionBody;
    type Output = SwarmQuestionReply;
    type Error = ApiError;

    async fn handle(
        cx: Cx,
        (swarm_id, question_id): (String, String),
        body: swarm::AnswerQuestionBody,
    ) -> Result<SwarmQuestionReply, ApiError> {
        Ok(SwarmQuestionReply {
            question: swarm::answer_swarm_question(cx.app(), swarm_id, question_id, body).await?,
        })
    }
}
