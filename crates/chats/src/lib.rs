mod attachments;
pub mod commands;
pub mod db;
mod delegation;
mod env_request;
mod events;
mod forks;
mod handoff;
mod instructions;
mod news;
mod observer;
mod playbook;
mod project_move;
mod queue;
mod report;
mod run_notices;
mod settings;
mod shell;
mod starter;
mod swarm;
mod switch;
mod usage_hold;
mod view;

pub mod wire {
    pub use crate::attachments::{
        attachment_path, attachments_dir, is_attachment_name, prepare_upload,
        stays_in_attachments_dir, UploadedAttachment,
    };
    pub use crate::queue::legacy_opening_message;
    pub use crate::report::{after_turn as report_after_launch, ReportView};
    pub use crate::view::{Background, ChatSessionView, DelegateLink, PendingProject, QueuedItem};
    pub use crate::SendMessageResult;

    pub fn shared_transcript(
        messages: &[turns::db::StoredChatMessage],
        leaf: Option<&str>,
    ) -> String {
        crate::handoff::snapshot(
            crate::forks::active_path(messages, leaf),
            crate::handoff::budget(None),
        )
    }
}

pub mod text {
    pub use crate::instructions::{
        path as instructions_path, read as read_instructions, write as write_instructions,
        Snapshot as InstructionsSnapshot,
    };
    pub use crate::playbook::{playbook_md, ProjectState, CHAT_FORMAT};
    pub use crate::starter::{
        prewarm as prewarm_starter, prompts as starter_prompts, warm as warm_starter, Starter,
        StarterPrompt, SYSTEM_PROMPT as STARTER_SYSTEM_PROMPT,
    };
}

pub use usage_hold::LimitChange;
use view::{Background, ChatSessionView, DelegateLink, PendingProject, QueuedItem};

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest as _, Sha256};
use tokio::sync::{watch, Mutex};

use crate::attachments::{
    is_picture_ext, resolve_attachments, without_attachment_tokens, AttachmentRef, SavedAttachment,
};
use crate::db::ChatsDb;
use crate::handoff::rebase_prepared_attachment_paths;
use crate::queue::{
    new_queued_id, send_live_steer, PendingClientTurn, PendingClientTurnGuard, QueuedMessage,
};
use crate::settings::{resolve_permission_change, resolve_plan_change, stamp_turn_revisions};
use crate::shell::{pending_shell_exchanges, shell_context};
use agents::contract::{DeliveryState, EndReason};
use agents::transcript::with_selected_chat_context;
use agents::transcript::{
    OrxDisplay, OrxKind, OrxSource, PromptAnswer, SteerAttachment, SteerMessage, TextAnnotation,
    WireMessage, WirePart, ORX_MESSAGE_PREFIX,
};
use agents::ResumeAction;
use runs::db::RunsDb;
use store::{LocalProject, Store, StoredChatSession};
use system::error::{anyhow, Result};
use system::now_ms;
use turns::db::TurnsDb;
use turns::db::{ChatTurnAdmission, StoredChatMessage, StoredChatTurn, StoredQueuedChatMessage};
use turns::interrupt_background;
use turns::transcript::cleanup_session_transcript_artifacts;
use turns::transcript::{
    ensure_annotation_answer_display, first_unresolved_permission_id, unresolved_prompt,
};
use turns::Stop;
use turns::TurnOverrides;
use turns::{session_harness, transcript::stored_to_wire};
use turns::{Occupied, Reservation, Reserve};
use turns::{TurnEvent, Turns};

const IMPORTED_TOOL: &str = "imported";

fn imported_rows(
    session_id: &str,
    native_id: &str,
    messages: Vec<agents::native_chats::NativeMessage>,
) -> Result<Vec<StoredChatMessage>> {
    let mut rows: Vec<StoredChatMessage> = Vec::with_capacity(messages.len() + 1);
    let mut parent_id = None;
    for message in messages {
        let id = format!("msg_{}", uuid::Uuid::new_v4());
        rows.push(StoredChatMessage {
            session_id: session_id.to_string(),
            role: message.role.to_string(),
            parts_json: serde_json::to_value(&[WirePart::text(
                format!("{id}-text"),
                message.text,
            )])?,
            created_at: message.created_at,
            completed_at: Some(message.created_at),
            parent_id: parent_id.replace(id.clone()),
            base_native_session_id: Some(native_id.to_string()),
            result_native_session_id: None,
            result_native_message_id: None,
            native_harness: None,
            id,
        });
    }
    rows.push(StoredChatMessage {
        id: format!("msg_{}", uuid::Uuid::new_v4()),
        session_id: session_id.to_string(),
        role: "assistant".into(),
        parts_json: serde_json::to_value(&[WirePart::tool(
            IMPORTED_TOOL,
            IMPORTED_TOOL,
            "completed",
            None,
        )])?,
        created_at: now_ms(),
        completed_at: Some(now_ms()),
        parent_id,
        base_native_session_id: Some(native_id.to_string()),
        result_native_session_id: Some(native_id.to_string()),
        result_native_message_id: None,
        native_harness: None,
    });
    Ok(rows)
}

pub(crate) fn import_native_chat(
    store: &Store,
    project_id: &str,
    harness: &str,
    native_id: &str,
    title: Option<String>,
    model: Option<String>,
) -> Result<StoredChatSession> {
    if let Some(existing) = ChatsDb(store).chat_session_for_native_id(native_id)? {
        return Ok(existing);
    }
    let project = store
        .get_local_project(project_id)?
        .ok_or_else(|| anyhow!("project is gone"))?;
    let messages = agents::native_chats::transcript(harness, native_id)?;
    let title = title
        .map(|title| title.trim().to_string())
        .filter(|title| !title.is_empty());
    let session = StoredChatSession {
        profile_id: None,
        id: format!("chat_{}", uuid::Uuid::new_v4()),
        project_id: project.id,
        harness: harness.to_string(),
        native_session_id: Some(native_id.to_string()),
        native_fork_at: None,
        title_source: title.is_some().then(|| "user".to_string()),
        title,
        model,
        service_tier: None,
        permission_mode: None,
        plan_mode: false,
        plan_reset_pending: false,
        reasoning_level: None,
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
    let rows = imported_rows(&session.id, native_id, messages)?;
    let leaf = rows
        .last()
        .map(|row| row.id.clone())
        .ok_or_else(|| anyhow!("that chat has nothing to adopt"))?;

    // One immediate transaction: a half-written import owns the native id,
    // which would hide the chat from the picker with no way to adopt it again,
    // and the ownership check above has to hold until the row is in.
    let tx = store.begin_immediate()?;
    if let Some(existing) = ChatsDb(store).chat_session_for_native_id(native_id)? {
        return Ok(existing);
    }
    ChatsDb(store).create_chat_session(&session)?;
    for row in &rows {
        TurnsDb(store).upsert_chat_message(row)?;
    }
    TurnsDb(store).set_chat_session_active_leaf(&session.id, Some(&leaf))?;
    tx.commit()?;
    store
        .get_chat_session(&session.id)?
        .ok_or_else(|| anyhow!("chat session is gone"))
}

pub(crate) fn session_json(s: &StoredChatSession, busy: bool) -> ChatSessionView {
    session_json_with(Store::open().ok().as_ref(), s, busy)
}

pub(crate) fn session_json_with(
    store: Option<&Store>,
    s: &StoredChatSession,
    busy: bool,
) -> ChatSessionView {
    let delegate = store.and_then(|store| {
        delegation::session_links(store, s).unwrap_or_else(|error| {
            eprintln!("orx up: delegate of {}: {error}", s.id);
            None
        })
    });
    let native = store.and_then(|store| native_harness(store, s).ok().flatten());
    let pending_handoff = native.is_some()
        && store
            .and_then(|store| handoff::position_for(store, s).ok())
            .is_some_and(|position| position.switched);
    let native = native.as_ref();
    let native_configuration = native
        .filter(|_| !pending_handoff)
        .map(|(_, configuration)| configuration);
    let native_options = native
        .filter(|_| !pending_handoff)
        .and_then(|(agent, configuration)| Some(agent.native_config()?.options(configuration)));
    let context_usage = s.context_usage_json.clone();
    let native_model = native_options
        .as_ref()
        .and_then(|options| options.model.as_deref());
    let native_models = native_options
        .as_ref()
        .map(|options| {
            let mut models = json!(options.models);
            agents::models::routes::name_models(&s.harness, &mut models);
            models
        })
        .filter(|models| models.as_array().is_some_and(|models| !models.is_empty()));
    let pending_project = store
        .and_then(|store| store.chat_project_move(&s.id).ok().flatten())
        .map(|waiting| PendingProject {
            name: waiting.name,
            path: waiting.path,
            proposal: waiting.proposal,
            requested_at: waiting.requested_at,
        });
    let swarm_id = store.and_then(|store| {
        ChatsDb(store)
            .swarm_id_of_session(&s.id)
            .unwrap_or_else(|error| {
                eprintln!("orx up: swarm of {}: {error}", s.id);
                None
            })
    });
    let limit_timer_stopped = store.and_then(|store| {
        ChatsDb(store)
            .chat_limit_timer_stopped(&s.id)
            .map_err(|error| eprintln!("orx up: limit timer of {}: {error}", s.id))
            .ok()
    });
    let paused = store.is_some_and(|store| {
        let paused_at = ChatsDb(store)
            .chat_paused_at(&s.id)
            .map_err(|error| eprintln!("orx up: pause of {}: {error}", s.id));
        !matches!(paused_at, Ok(None))
    });
    ChatSessionView {
        id: s.id.clone(),
        project_id: s.project_id.clone(),
        pending_project,
        harness: s.harness.as_str().into(),
        profile: s.profile_id.clone(),
        harness_name: native.map(|(agent, _)| agent.spec().name.to_string()),
        harness_options: native.map(|(agent, _)| (agent.spec().options)()),
        native_configuration: native_configuration.cloned(),
        native_models,
        title: s.title.clone(),
        title_source: s.title_source.clone(),
        suggested_project_name: store
            .and_then(|store| ChatsDb(store).suggested_project_name(&s.id).ok().flatten()),
        model: native_model
            .or(s.model.as_deref().filter(|m| agents::concrete_model(m)))
            .map(str::to_owned),
        service_tier: s.service_tier.clone(),
        permission_mode: agents::harness_options(&s.harness)
            .and_then(|options| options.effective_permission_id(s.permission_mode.as_deref())),
        plan_mode: s.plan_mode,
        reasoning_level: s.reasoning_level.clone(),
        archived: s.archived,
        created_at: s.created_at,
        updated_at: s.updated_at,
        busy,
        paused,
        context_usage,
        active_leaf_id: s.active_leaf_id.clone(),
        side_parent_session_id: s.side_parent_session_id.clone(),
        delegate,
        swarm_id,
        goal: s.goal.clone(),
        limit_timer_stopped,
    }
}

fn native_harness(
    store: &Store,
    session: &StoredChatSession,
) -> Result<Option<(Box<dyn agents::contract::Driver>, Value)>> {
    let Some(state) = TurnsDb(store)
        .acp_session_state(&session.id)?
        .filter(|state| state.launch.id == session.harness)
    else {
        return Ok(None);
    };
    Ok(agents::launched(&session.harness, state.launch)
        .map(|harness| (harness, state.configuration)))
}

pub(crate) fn project_model(
    view: &mut ChatSessionView,
    session: &StoredChatSession,
    catalog: &Value,
) {
    if view.model.as_deref().is_some_and(agents::concrete_model) {
        return;
    }
    view.model = agents::catalog_default(catalog, &session.harness, session.profile_id.as_deref());
}

fn is_initial_chat_message(transcript_text: Option<&str>, has_messages: bool) -> bool {
    transcript_text.is_none() && !has_messages
}

fn with_turn_context(
    goal: Option<&str>,
    demo_evidence_context: Option<&str>,
    shell_context: Option<&str>,
    text: String,
) -> String {
    let mut contexts = Vec::new();
    let goal = goal.map(|goal| {
        format!("<orx-goal>\nKeep working toward this goal until it is met, across every turn:\n\n{goal}\n</orx-goal>")
    });
    if let Some(goal) = goal.as_deref() {
        contexts.push(goal);
    }
    if let Some(context) = demo_evidence_context {
        contexts.push(context);
    }
    if let Some(context) = shell_context {
        contexts.push(context);
    }
    if contexts.is_empty() {
        text
    } else {
        format!(
            "{}\n\n<current-user-message>\n{text}\n</current-user-message>",
            contexts.join("\n\n")
        )
    }
}

pub type SessionTeardown =
    Box<dyn Fn(&str) -> futures::future::BoxFuture<'static, ()> + Send + Sync>;

#[derive(Clone, Debug)]
pub enum ChatEvent {
    Turn(TurnEvent),
    ChatSession {
        session: Box<ChatSessionView>,
    },
    ChatSessionDeleted {
        session_id: String,
    },
    ChatQueued {
        session_id: String,
        items: Vec<Value>,
    },
    ChatBranch {
        session_id: String,
        active_leaf_id: Option<String>,
    },
    ChatReport {
        session_id: String,
        report: Option<report::ReportView>,
    },
    SwarmUpdated {
        swarm_id: String,
        session_id: String,
        project_id: String,
        status: String,
    },
    HarnessAuth {
        harness: String,
        profile: Option<String>,
        auth_state: agents::HarnessAuthState,
    },
}

impl From<TurnEvent> for ChatEvent {
    fn from(event: TurnEvent) -> Self {
        ChatEvent::Turn(event)
    }
}

pub struct Deps {
    pub events: Box<dyn Fn(ChatEvent) + Send + Sync>,
    pub env: Arc<turns::AgentEnv>,
    pub runs: Arc<runs::Runs>,
    pub demo_turn_context: fn(&str) -> Option<&'static str>,
    pub ensure_offered: turns::EnsureOffered,
    pub lease_gate: turns::LeaseGate,
    pub project_change: project_move::ProjectChangeGuard,
    pub session_teardown: SessionTeardown,
    pub harnesses: Arc<std::sync::Mutex<Option<Value>>>,
    pub reachable: bool,
}

pub struct Busy<'a>(&'a Chats);

impl Busy<'_> {
    pub async fn working(&self) -> Vec<String> {
        self.0.turns.busy().await
    }

    pub async fn stopped_by_restart(&self) -> HashSet<String> {
        self.0.turns.state().stopped_by_restart().await
    }

    pub fn queued(&self) -> usize {
        self.0.queued_count()
    }

    pub fn pending_permissions(&self) -> usize {
        self.0.turns.permissions().pending_count()
    }

    pub async fn background(&self) -> Result<HashMap<String, Value>> {
        self.0.waiting_on().await
    }
}

type Reporter = (tokio::sync::watch::Sender<()>, tokio::task::JoinHandle<()>);

pub struct Chats {
    turns: Arc<Turns>,
    forward: Arc<dyn Fn(ChatEvent) + Send + Sync>,
    env: Arc<turns::AgentEnv>,
    runs: Arc<runs::Runs>,
    demo_turn_context: fn(&str) -> Option<&'static str>,
    lease_gate: turns::LeaseGate,
    harnesses: Arc<std::sync::Mutex<Option<Value>>>,
    recovery_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    submission_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    plan_changes: std::sync::Mutex<HashMap<String, (u64, bool)>>,
    permission_changes: std::sync::Mutex<HashMap<String, (u64, String)>>,
    queued: std::sync::Mutex<HashMap<String, VecDeque<QueuedMessage>>>,
    queue_persistence: std::sync::Mutex<()>,
    usage_rejections: std::sync::Mutex<usage_hold::Rejections>,
    pending_client_turns: std::sync::Mutex<HashMap<(String, String), PendingClientTurn>>,
    queue_dispatch_suppressed: std::sync::Mutex<HashSet<String>>,
    project_moves_waiting: std::sync::atomic::AtomicBool,
    project_change: project_move::ProjectChangeGuard,
    session_teardown: SessionTeardown,
    queue_dispatch_cancelled: std::sync::Mutex<HashSet<String>>,
    pending_steers: std::sync::Mutex<HashMap<String, Vec<SteerMessage>>>,
    last_steered_at: std::sync::Mutex<HashMap<String, i64>>,
    queue_dispatch_in_flight: std::sync::Mutex<HashMap<String, String>>,
    resuming_quit_turns: std::sync::atomic::AtomicBool,
    news_waiters: std::sync::Mutex<NewsWaiters>,
    next_waiter_id: std::sync::atomic::AtomicU64,
    swarm_coordinator: swarm::SwarmCoordinatorHandle,
    reporter: std::sync::Mutex<Option<Reporter>>,
}

type NewsWaiters = HashMap<String, Vec<(u64, HashSet<String>)>>;

pub(crate) struct NewsWaitGuard {
    host: Arc<Chats>,
    session_id: String,
    id: u64,
}

impl Drop for NewsWaitGuard {
    fn drop(&mut self) {
        let mut waiters = self.host.news_waiters.lock().unwrap();
        if let Some(entries) = waiters.get_mut(&self.session_id) {
            entries.retain(|(id, _)| *id != self.id);
            if entries.is_empty() {
                waiters.remove(&self.session_id);
            }
        }
    }
}

#[derive(Clone)]
pub(crate) struct AnnotatedText {
    pub text: String,
    pub annotations: Vec<TextAnnotation>,
}

pub(crate) struct TranscriptDisplay {
    pub text: Option<String>,
    pub annotations: Option<Vec<TextAnnotation>>,
    pub orx: Vec<OrxDisplay>,
    pub record_user_message: bool,
}

pub(crate) struct SendTurnRequest {
    pub messages: Vec<AnnotatedText>,
    pub prepared_input: Option<String>,
    pub replace_settings: bool,
    pub transcript: TranscriptDisplay,
    pub overrides: TurnOverrides,
    pub images: TurnAttachments,
    pub admission: TurnAdmission,
    pub client_turn_id: Option<String>,
    pub request_hash: Option<String>,
    pub continuation: bool,
}

enum Prepared<S, L> {
    Launch(Box<turns::TurnStart>, L),
    Skip(S),
}

enum Admitted {
    Done(TurnSubmission),
    Wait(PendingClientTurn),
    Queued { busy: bool, lifts_pause: bool },
    Reserved(Reservation, PendingClientTurnGuard),
}

pub(crate) enum TurnAdmission {
    QueueIfBusy,
    Queue,
    RejectIfBusy,
    Preclaimed(Reservation),
    FlagWake(Reservation),
    Recovery {
        previous_client_turn_id: String,
        flag_input: Option<String>,
    },
}

pub(crate) struct QueueMessageRequest {
    pub text: String,
    pub overrides: TurnOverrides,
    pub attachments: Vec<AttachmentRef>,
    pub annotations: Vec<TextAnnotation>,
    pub client_turn_id: Option<String>,
    pub orx: Option<OrxDisplay>,
}

pub(crate) enum TurnAttachments {
    Attached(Vec<AttachmentRef>),
    Replayed(Vec<SavedAttachment>),
}

impl TurnAttachments {
    fn hash_value(&self) -> Value {
        match self {
            Self::Attached(attachments) => json!(attachments),
            Self::Replayed(saved) => json!(saved
                .iter()
                .map(|attachment| json!({
                    "fileName": attachment.file_name,
                    "displayName": attachment.display_name,
                }))
                .collect::<Vec<_>>()),
        }
    }

    fn resolve(self) -> Result<Vec<SavedAttachment>> {
        match self {
            Self::Attached(attachments) => resolve_attachments(&attachments),
            Self::Replayed(saved) => Ok(saved),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TurnSubmission {
    Started(String),
    Queued(String),
    QueuedExisting(String),
    Existing(String),
    NotStarted,
}

#[derive(Debug)]
struct ClientTurnConflict;

impl std::fmt::Display for ClientTurnConflict {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("clientTurnId was already used with different content")
    }
}

impl std::error::Error for ClientTurnConflict {}

pub(crate) fn client_turn_conflict() -> system::error::Error {
    system::error::Error::new(ClientTurnConflict)
}

pub(crate) fn is_client_turn_conflict(error: &system::error::Error) -> bool {
    error.downcast_ref::<ClientTurnConflict>().is_some()
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SendMessageResult {
    pub turn_id: String,
    pub queued: bool,
    pub existing: bool,
}

fn append_attached_files(text: &mut String, saved_images: &[SavedAttachment]) {
    if saved_images.is_empty() {
        return;
    }
    let list: String = saved_images
        .iter()
        .map(|att| format!("- {} — {}\n", att.display_name, att.path.display()))
        .collect();
    if !text.is_empty() {
        text.push_str("\n\n");
    }
    text.push_str(&format!(
        "<attached-files>\nThe user attached {} file(s) to this message, saved on disk at:\n{list}\
         Open each before responding — your file-reading tool (Read) handles text, PDFs and images, and video/audio tools accept the local path.\n</attached-files>",
        saved_images.len()
    ));
}

pub(crate) struct SteerInput {
    pub id: String,
    pub text: String,
    pub transcript_text: Option<String>,
    pub orx: Option<OrxDisplay>,
    pub attachments: Vec<AttachmentRef>,
    pub annotations: Vec<TextAnnotation>,
    pub client_turn_id: Option<String>,
}

pub(crate) async fn build_steer_message(
    session: &StoredChatSession,
    input: SteerInput,
) -> Result<SteerMessage> {
    let SteerInput {
        id,
        text,
        transcript_text,
        orx,
        attachments,
        annotations,
        client_turn_id,
    } = input;
    let saved = if attachments.is_empty() {
        Vec::new()
    } else {
        resolve_attachments(&attachments)?
    };
    let (project, mut worktree) = {
        let store = Store::open()?;
        let project = store.get_local_project(&session.project_id)?;
        let worktree = match &project {
            Some(project) => existing_worktree(&store, project, &session.id)?,
            None => None,
        };
        (project, worktree)
    };
    if orx.is_none() {
        if let Some(project) = &project {
            worktree = prepare_project_slash_worktree(project, &text, &session.id, worktree).await;
        }
    }
    let store = Store::open()?;
    let mut expanded = if orx.is_some() {
        text.clone()
    } else {
        let expanded = project
            .map(|project| {
                let text = expand_slash_skills(
                    &project,
                    &text,
                    Some(&session.harness),
                    worktree.as_deref(),
                );
                delegation::expand_refs(&store, &text).unwrap_or(text)
            })
            .unwrap_or_else(|| text.clone());
        with_selected_chat_context(expanded, &annotations)
    };
    append_attached_files(&mut expanded, &saved);
    let display = orx.as_ref().map_or_else(
        || {
            transcript_text
                .or_else(|| message_transcript(&text, &annotations).text)
                .unwrap_or_else(|| text.clone())
        },
        |orx| orx.text.clone(),
    );
    let raw_text = (orx.is_none() && text != display).then_some(text);
    Ok(SteerMessage {
        id,
        text: expanded,
        display,
        raw_text,
        client_turn_id,
        orx: orx.map(|orx| orx.source),
        attachments: attachments
            .into_iter()
            .map(|a| SteerAttachment {
                file_name: a.file_name,
                display_name: a.display_name,
            })
            .collect(),
        annotations,
        sent_at: now_ms(),
    })
}

fn contextualize_messages(
    messages: Vec<AnnotatedText>,
    mut expand: impl FnMut(&str) -> String,
) -> String {
    messages
        .into_iter()
        .map(|message| {
            let text = expand(&message.text);
            with_selected_chat_context(text, &message.annotations)
        })
        .filter(|text| !text.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn transcript_parts(
    display_text: &str,
    orx: &[OrxDisplay],
    saved_images: &[SavedAttachment],
    annotations: &[TextAnnotation],
) -> Vec<WirePart> {
    let mut parts = Vec::new();
    if orx.is_empty() && !display_text.is_empty() {
        parts.push(WirePart::text("p0", display_text.to_string()));
    }
    for (i, message) in orx.iter().enumerate() {
        parts.push(WirePart {
            orx: Some(message.source.clone()),
            ..WirePart::text(format!("p{i}"), message.text.clone())
        });
    }
    for (i, attachment) in saved_images.iter().enumerate() {
        parts.push(WirePart::image(
            format!("img{i}"),
            attachment.file_name.clone(),
        ));
    }
    for (i, annotation) in annotations.iter().enumerate() {
        parts.push(WirePart::annotation(
            format!("annotation{i}"),
            annotation.text.trim(),
        ));
    }
    parts
}

enum SelectedSlashSkill {
    Builtin {
        name: &'static str,
        instructions: String,
    },
    User {
        instructions: String,
    },
}

fn slash_skill_name(token: &str) -> Option<String> {
    let name = token.strip_prefix('/')?;
    if name.is_empty() || name.contains('/') {
        return None;
    }
    Some(name.to_ascii_lowercase())
}

fn existing_worktree(
    store: &Store,
    project: &LocalProject,
    session_id: &str,
) -> Result<Option<std::path::PathBuf>> {
    let checkout = projects::checkout(store, project, Some(session_id), projects::Create::No)?;
    Ok((checkout.kind == projects::CheckoutKind::Worktree).then_some(checkout.root))
}

async fn prepare_project_slash_worktree(
    project: &LocalProject,
    text: &str,
    session_id: &str,
    worktree: Option<std::path::PathBuf>,
) -> Option<std::path::PathBuf> {
    let has_project_skill = text
        .split_whitespace()
        .filter_map(slash_skill_name)
        .any(|name| projects::skills::selects_project_skill(&name));
    if !has_project_skill || worktree.is_some() {
        return worktree;
    }
    let project = project.clone();
    let session_id = session_id.to_string();
    tokio::task::spawn_blocking(move || {
        projects::checkout(
            &Store::open()?,
            &project,
            Some(&session_id),
            projects::Create::Yes,
        )
    })
    .await
    .ok()
    .and_then(Result::ok)
    .map(|checkout| checkout.root)
}

fn selected_slash_skills(
    project: &LocalProject,
    text: &str,
    harness: Option<&str>,
    worktree: Option<&std::path::Path>,
) -> (Vec<SelectedSlashSkill>, bool) {
    let has_request = text
        .split_whitespace()
        .filter(|token| slash_skill_name(token).is_none())
        .any(|token| token.chars().any(char::is_alphanumeric));
    let cx = projects::skills::Context {
        has_request,
        github_enabled: project.github_enabled(),
        harness,
        worktree,
        project_repo: Some(std::path::Path::new(&project.repo_path)),
    };
    let mut seen = HashSet::new();
    let mut selected = Vec::new();
    for token in text.split_whitespace() {
        let Some(name) = slash_skill_name(token) else {
            continue;
        };
        if seen.contains(&name) {
            continue;
        }
        match projects::skills::instructions(&name, &cx) {
            Some(projects::skills::Instructions::Builtin { name: skill, text }) => {
                seen.insert(name);
                selected.push(SelectedSlashSkill::Builtin {
                    name: skill,
                    instructions: text,
                });
            }
            Some(projects::skills::Instructions::User(instructions)) => {
                seen.insert(name);
                selected.push(SelectedSlashSkill::User { instructions });
            }
            None => {}
        }
    }
    (selected, has_request)
}

pub(crate) fn builtin_slash_skill_names(project: &LocalProject, text: &str) -> Vec<&'static str> {
    selected_slash_skills(project, text, None, None)
        .0
        .into_iter()
        .filter_map(|skill| match skill {
            SelectedSlashSkill::Builtin { name, .. } => Some(name),
            SelectedSlashSkill::User { .. } => None,
        })
        .collect()
}

fn expand_slash_skills(
    project: &LocalProject,
    text: &str,
    harness: Option<&str>,
    worktree: Option<&std::path::Path>,
) -> String {
    let (selected, has_request) = selected_slash_skills(project, text, harness, worktree);
    if selected.is_empty() {
        return text.to_string();
    }

    let mut sections = Vec::with_capacity(selected.len());
    for skill in selected {
        sections.push(match skill {
            SelectedSlashSkill::Builtin { instructions, .. }
            | SelectedSlashSkill::User { instructions } => instructions,
        });
    }

    let mut expanded = format!(
        "Follow every selected skill or workflow below. Slash tokens select instructions; all selected instructions share one user request.\n\n{}",
        sections.join("\n\n")
    );
    if has_request {
        expanded.push_str("\n\nUser request:\n\n");
        expanded.push_str(text);
    }
    expanded
}

impl Chats {
    pub async fn start(deps: Deps) -> Result<Arc<Self>> {
        let reachable = deps.reachable;
        let chat = Self::new(deps);
        chat.turns.adopt(turns::Adopt::Kept { reachable }).await?;
        chat.resume_quit_turns().await;
        tokio::spawn(keep_delivering_news(chat.clone()));
        tokio::spawn(keep_reconciling(chat.clone()));
        tokio::spawn(run_notices::watch_run_notices(
            chat.clone(),
            chat.runs.events(),
            chat.lease_gate.moving.clone(),
            chat.lease_gate.lock.clone(),
        ));
        tokio::spawn(swarm::run_coordinator(
            chat.clone(),
            chat.swarm_coordinator.clone(),
            chat.runs.events(),
            chat.lease_gate.moving.clone(),
            chat.lease_gate.lock.clone(),
        ));
        let (stop, stopped) = tokio::sync::watch::channel(());
        let task = tokio::spawn(report::keep_reporting(chat.clone(), stopped));
        *chat.reporter.lock().unwrap() = Some((stop, task));
        Ok(chat)
    }

    pub async fn stop(&self) {
        let Some((stop, task)) = self.reporter.lock().unwrap().take() else {
            return;
        };
        drop(stop);
        if let Err(error) = task.await {
            eprintln!("orx up: shutting down the report writer: {error}");
        }
    }

    fn new(deps: Deps) -> Arc<Self> {
        agents::native_chats::provide_chat_sessions(turns::native_sessions);
        let mut restored_queue: HashMap<String, VecDeque<QueuedMessage>> = HashMap::new();
        if let Ok(rows) =
            Store::open().and_then(|store| ChatsDb(&store).list_queued_chat_messages())
        {
            for row in rows {
                if let Ok(message) = QueuedMessage::deserialize(&row.payload_json) {
                    restored_queue
                        .entry(row.session_id)
                        .or_default()
                        .push_back(message);
                }
            }
        }
        let forward: Arc<dyn Fn(ChatEvent) + Send + Sync> = Arc::from(deps.events);
        let turn_events = forward.clone();
        let env = deps.env;
        Arc::new_cyclic(|chat: &std::sync::Weak<Chats>| Self {
            turns: Turns::start(
                turns::TurnsConfig {
                    events: Box::new(move |event| turn_events(ChatEvent::Turn(event))),
                    env: env.clone(),
                    ensure_offered: deps.ensure_offered,
                    lease_gate: deps.lease_gate.clone(),
                },
                chat.clone(),
            ),
            forward,
            env,
            runs: deps.runs,
            demo_turn_context: deps.demo_turn_context,
            lease_gate: deps.lease_gate,
            harnesses: deps.harnesses,
            recovery_locks: Mutex::new(HashMap::new()),
            submission_locks: Mutex::new(HashMap::new()),
            plan_changes: std::sync::Mutex::new(HashMap::new()),
            permission_changes: std::sync::Mutex::new(HashMap::new()),
            queued: std::sync::Mutex::new(restored_queue),
            queue_persistence: std::sync::Mutex::new(()),
            usage_rejections: Default::default(),
            pending_client_turns: std::sync::Mutex::new(HashMap::new()),
            queue_dispatch_suppressed: std::sync::Mutex::new(HashSet::new()),
            project_moves_waiting: std::sync::atomic::AtomicBool::new(true),
            project_change: deps.project_change,
            session_teardown: deps.session_teardown,
            queue_dispatch_cancelled: std::sync::Mutex::new(HashSet::new()),
            pending_steers: std::sync::Mutex::new(HashMap::new()),
            last_steered_at: std::sync::Mutex::new(HashMap::new()),
            queue_dispatch_in_flight: std::sync::Mutex::new(HashMap::new()),
            resuming_quit_turns: std::sync::atomic::AtomicBool::new(false),
            news_waiters: std::sync::Mutex::new(HashMap::new()),
            next_waiter_id: std::sync::atomic::AtomicU64::new(1),
            swarm_coordinator: swarm::SwarmCoordinatorHandle::new(),
            reporter: std::sync::Mutex::new(None),
        })
    }

    pub async fn shut_down(&self, how: turns::Shutdown) -> bool {
        self.turns.shut_down(how).await
    }

    pub fn busy(&self) -> Busy<'_> {
        Busy(self)
    }

    pub fn held_leases(&self) -> Vec<String> {
        self.turns.state().held_leases()
    }

    pub async fn request_permission(
        &self,
        session_id: &str,
        token: &str,
        tool_name: &str,
        tool_input: Value,
        tool_use_id: Option<&str>,
    ) -> Result<agents::contract::PermissionDecision> {
        self.turns
            .permissions()
            .request(session_id, token, tool_name, tool_input, tool_use_id)
            .await
    }

    pub async fn while_idle(
        &self,
        session_ids: &[String],
        f: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        self.turns
            .while_idle(
                Store::open()?,
                |_| Ok(session_ids.to_vec()),
                |_| async { f() },
            )
            .await?
            .ok_or_else(|| anyhow!("Wait for the running chats to finish, then try again."))
    }

    pub(crate) async fn interrupt(&self, session_id: &str) -> Result<bool> {
        self.turns.stop(session_id, Stop::Cancel).await
    }

    pub async fn resume(&self, chats: &[String]) {
        for chat in chats {
            if let Err(error) = self.turns.stop(chat, Stop::LiftHold).await {
                eprintln!("orx up: could not lift the hold on chat {chat}: {error:#}");
            }
        }
    }

    pub(crate) fn is_paused(&self, session_id: &str) -> bool {
        self.turns.state().held(session_id)
            || Store::open()
                .and_then(|store| ChatsDb(&store).chat_paused_at(session_id))
                .map(|paused_at| paused_at.is_some())
                .unwrap_or_else(|error| {
                    eprintln!("orx up: could not tell whether chat {session_id} is paused, so it holds: {error:#}");
                    true
                })
    }

    pub(crate) async fn unpause(&self, session_id: &str, paused_at: Option<i64>) -> Result<bool> {
        let store = Store::open()?;
        let cleared = ChatsDb(&store).unpause_chat(session_id, paused_at)?;
        if cleared || paused_at.is_none() {
            self.turns.stop(session_id, Stop::LiftHold).await?;
        }
        if cleared {
            self.emit_session(store.get_chat_session(session_id)?).await;
        }
        Ok(cleared)
    }

    pub fn is_deleting(&self, session_id: &str) -> bool {
        self.turns.state().deleting(session_id)
    }

    pub(crate) fn up_port(&self) -> Option<u16> {
        Some(self.env.up_port())
    }

    pub(crate) fn emit(&self, event: impl Into<ChatEvent>) {
        (self.forward)(event.into());
    }

    pub async fn remove_harness_install(
        &self,
        store: Store,
        harness: &str,
        removal: impl std::future::Future<Output = Result<()>>,
    ) -> Result<bool> {
        let key = agents::managed::removable_key(harness)?;
        let removed = self
            .turns
            .while_idle(
                store,
                |store| ChatsDb(store).chat_session_ids_for_agent(harness, &key),
                |sessions| async move {
                    for session in &sessions {
                        agents::end_session(session, EndReason::Ended).await;
                    }
                    removal.await
                },
            )
            .await?;
        Ok(removed.is_some())
    }

    pub(crate) async fn waiting_on(&self) -> Result<HashMap<String, Value>> {
        let mut background: HashMap<String, (Vec<(String, String)>, i64)> = HashMap::new();
        for host in agents::builtin_agents()
            .into_iter()
            .filter_map(|agent| agent.background())
        {
            for tasks in host.tasks().await {
                background.insert(tasks.session_id, (tasks.tasks, tasks.since));
            }
        }
        let busy = self.turns.busy().await;
        let store = Store::open()?;

        let mut active: HashMap<String, i64> = background
            .iter()
            .map(|(id, (_, since))| (id.clone(), *since))
            .collect();
        for id in busy {
            let started = TurnsDb(&store)
                .latest_chat_turn(&id)?
                .map_or_else(system::now_ms, |turn| turn.created_at);
            let first = active.entry(id).or_insert(started);
            *first = (*first).min(started);
        }

        let mut delegates: HashMap<String, BTreeSet<String>> = HashMap::new();
        let mut queue: Vec<String> = active.keys().cloned().collect();
        while let Some(id) = queue.pop() {
            let Some(parent) = store.delegation(&id)?.parent else {
                continue;
            };
            let since = active[&id];
            delegates.entry(parent.clone()).or_default().insert(id);
            match active.get_mut(&parent) {
                Some(first) if *first <= since => {}
                Some(first) => {
                    *first = since;
                    queue.push(parent);
                }
                None => {
                    active.insert(parent.clone(), since);
                    queue.push(parent);
                }
            }
        }

        let waiting: HashSet<&String> = background.keys().chain(delegates.keys()).collect();
        waiting
            .into_iter()
            .map(|id| {
                let own = background
                    .get(id)
                    .map(|(tasks, _)| tasks.as_slice())
                    .unwrap_or_default();
                let mut tasks: Vec<Value> = own
                    .iter()
                    .map(|(task, description)| json!({ "id": task, "name": description }))
                    .collect();
                for delegate in delegates.get(id).into_iter().flatten() {
                    let title = store
                        .get_chat_session(delegate)?
                        .and_then(|chat| chat.title);
                    tasks.push(
                        json!({ "id": delegate, "name": title.unwrap_or_default(), "chat": true }),
                    );
                }
                let entry = json!({ "count": tasks.len(), "since": active[id], "tasks": tasks });
                Ok((id.clone(), entry))
            })
            .collect()
    }

    pub(crate) async fn stop_background(
        self: &Arc<Self>,
        chat_id: &str,
        task_id: &str,
    ) -> Result<bool> {
        let store = Store::open()?;
        if store.delegation(task_id)?.parent.as_deref() != Some(chat_id) {
            let Some(agent) = store
                .get_chat_session(chat_id)?
                .and_then(|session| agents::agent(&session.harness))
            else {
                return Ok(false);
            };
            return match agent.background() {
                Some(background) => background.stop(chat_id, task_id).await,
                None => Ok(false),
            };
        }
        let interrupted = self.turns.stop(task_id, Stop::Hold).await?;
        if interrupted {
            news::mark_told(&store, self.leases(), chat_id, task_id)?;
        }
        let stopped = interrupted || interrupt_background(task_id).await;
        let below = self.stop_delegates(task_id).await?;
        Ok(stopped || !below.is_empty())
    }

    pub(crate) async fn resume_quit_turns(self: &Arc<Self>) {
        self.resuming_quit_turns
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let turns = match Store::open().and_then(|store| TurnsDb(&store).chat_turns_to_resume()) {
            Ok(turns) => turns,
            Err(error) => {
                eprintln!("orx up: could not read the turns the last server stopped: {error:#}");
                Vec::new()
            }
        };
        self.resume_turns_on_their_own(turns).await;
        self.resuming_quit_turns
            .store(false, std::sync::atomic::Ordering::SeqCst);
        self.resume_persisted_queues();
        self.arm_usage_limits();
    }

    pub(crate) async fn resume_turns_on_their_own(self: &Arc<Self>, turns: Vec<StoredChatTurn>) {
        for turn in turns {
            let Some(action) = turn.recovery_action.as_deref() else {
                continue;
            };
            if let Err(error) = self
                .recover_turn(
                    &turn.session_id,
                    &turn.id,
                    action,
                    RecoveryOverrides::default(),
                )
                .await
            {
                eprintln!(
                    "orx up: could not resume turn {} of chat {}: {error:#}",
                    turn.id, turn.session_id
                );
            }
        }
    }

    pub(crate) fn enter_news_wait(
        self: &Arc<Self>,
        session_id: &str,
        targets: &[String],
    ) -> NewsWaitGuard {
        let id = self
            .next_waiter_id
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let set: HashSet<String> = targets.iter().cloned().collect();
        self.news_waiters
            .lock()
            .unwrap()
            .entry(session_id.to_string())
            .or_default()
            .push((id, set));
        NewsWaitGuard {
            host: self.clone(),
            session_id: session_id.to_string(),
            id,
        }
    }

    pub(crate) fn is_waiting_on_news(&self, session_id: &str, target: &str) -> bool {
        self.news_waiters
            .lock()
            .unwrap()
            .get(session_id)
            .is_some_and(|entries| entries.iter().any(|(_, targets)| targets.contains(target)))
    }

    pub(crate) async fn try_steer_orx(
        self: &Arc<Self>,
        session_id: &str,
        text: String,
        shown: OrxDisplay,
    ) -> Result<bool> {
        let lock = self
            .submission_locks
            .lock()
            .await
            .entry(session_id.to_string())
            .or_default()
            .clone();
        let _submission = lock.lock().await;
        let sink = self
            .turns
            .steering()
            .live(session_id)
            .map(|sink| sink.sender().clone());
        let Some(sink) = sink else {
            return Ok(false);
        };
        let store = Store::open()?;
        let message = SteerMessage {
            id: new_queued_id(),
            display: shown.text,
            text,
            raw_text: None,
            client_turn_id: None,
            orx: Some(shown.source),
            attachments: Vec::new(),
            annotations: Vec::new(),
            sent_at: now_ms(),
        };
        send_live_steer(self, &store, session_id, None, "", &sink, message)
    }

    pub(crate) fn begin_session_delete(&self, session_id: &str) -> Option<turns::DeletionLease> {
        self.turns.delete(session_id)
    }

    #[expect(clippy::too_many_arguments)]
    pub(crate) async fn steer_message(
        self: &Arc<Self>,
        session_id: &str,
        text: String,
        overrides: TurnOverrides,
        attachments: Vec<AttachmentRef>,
        annotations: Vec<TextAnnotation>,
        client_turn_id: Option<String>,
        orx: Option<OrxDisplay>,
    ) -> Result<Option<SendMessageResult>> {
        let lock = self
            .submission_locks
            .lock()
            .await
            .entry(session_id.to_string())
            .or_default()
            .clone();
        let _submission = lock.lock().await;
        let store = Store::open()?;
        let id = client_turn_id.as_deref().filter(|id| !id.trim().is_empty());
        let request_hash = message_request_hash(&text, &overrides, &attachments, &annotations)?;
        if let Some(id) = id {
            if let Some((hash, delivered)) = TurnsDb(&store).steer_receipt(session_id, id)? {
                if hash != request_hash {
                    return Err(client_turn_conflict());
                }
                if delivered {
                    return Ok(None);
                }
                return Err(anyhow!("Steering delivery could not be confirmed"));
            }
            let existing_turn = TurnsDb(&store)
                .get_chat_turn_by_client_id(session_id, id)?
                .is_some();
            let existing_queue = ChatsDb(&store)
                .list_queued_chat_messages_for_session(session_id)?
                .iter()
                .any(|item| item.client_turn_id == id);
            if existing_turn || existing_queue {
                return self
                    .send_message_locked(
                        session_id,
                        QueueMessageRequest {
                            text,
                            overrides,
                            attachments,
                            annotations,
                            client_turn_id,
                            orx,
                        },
                        TurnAdmission::QueueIfBusy,
                    )
                    .await
                    .map(Some);
            }
        }
        if !text.trim().is_empty() || !attachments.is_empty() || !annotations.is_empty() {
            let sink = self
                .turns
                .steering()
                .live(session_id)
                .filter(|sink| sink.settings().accept(&overrides))
                .map(|sink| sink.sender().clone());
            if let Some(sink) = sink {
                let session = store
                    .get_chat_session(session_id)?
                    .ok_or_else(|| anyhow!("chat session not found"))?;
                let message = build_steer_message(
                    &session,
                    SteerInput {
                        id: new_queued_id(),
                        text: text.clone(),
                        transcript_text: None,
                        orx: orx.clone(),
                        attachments: attachments.clone(),
                        annotations: annotations.clone(),
                        client_turn_id: id.map(str::to_string),
                    },
                )
                .await?;
                if send_live_steer(self, &store, session_id, id, &request_hash, &sink, message)? {
                    return Ok(None);
                }
            }
        }
        self.send_message_locked(
            session_id,
            QueueMessageRequest {
                text,
                overrides,
                attachments,
                annotations,
                client_turn_id,
                orx,
            },
            TurnAdmission::QueueIfBusy,
        )
        .await
        .map(Some)
    }

    #[expect(clippy::too_many_arguments)]
    pub(crate) async fn send_message(
        self: &Arc<Self>,
        session_id: &str,
        text: String,
        overrides: TurnOverrides,
        attachments: Vec<AttachmentRef>,
        annotations: Vec<TextAnnotation>,
        client_turn_id: Option<String>,
        orx: Option<OrxDisplay>,
    ) -> Result<SendMessageResult> {
        let lock = self
            .submission_locks
            .lock()
            .await
            .entry(session_id.to_string())
            .or_default()
            .clone();
        let _submission = lock.lock().await;
        self.send_message_locked(
            session_id,
            QueueMessageRequest {
                text,
                overrides,
                attachments,
                annotations,
                client_turn_id,
                orx,
            },
            TurnAdmission::QueueIfBusy,
        )
        .await
    }

    pub(crate) async fn queue_message(
        self: &Arc<Self>,
        session_id: &str,
        req: QueueMessageRequest,
    ) -> Result<SendMessageResult> {
        let lock = self
            .submission_locks
            .lock()
            .await
            .entry(session_id.to_string())
            .or_default()
            .clone();
        let _submission = lock.lock().await;
        self.send_message_locked(session_id, req, TurnAdmission::Queue)
            .await
    }

    async fn send_message_locked(
        self: &Arc<Self>,
        session_id: &str,
        req: QueueMessageRequest,
        admission: TurnAdmission,
    ) -> Result<SendMessageResult> {
        let QueueMessageRequest {
            text,
            overrides,
            attachments,
            annotations,
            client_turn_id,
            orx,
        } = req;
        if let Some(id) = client_turn_id.as_deref().filter(|id| !id.trim().is_empty()) {
            if let Some((hash, delivered)) =
                TurnsDb(&Store::open()?).steer_receipt(session_id, id)?
            {
                if hash != message_request_hash(&text, &overrides, &attachments, &annotations)? {
                    return Err(client_turn_conflict());
                }
                if delivered {
                    return Ok(SendMessageResult {
                        turn_id: id.to_string(),
                        queued: false,
                        existing: true,
                    });
                }
                return Err(anyhow!(
                    "This message was submitted as steering; delivery could not be confirmed"
                ));
            }
        }
        let transcript = TranscriptDisplay {
            orx: orx.into_iter().collect(),
            ..message_transcript(&text, &annotations)
        };
        let restarts_timer = {
            let store = Store::open()?;
            match store.get_chat_session(session_id)? {
                Some(session) => {
                    ChatsDb(&store).chat_limit_timer_stopped(session_id)?
                        && ChatsDb(&store)
                            .usage_limit(
                                &session.harness,
                                session.profile_id.as_deref(),
                                overrides.selected_model(&session),
                            )?
                            .is_none()
                }
                None => false,
            }
        };
        if restarts_timer {
            ChatsDb(&Store::open()?).set_chat_limit_timer_stopped(session_id, false)?;
        }
        let submission = self
            .send_message_showing(
                session_id,
                SendTurnRequest {
                    messages: vec![AnnotatedText { text, annotations }],
                    prepared_input: None,
                    replace_settings: false,
                    transcript,
                    overrides,
                    images: TurnAttachments::Attached(attachments),
                    admission,
                    client_turn_id,
                    request_hash: None,
                    continuation: false,
                },
            )
            .await;
        if restarts_timer {
            self.kick_queue(session_id.to_string(), Duration::ZERO);
        }
        submission.and_then(|submission| match submission {
            TurnSubmission::Started(turn_id) => Ok(SendMessageResult {
                turn_id,
                queued: false,
                existing: false,
            }),
            TurnSubmission::Queued(turn_id) => Ok(SendMessageResult {
                turn_id,
                queued: true,
                existing: false,
            }),
            TurnSubmission::QueuedExisting(turn_id) => Ok(SendMessageResult {
                turn_id,
                queued: true,
                existing: true,
            }),
            TurnSubmission::Existing(turn_id) => Ok(SendMessageResult {
                turn_id,
                queued: false,
                existing: true,
            }),
            TurnSubmission::NotStarted => Err(anyhow!("turn was interrupted before it started")),
        })
    }

    fn persist_recovery_settings(
        &self,
        store: &Store,
        session: &mut StoredChatSession,
        settings: &TurnOverrides,
        waiting: Option<&QueuedMessage>,
    ) -> Result<()> {
        let plan_state = settings.plan_mode.map(|plan_mode| {
            let reset_pending = !plan_mode
                && agents::agent(&session.harness)
                    .is_some_and(|agent| agent.spec().caps.plan_reset)
                && (session.plan_mode || session.plan_reset_pending);
            (plan_mode, reset_pending)
        });
        let _mutation = self.queue_persistence.lock().unwrap();
        let tx = store.begin_immediate()?;
        ChatsDb(store).set_chat_session_recovery_settings(
            &session.id,
            settings.model.as_deref(),
            settings.service_tier.as_deref(),
            settings.permission_mode.as_deref(),
            plan_state,
            settings.reasoning_level.as_deref(),
        )?;
        let retarget = waiting.is_some() || session.model != settings.model;
        if retarget {
            let previous = waiting.map_or(
                (
                    session.harness.as_str(),
                    session.profile_id.as_deref(),
                    session.model.as_deref(),
                ),
                |item| item.usage_target(session),
            );
            for row in ChatsDb(store).list_queued_chat_messages_for_session(&session.id)? {
                let mut message = QueuedMessage::deserialize(&row.payload_json)?;
                let follows_takeover =
                    message.agent.is_none() && waiting.is_some_and(|item| item.agent.is_some());
                if !follows_takeover && message.usage_target(session) != previous {
                    continue;
                }
                if message.agent.take().is_some() {
                    message.overrides = TurnOverrides::default();
                }
                let queued = &mut message.overrides;
                queued.clear_model = settings.clear_model;
                queued.model = settings.model.clone();
                queued.service_tier = settings.service_tier.clone();
                queued.reasoning_level = settings.reasoning_level.clone();
                ChatsDb(store)
                    .update_queued_chat_message(&row.id, &serde_json::to_value(&message)?)?;
            }
        }
        tx.commit()?;

        if retarget {
            self.refresh_persisted_queue_locked(&session.id, store)?;
        }
        session.model = settings.model.clone();
        session.service_tier = settings.service_tier.clone();
        session.permission_mode = settings.permission_mode.clone();
        if let Some((plan_mode, reset_pending)) = plan_state {
            session.plan_mode = plan_mode;
            session.plan_reset_pending = reset_pending;
        }
        session.reasoning_level = settings.reasoning_level.clone();
        Ok(())
    }

    pub(crate) async fn resume_chat(
        self: &Arc<Self>,
        session_id: &str,
        explicit_overrides: RecoveryOverrides,
    ) -> Result<Option<SendMessageResult>> {
        let store = Store::open()?;
        let Some(paused_at) = ChatsDb(&store).chat_paused_at(session_id)? else {
            return Err(anyhow!(
                "This chat is not stopped, so there is nothing to resume."
            ));
        };
        let stopped_turn = TurnsDb(&store)
            .latest_chat_turn(session_id)?
            .filter(|turn| turn.state == "interrupted" && turn.recovered_by_turn_id.is_none());
        let resumed = match stopped_turn {
            Some(turn) => {
                let action = if matches!(turn.delivery_state.as_str(), "not_sent" | "rejected") {
                    "retry"
                } else {
                    "continue"
                };
                Some(
                    self.recover_turn(session_id, &turn.id, action, explicit_overrides)
                        .await?,
                )
            }
            None => None,
        };
        if self.unpause(session_id, Some(paused_at)).await? {
            self.kick_queue(session_id.to_string(), Duration::ZERO);
        }
        Ok(resumed)
    }

    pub(crate) async fn recover_turn(
        self: &Arc<Self>,
        session_id: &str,
        turn_id: &str,
        action: &str,
        explicit_overrides: RecoveryOverrides,
    ) -> Result<SendMessageResult> {
        let recovery_lock = self
            .recovery_locks
            .lock()
            .await
            .entry(session_id.to_string())
            .or_default()
            .clone();
        let _recovery = recovery_lock.lock().await;
        let store = Store::open()?;
        let mut session = store
            .get_chat_session(session_id)?
            .ok_or_else(|| anyhow!("chat session not found"))?;
        let mut turn = TurnsDb(&store)
            .get_chat_turn(session_id, turn_id)?
            .ok_or_else(|| anyhow!("chat turn not found"))?;
        if let Some(recovered_by) = turn.recovered_by_turn_id.clone() {
            return Ok(SendMessageResult {
                turn_id: recovered_by,
                queued: false,
                existing: true,
            });
        }
        if action == "retry"
            && matches!(
                turn.state.as_str(),
                "preparing" | "retrying" | "running" | "completed"
            )
        {
            return Ok(SendMessageResult {
                turn_id: turn.id,
                queued: false,
                existing: true,
            });
        }
        if !matches!(action, "retry" | "continue") {
            return Err(anyhow!("recovery action must be retry or continue"));
        }
        let interrupted = turn.state == "interrupted";
        if !interrupted
            && (turn.state != "failed" || turn.recovery_action.as_deref() != Some(action))
        {
            return Err(anyhow!("this recovery action is no longer available"));
        }
        if action == "retry" && !matches!(turn.delivery_state.as_str(), "not_sent" | "rejected") {
            return Err(anyhow!("an accepted or uncertain turn cannot be replayed"));
        }
        if action == "continue" && !matches!(turn.delivery_state.as_str(), "accepted" | "unknown") {
            return Err(anyhow!(
                "a turn that was not accepted should be retried instead"
            ));
        }

        let supports_command_plan = agents::agent(&session.harness).is_some_and(|agent| {
            (agent.spec().options)().plan_activation == Some(agents::PlanActivation::Command)
        });
        let anchor = turn
            .user_message_id
            .as_deref()
            .unwrap_or(&turn.assistant_message_id);
        let original = TurnsDb(&store).get_chat_message(anchor)?;
        let messages = TurnsDb(&store).list_chat_messages(session_id)?;
        let agent_switched = messages
            .iter()
            .skip_while(|message| message.id != anchor)
            .skip(1)
            .any(|message| {
                stored_to_wire(message)
                    .parts
                    .iter()
                    .any(|part| part.tool.as_deref() == Some(handoff::SWITCH_TOOL))
            })
            || original
                .as_ref()
                .and_then(|message| message.native_harness.as_deref())
                .is_some_and(|harness| harness != session.harness);
        let mut settings: TurnOverrides = if agent_switched {
            TurnOverrides {
                model: session.model.clone(),
                clear_model: session.model.is_none(),
                service_tier: session.service_tier.clone(),
                permission_mode: session.permission_mode.clone(),
                plan_mode: supports_command_plan.then_some(session.plan_mode),
                reasoning_level: session.reasoning_level.clone(),
                ..TurnOverrides::default()
            }
        } else {
            TurnOverrides::deserialize(&turn.settings_json).unwrap_or_default()
        };
        if !supports_command_plan {
            settings.plan_mode = None;
            if explicit_overrides.plan_mode.is_some() {
                return Err(anyhow!("this agent activates Plan through permissions"));
            }
        }
        explicit_overrides.apply_to(&mut settings);
        if let Some(mode) = settings.permission_mode.as_deref() {
            if agents::harness_options(&session.harness)
                .and_then(|options| options.permission_mode(mode))
                .is_none()
            {
                return Err(anyhow!("invalid permission mode for the selected agent"));
            }
        }
        if let Some(tier) = settings.service_tier.as_deref() {
            if agents::agent(&session.harness)
                .and_then(|agent| agent.spec().caps.service_tier(tier))
                .is_none()
            {
                return Err(anyhow!("invalid speed for the selected agent"));
            }
        }
        match action {
            "retry" if !agent_switched && !interrupted => {
                let project = store
                    .get_local_project(&session.project_id)?
                    .ok_or_else(|| anyhow!("project not found"))?;
                let settings_json = serde_json::to_value(&settings)?;
                let mut assistant = TurnsDb(&store)
                    .get_chat_message(&turn.assistant_message_id)?
                    .as_ref()
                    .map(stored_to_wire)
                    .unwrap_or(WireMessage {
                        id: turn.assistant_message_id.clone(),
                        role: "assistant".into(),
                        parts: Vec::new(),
                        created_at: turn.created_at,
                        completed_at: None,
                        parent_id: None,
                    });
                assistant.completed_at = None;
                assistant.created_at = now_ms();
                assistant.parts.retain(|part| {
                    !(matches!(part.id.as_str(), "turn-retry" | "turn-recovery")
                        || part.tool.as_deref() == Some("error")
                            && part
                                .state
                                .as_ref()
                                .is_some_and(|state| state.status == "error"))
                });
                let assistant_parts = serde_json::to_value(&assistant.parts)?;
                let Some(guard) = self.turns.reserve(session_id, Reserve::Turn(None)).await else {
                    return Err(anyhow!("session is busy — interrupt it first"));
                };
                guard.bind(turn_id).await;
                if !TurnsDb(&store).reset_chat_turn_for_retry(turn_id, assistant.created_at)? {
                    return Err(anyhow!("this recovery action is no longer available"));
                }
                let persist_retry = self
                    .persist_recovery_settings(&store, &mut session, &settings, None)
                    .and_then(|()| TurnsDb(&store).set_chat_turn_settings(turn_id, &settings_json))
                    .and_then(|()| {
                        TurnsDb(&store).upsert_chat_message(&StoredChatMessage {
                            id: assistant.id.clone(),
                            session_id: session_id.to_string(),
                            role: assistant.role.clone(),
                            parts_json: assistant_parts,
                            created_at: assistant.created_at,
                            completed_at: assistant.completed_at,
                            parent_id: assistant.parent_id.clone(),
                            base_native_session_id: None,
                            result_native_session_id: None,
                            result_native_message_id: None,
                            native_harness: None,
                        })
                    });
                if let Err(error) = persist_retry {
                    let _ = TurnsDb(&store).fail_chat_turn(
                        turn_id,
                        "not_sent",
                        "recovery_setup",
                        &error.to_string(),
                        Some("retry"),
                    );
                    return Err(error);
                }
                turn.settings_json = settings_json;
                self.emit(TurnEvent::message(&assistant, session_id));
                guard.announce(
                    store
                        .delegation(session_id)
                        .ok()
                        .and_then(|delegation| delegation.parent),
                );
                account::telemetry::capture(account::telemetry::Event::ChatRecoveryAction {
                    retry: account::telemetry::Retry {
                        harness: &session.harness,
                        owner: "orx",
                        reason: "terminal_turn",
                        attempt: turn.attempt_count,
                    },
                    action: "retry",
                });
                let launched = match guard.prepare(&store, &session, project, &turn, assistant) {
                    Ok(start) => guard.launch(start).await.map(|launched| {
                        launched.map_or(TurnSubmission::NotStarted, TurnSubmission::Started)
                    }),
                    Err(error) => Err(error),
                };
                let submission = match launched {
                    Ok(submission) => submission,
                    Err(error) => {
                        let _ = TurnsDb(&store).fail_chat_turn(
                            turn_id,
                            "not_sent",
                            "recovery_launch",
                            &error.to_string(),
                            Some("retry"),
                        );
                        return Err(error);
                    }
                };
                match submission {
                    TurnSubmission::Started(turn_id) | TurnSubmission::Existing(turn_id) => {
                        Ok(SendMessageResult {
                            turn_id,
                            queued: false,
                            existing: false,
                        })
                    }
                    _ => Err(anyhow!("turn was interrupted before it restarted")),
                }
            }
            "retry" | "continue" => {
                let prompt = if action == "retry" {
                    rebase_prepared_attachment_paths(&turn.prepared_input)
                } else if interrupted {
                    format!(
                        "<orx-recovery>\nThe user paused this turn and just resumed it. \
                         Inspect the current repository and transcript state before acting. Do not \
                         repeat completed tool actions. Continue the unfinished request safely.\n\n\
                         Original request:\n{}\n</orx-recovery>",
                        rebase_prepared_attachment_paths(&turn.prepared_input)
                    )
                } else {
                    format!(
                    "<orx-recovery>\nA previous turn ended after the request may have been accepted. \
                     Inspect the current repository and transcript state before acting. Do not \
                     repeat completed tool actions. Continue the unfinished request safely.\n\n\
                     Original request:\n{}\n</orx-recovery>",
                    rebase_prepared_attachment_paths(&turn.prepared_input)
                )
                };
                let submission = self
                    .send_message_showing(
                        session_id,
                        SendTurnRequest {
                            messages: vec![AnnotatedText {
                                text: prompt.clone(),
                                annotations: Vec::new(),
                            }],
                            prepared_input: Some(prompt),
                            replace_settings: true,
                            transcript: TranscriptDisplay {
                                text: Some(String::new()),
                                annotations: None,
                                orx: Vec::new(),
                                record_user_message: false,
                            },
                            overrides: settings,
                            images: TurnAttachments::Attached(Vec::new()),
                            admission: TurnAdmission::Recovery {
                                previous_client_turn_id: turn.client_turn_id,
                                flag_input: turn.flag_input,
                            },
                            client_turn_id: Some(format!("recover_{turn_id}")),
                            request_hash: None,
                            continuation: false,
                        },
                    )
                    .await?;
                let (recovered_by, existing) = match submission {
                    TurnSubmission::Started(id) => (id, false),
                    TurnSubmission::Existing(id) => (id, true),
                    _ => return Err(anyhow!("recovery turn did not start")),
                };
                if let Some(stored) =
                    TurnsDb(&store).get_chat_message(&turn.assistant_message_id)?
                {
                    let mut failed_assistant = stored_to_wire(&stored);
                    let failure = failed_assistant
                        .parts
                        .iter()
                        .find(|part| part.id == "turn-recovery")
                        .and_then(|part| part.state.as_ref()?.error.clone());
                    failed_assistant.parts.retain(|part| {
                        let repeats_failure = failure.is_some()
                            && matches!(part.tool.as_deref(), Some("error" | "api_error"))
                            && part.state.as_ref().is_some_and(|state| {
                                state.status == "error" && state.error == failure
                            });
                        !matches!(part.id.as_str(), "turn-recovery" | "turn-retry")
                            && !repeats_failure
                    });
                    let updated = StoredChatMessage {
                        id: failed_assistant.id.clone(),
                        session_id: session_id.to_string(),
                        role: failed_assistant.role.clone(),
                        parts_json: serde_json::to_value(&failed_assistant.parts)?,
                        created_at: failed_assistant.created_at,
                        completed_at: failed_assistant.completed_at,
                        parent_id: failed_assistant.parent_id.clone(),
                        base_native_session_id: None,
                        result_native_session_id: None,
                        result_native_message_id: None,
                        native_harness: None,
                    };
                    if ChatsDb(&store).mark_chat_turn_recovered_with_message(
                        turn_id,
                        &recovered_by,
                        &updated,
                    )? {
                        self.emit(TurnEvent::message(&failed_assistant, session_id));
                    }
                } else if !TurnsDb(&store).mark_chat_turn_recovered(turn_id, &recovered_by)? {
                    return Ok(SendMessageResult {
                        turn_id: recovered_by,
                        queued: false,
                        existing: true,
                    });
                }
                account::telemetry::capture(account::telemetry::Event::ChatRecoveryAction {
                    retry: account::telemetry::Retry {
                        harness: &session.harness,
                        owner: "orx",
                        reason: "terminal_turn",
                        attempt: turn.attempt_count,
                    },
                    action,
                });
                Ok(SendMessageResult {
                    turn_id: recovered_by,
                    queued: false,
                    existing,
                })
            }
            _ => unreachable!(),
        }
    }

    async fn send_orx_messages(
        self: &Arc<Self>,
        session_id: &str,
        messages: Vec<(String, OrxDisplay)>,
        guard: Reservation,
    ) -> Result<TurnSubmission> {
        let (texts, orx): (Vec<String>, Vec<OrxDisplay>) = messages.into_iter().unzip();
        self.send_message_showing(
            session_id,
            SendTurnRequest {
                messages: texts
                    .into_iter()
                    .map(|text| AnnotatedText {
                        text,
                        annotations: Vec::new(),
                    })
                    .collect(),
                prepared_input: None,
                replace_settings: false,
                transcript: TranscriptDisplay {
                    text: None,
                    annotations: None,
                    orx,
                    record_user_message: true,
                },
                overrides: TurnOverrides::default(),
                images: TurnAttachments::Attached(Vec::new()),
                admission: TurnAdmission::Preclaimed(guard),
                client_turn_id: None,
                request_hash: None,
                continuation: false,
            },
        )
        .await
    }

    pub(crate) async fn send_message_showing(
        self: &Arc<Self>,
        session_id: &str,
        request: SendTurnRequest,
    ) -> Result<TurnSubmission> {
        let SendTurnRequest {
            mut messages,
            prepared_input,
            replace_settings,
            transcript,
            mut overrides,
            mut images,
            admission,
            client_turn_id: requested_client_turn_id,
            request_hash: request_hash_override,
            continuation,
        } = request;
        let request_hash = match request_hash_override {
            Some(hash) => hash,
            None => turn_request_hash(&messages, &transcript, &overrides, &images)?,
        };
        let flag_wake = matches!(&admission, TurnAdmission::FlagWake(_));
        let (previous_flag_turn, flag_input) = match &admission {
            TurnAdmission::Recovery {
                previous_client_turn_id,
                flag_input: Some(input),
            } => (Some(previous_client_turn_id.clone()), Some(input.clone())),
            _ => (None, None),
        };
        let client_turn_id = requested_client_turn_id
            .filter(|id| !id.trim().is_empty())
            .unwrap_or_else(|| format!("ct_{}", uuid::Uuid::new_v4()));
        let candidate_turn_id = format!("turn_{}", uuid::Uuid::new_v4());
        let TranscriptDisplay {
            text: mut transcript_text,
            annotations: transcript_annotations,
            mut orx,
            record_user_message,
        } = transcript;
        let text = messages
            .iter()
            .map(|message| message.text.trim())
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        let has_annotations = messages
            .iter()
            .any(|message| !message.annotations.is_empty());
        let transcript_annotations = transcript_annotations.unwrap_or_else(|| {
            messages
                .iter()
                .flat_map(|message| message.annotations.iter())
                .filter(|annotation| !annotation.text.trim().is_empty())
                .cloned()
                .collect()
        });
        let store = Store::open()?;
        let mut session = store
            .get_chat_session(session_id)?
            .ok_or_else(|| anyhow!("chat session not found"))?;
        if let Some(existing) =
            TurnsDb(&store).get_chat_turn_by_client_id(session_id, &client_turn_id)?
        {
            return if existing.request_hash == request_hash {
                Ok(TurnSubmission::Existing(existing.id))
            } else {
                Err(client_turn_conflict())
            };
        }
        if let Some(mode) = overrides
            .permission_mode
            .as_deref()
            .filter(|m| !m.is_empty())
        {
            if agents::harness_options(&session.harness)
                .and_then(|options| options.permission_mode(mode))
                .is_none()
            {
                return Err(anyhow!("invalid permission mode for the selected agent"));
            }
        }
        if let Some(tier) = overrides
            .service_tier
            .as_deref()
            .filter(|tier| !tier.is_empty())
        {
            if agents::agent(&session.harness)
                .and_then(|agent| agent.spec().caps.service_tier(tier))
                .is_none()
            {
                return Err(anyhow!("invalid speed for the selected agent"));
            }
        }
        if overrides.plan_mode.is_some()
            && !agents::agent(&session.harness).is_some_and(|agent| {
                (agent.spec().options)().plan_activation == Some(agents::PlanActivation::Command)
            })
        {
            return Err(anyhow!("this agent activates Plan through permissions"));
        }
        let mut lifted_pause = false;
        let (guard, mut pending_client_turn) = match admission {
            TurnAdmission::Preclaimed(guard) | TurnAdmission::FlagWake(guard) => (guard, None),
            TurnAdmission::RejectIfBusy | TurnAdmission::Recovery { .. } => {
                match self
                    .turns
                    .reserve(session_id, Reserve::Turn(Some(&mut overrides)))
                    .await
                {
                    Some(guard) => (guard, None),
                    None => return Err(anyhow!("session is busy — interrupt it first")),
                }
            }
            TurnAdmission::QueueIfBusy | TurnAdmission::Queue => {
                let explicit_queue = matches!(admission, TurnAdmission::Queue);
                let pending_key = (session_id.to_string(), client_turn_id.clone());
                let mut slot = self.turns.admit(session_id).await;
                let admitted = (|| -> Result<Admitted> {
                    let slot = &mut slot;
                    if slot.deleting() {
                        return Err(anyhow!("chat session not found"));
                    }
                    let pending = {
                        self.pending_client_turns
                            .lock()
                            .unwrap()
                            .get(&pending_key)
                            .cloned()
                    };
                    if let Some(pending) = pending {
                        if pending.request_hash != request_hash {
                            return Err(client_turn_conflict());
                        }
                        return Ok(Admitted::Wait(pending));
                    }
                    if let Some(existing) =
                        self.queued
                            .lock()
                            .unwrap()
                            .get(session_id)
                            .and_then(|items| {
                                items
                                    .iter()
                                    .find(|item| item.client_turn_id == client_turn_id)
                                    .cloned()
                            })
                    {
                        return if existing.request_hash == request_hash {
                            Ok(Admitted::Done(TurnSubmission::QueuedExisting(
                                existing.client_turn_id,
                            )))
                        } else {
                            Err(client_turn_conflict())
                        };
                    }
                    let has_queued = self
                        .queued
                        .lock()
                        .unwrap()
                        .get(session_id)
                        .is_some_and(|queue| !queue.is_empty());
                    let limited = matches!(images, TurnAttachments::Attached(_))
                        && ChatsDb(&store)
                            .usage_limit(
                                &session.harness,
                                session.profile_id.as_deref(),
                                overrides.selected_model(&session),
                            )?
                            .is_some();
                    let paused = self.is_paused(session_id);
                    let lifts_pause = paused && !explicit_queue && orx.is_empty();
                    let should_queue = slot.occupied().is_some()
                        || (paused && !lifts_pause)
                        || (has_queued && !lifts_pause)
                        || limited;
                    if should_queue {
                        if slot.occupied() == Some(Occupied::Switching) {
                            return Err(anyhow!("This chat is switching its agent or moving to a new project. Send again once it finishes."));
                        }
                        if slot.occupied() == Some(Occupied::Stopping) {
                            return Err(anyhow!(
                                "session is stopping — send again once it is idle"
                            ));
                        }
                        if lifts_pause {
                            ChatsDb(&store).unpause_chat(session_id, None)?;
                            slot.lift_hold();
                        }
                        let TurnAttachments::Attached(attachments) = &mut images else {
                            return Err(anyhow!("a re-sampled turn cannot be queued"));
                        };
                        let attachments = std::mem::take(attachments);
                        if text.trim().is_empty() && attachments.is_empty() && !has_annotations {
                            return Err(anyhow!("message content is required"));
                        }
                        let message = std::mem::take(&mut messages)
                            .into_iter()
                            .next()
                            .ok_or_else(|| anyhow!("message content is required"))?;
                        let AnnotatedText { text, annotations } = message;
                        let _queue_mutation = self.queue_persistence.lock().unwrap();
                        let mut plan_changes = self.plan_changes.lock().unwrap();
                        let mut permission_changes = self.permission_changes.lock().unwrap();
                        let mut queued = self.queued.lock().unwrap();
                        stamp_turn_revisions(
                            &mut overrides,
                            session_id,
                            &mut plan_changes,
                            &mut permission_changes,
                        );
                        if let Some(plan_mode) = overrides.plan_mode {
                            let current = store
                                .get_chat_session(session_id)?
                                .ok_or_else(|| anyhow!("chat session not found"))?;
                            let reset_pending = !plan_mode
                                && agents::agent(&current.harness)
                                    .is_some_and(|agent| agent.spec().caps.plan_reset)
                                && (current.plan_mode || current.plan_reset_pending);
                            if current.plan_mode != plan_mode
                                || current.plan_reset_pending != reset_pending
                            {
                                ChatsDb(&store).set_chat_session_plan_state(
                                    session_id,
                                    plan_mode,
                                    reset_pending,
                                )?;
                            }
                            overrides.plan_mode = None;
                            overrides.plan_revision = None;
                        }
                        if let Some(permission_mode) = overrides.permission_mode.take() {
                            ChatsDb(&store)
                                .set_chat_session_permission_mode(session_id, &permission_mode)?;
                            overrides.permission_revision = None;
                        }
                        if limited && !has_queued && slot.occupied().is_none() {
                            let selected = overrides.selected_model(&session);
                            if selected != session.model.as_deref() {
                                ChatsDb(&store).set_chat_session_model(session_id, selected)?;
                            }
                        }
                        let queued_message = QueuedMessage {
                            id: format!("q_{}", uuid::Uuid::new_v4()),
                            client_turn_id: client_turn_id.clone(),
                            request_hash: request_hash.clone(),
                            text,
                            transcript_text: transcript_text.take(),
                            orx: std::mem::take(&mut orx),
                            overrides: std::mem::take(&mut overrides),
                            attachments,
                            images: Vec::new(),
                            annotations,
                            dispatch_attempts: 0,
                            dispatch_error: None,
                            next_retry_at: None,
                            agent: None,
                        };
                        ChatsDb(&store).insert_queued_chat_message(&StoredQueuedChatMessage {
                            id: queued_message.id.clone(),
                            session_id: session_id.to_string(),
                            client_turn_id: client_turn_id.clone(),
                            request_hash: request_hash.clone(),
                            payload_json: serde_json::to_value(&queued_message)?,
                            created_at: now_ms(),
                        })?;
                        queued
                            .entry(session_id.to_string())
                            .or_default()
                            .push_back(queued_message);
                        drop(queued);
                        drop(permission_changes);
                        drop(plan_changes);
                        return Ok(Admitted::Queued {
                            busy: slot.occupied().is_some(),
                            lifts_pause,
                        });
                    }
                    if !slot.claim_lease() {
                        return Err(anyhow!("session is busy in another `orx up` process"));
                    }
                    if lifts_pause {
                        ChatsDb(&store).unpause_chat(session_id, None)?;
                        lifted_pause = true;
                    }
                    let guard = slot.reserve();
                    let mut plan_changes = self.plan_changes.lock().unwrap();
                    let mut permission_changes = self.permission_changes.lock().unwrap();
                    stamp_turn_revisions(
                        &mut overrides,
                        session_id,
                        &mut plan_changes,
                        &mut permission_changes,
                    );
                    let (outcome, receiver) = watch::channel(None);
                    self.pending_client_turns.lock().unwrap().insert(
                        pending_key.clone(),
                        PendingClientTurn {
                            request_hash: request_hash.clone(),
                            turn_id: candidate_turn_id.clone(),
                            outcome: receiver,
                        },
                    );
                    Ok(Admitted::Reserved(
                        guard,
                        PendingClientTurnGuard {
                            host: self.clone(),
                            key: pending_key.clone(),
                            outcome,
                            finished: false,
                        },
                    ))
                })();
                drop(slot);
                let admitted = admitted?;
                match admitted {
                    Admitted::Done(submission) => return Ok(submission),
                    Admitted::Wait(mut pending) => {
                        if pending.outcome.borrow().is_none() {
                            let _ = pending.outcome.changed().await;
                        }
                        return if *pending.outcome.borrow() == Some(true) {
                            Ok(TurnSubmission::Existing(pending.turn_id))
                        } else {
                            Err(anyhow!("the original submission failed before admission"))
                        };
                    }
                    Admitted::Queued { busy, lifts_pause } => {
                        self.emit_queued(session_id);
                        if let Some(session) = store.get_chat_session(session_id)? {
                            self.emit(ChatEvent::ChatSession {
                                session: Box::new(session_json(&session, busy)),
                            });
                        }
                        if lifts_pause {
                            self.kick_queue(session_id.to_string(), Duration::ZERO);
                        }
                        return Ok(TurnSubmission::Queued(client_turn_id));
                    }
                    Admitted::Reserved(guard, pending) => (guard, Some(pending)),
                }
            }
        };
        session = store
            .get_chat_session(session_id)?
            .ok_or_else(|| anyhow!("chat session not found"))?;
        if lifted_pause {
            self.emit_session(Some(session.clone())).await;
        }
        let reset_codex_model = if overrides.clear_model
            && agents::agent(&session.harness)
                .is_some_and(|agent| agent.spec().caps.model_in_thread)
        {
            match session.native_session_id.as_deref() {
                Some(native_id) => {
                    session.model.is_some()
                        || TurnsDb(&store)
                            .chat_native_thread_has_named_model(session_id, native_id)?
                }
                None => false,
            }
        } else {
            false
        };
        if replace_settings {
            self.persist_recovery_settings(&store, &mut session, &overrides, None)?;
        }
        if overrides.clear_model && session.model.is_some() {
            ChatsDb(&store).set_chat_session_model(&session.id, None)?;
            session.model = None;
        }
        if let Some(model) = overrides.model.filter(|m| !m.is_empty()) {
            if session.model.as_deref() != Some(model.as_str()) {
                ChatsDb(&store).set_chat_session_model(&session.id, Some(&model))?;
                session.model = Some(model);
            }
        }
        if session
            .model
            .as_deref()
            .is_none_or(|model| !agents::concrete_model(model))
            && !overrides.clear_model
        {
            let payload = self.harnesses.lock().unwrap().clone();
            let native = native_harness(&store, &session)?
                .and_then(|(agent, configuration)| {
                    agent.native_config()?.options(&configuration).model
                })
                .filter(|model| agents::concrete_model(model));
            let recovered = match (payload.as_ref(), session.native_session_id.as_deref()) {
                (Some(payload), Some(id)) if native.is_none() => {
                    agents::native_chats::selection_model(
                        payload,
                        &session.harness,
                        session.profile_id.as_deref(),
                        id,
                    )?
                }
                _ => None,
            };
            let model = native.or(recovered).or_else(|| {
                payload.as_ref().and_then(|payload| {
                    agents::catalog_default(
                        payload,
                        &session.harness,
                        session.profile_id.as_deref(),
                    )
                })
            });
            ChatsDb(&store).set_chat_session_model(&session.id, model.as_deref())?;
            session.model = model;
        }
        if let Some(tier) = overrides.service_tier.filter(|tier| !tier.is_empty()) {
            if session.service_tier.as_deref() != Some(tier.as_str()) {
                ChatsDb(&store).set_chat_session_service_tier(&session.id, Some(&tier))?;
                session.service_tier = Some(tier);
            }
        }
        if let Some(requested_mode) = overrides.permission_mode.filter(|m| !m.is_empty()) {
            let mut changes = self.permission_changes.lock().unwrap();
            let current = store
                .get_chat_session(session_id)?
                .ok_or_else(|| anyhow!("chat session not found"))?;
            let (revision, mode) = resolve_permission_change(
                &changes,
                session_id,
                requested_mode,
                overrides.permission_revision,
            );
            if current.permission_mode.as_deref() != Some(mode.as_str()) {
                ChatsDb(&store).set_chat_session_permission_mode(&session.id, &mode)?;
            }
            session.permission_mode = Some(mode.clone());
            changes.insert(session_id.to_string(), (revision, mode));
        }
        let effective_permission = agents::harness_options(&session.harness).and_then(|options| {
            options.effective_permission_id(session.permission_mode.as_deref())
        });
        if session.permission_mode != effective_permission {
            if let Some(mode) = effective_permission.as_deref() {
                ChatsDb(&store).set_chat_session_permission_mode(&session.id, mode)?;
            }
            session.permission_mode = effective_permission;
        }
        if let Some(requested_plan_mode) = overrides.plan_mode {
            let mut changes = self.plan_changes.lock().unwrap();
            let current = store
                .get_chat_session(session_id)?
                .ok_or_else(|| anyhow!("chat session not found"))?;
            let (revision, plan_mode) = resolve_plan_change(
                &changes,
                session_id,
                requested_plan_mode,
                overrides.plan_revision,
            );
            let reset_pending = !plan_mode
                && agents::agent(&current.harness)
                    .is_some_and(|agent| agent.spec().caps.plan_reset)
                && (current.plan_mode || current.plan_reset_pending);
            if current.plan_mode != plan_mode || current.plan_reset_pending != reset_pending {
                ChatsDb(&store).set_chat_session_plan_state(
                    &session.id,
                    plan_mode,
                    reset_pending,
                )?;
            }
            session.plan_mode = plan_mode;
            session.plan_reset_pending = reset_pending;
            changes.insert(session_id.to_string(), (revision, plan_mode));
        }
        let has_messages = ChatsDb(&store).has_chat_messages(session_id)?;
        let starts_session = is_initial_chat_message(transcript_text.as_deref(), has_messages)
            || (has_annotations && !has_messages);
        let project = store
            .get_local_project(&session.project_id)?
            .ok_or_else(|| anyhow!("project not found"))?;
        if let Some(level) = overrides.reasoning_level.filter(|l| !l.is_empty()) {
            if session.reasoning_level.as_deref() != Some(level.as_str()) {
                ChatsDb(&store).set_chat_session_reasoning_level(&session.id, &level)?;
                session.reasoning_level = Some(level);
            }
        }
        if session.archived && !flag_wake {
            TurnsDb(&store).set_chat_session_archived(&session.id, false)?;
            session.archived = false;
        }
        let saved_images = images.resolve()?;
        let display_text = orx
            .first()
            .map(|orx| orx.text.as_str())
            .or(transcript_text.as_deref())
            .unwrap_or(&text);
        let mut title_seed = None;
        if session.title.is_none() {
            let titled_text = if saved_images.is_empty() {
                std::borrow::Cow::Borrowed(display_text)
            } else {
                without_attachment_tokens(display_text)
            };
            let first_line = titled_text
                .lines()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("")
                .trim();
            title_seed = (!first_line.is_empty()).then(|| titled_text.to_string());
            let mut title: String = first_line.chars().take(64).collect();
            if first_line.chars().count() > 64 {
                title = title.trim_end().to_string();
                title.push('…');
            }
            if title.is_empty() && !saved_images.is_empty() {
                title = saved_images
                    .iter()
                    .find(|a| {
                        !is_picture_ext(a.file_name.rsplit_once('.').map_or("", |(_, ext)| ext))
                    })
                    .map(|a| a.display_name.chars().take(64).collect())
                    .unwrap_or_else(|| "Image".into());
            }
            if !title.is_empty() {
                ChatsDb(&store).set_chat_session_title(&session.id, &title, "fallback")?;
                session.title = Some(title);
            }
        }

        let parts = transcript_parts(display_text, &orx, &saved_images, &transcript_annotations);
        let user_msg = if !record_user_message || parts.is_empty() {
            None
        } else {
            Some(WireMessage {
                id: format!("msg_{}", uuid::Uuid::new_v4()),
                role: "user".into(),
                parts,
                created_at: now_ms(),
                completed_at: None,
                parent_id: session.active_leaf_id.clone(),
            })
        };

        let shell_context = shell_context(&pending_shell_exchanges(
            &store,
            session.active_leaf_id.as_deref(),
        )?);
        let mut worktree = existing_worktree(&store, &project, &session.id)?;
        if prepared_input.is_none() && orx.is_empty() {
            for message in &messages {
                worktree =
                    prepare_project_slash_worktree(&project, &message.text, &session.id, worktree)
                        .await;
            }
        }
        let message_ref = user_msg
            .as_ref()
            .filter(|_| {
                orx.is_empty()
                    && !messages
                        .iter()
                        .any(|m| m.text.trim_start().starts_with('/'))
            })
            .map(|message| delegation::message_ref(&message.id));
        let mut turn_text = prepared_input.unwrap_or_else(|| {
            let mut expanded = contextualize_messages(messages, |text| {
                if orx.is_empty() {
                    let text = expand_slash_skills(
                        &project,
                        text,
                        Some(&session.harness),
                        worktree.as_deref(),
                    );
                    delegation::expand_refs(&store, &text).unwrap_or(text)
                } else {
                    text.to_string()
                }
            });
            if let Some(message_ref) = message_ref {
                expanded = format!("{message_ref}\n{expanded}");
            }
            with_turn_context(
                session.goal.as_deref(),
                (self.demo_turn_context)(&project.id),
                shell_context.as_deref(),
                expanded,
            )
        });
        append_attached_files(&mut turn_text, &saved_images);

        let turn_id = candidate_turn_id;
        let assistant_message_id = format!("msg_{}", uuid::Uuid::new_v4());
        let created_at = now_ms();
        let stored_user = user_msg
            .as_ref()
            .map(|message| -> Result<StoredChatMessage> {
                Ok(StoredChatMessage {
                    id: message.id.clone(),
                    session_id: session.id.clone(),
                    role: message.role.clone(),
                    parts_json: serde_json::to_value(&message.parts)?,
                    created_at: message.created_at,
                    completed_at: message.completed_at,
                    parent_id: message.parent_id.clone(),
                    base_native_session_id: session.native_session_id.clone(),
                    result_native_session_id: None,
                    result_native_message_id: None,
                    native_harness: Some(session.harness.clone()),
                })
            })
            .transpose()?;
        let delivery = if continuation {
            DeliveryState::Accepted
        } else {
            DeliveryState::NotSent
        };
        let mut turn = StoredChatTurn {
            id: turn_id.clone(),
            session_id: session.id.clone(),
            user_message_id: user_msg.as_ref().map(|message| message.id.clone()),
            assistant_message_id: assistant_message_id.clone(),
            client_turn_id,
            request_hash,
            prepared_input: turn_text.clone(),
            flag_input,
            settings_json: serde_json::to_value(&TurnOverrides {
                model: session.model.clone(),
                clear_model: reset_codex_model,
                service_tier: session.service_tier.clone(),
                permission_mode: session.permission_mode.clone(),
                permission_revision: None,
                plan_mode: agents::agent(&session.harness)
                    .is_some_and(|agent| {
                        (agent.spec().options)().plan_activation
                            == Some(agents::PlanActivation::Command)
                    })
                    .then_some(session.plan_mode),
                plan_revision: None,
                reasoning_level: session.reasoning_level.clone(),
            })?,
            state: "preparing".into(),
            delivery_state: delivery.as_str().into(),
            attempt_count: 0,
            next_retry_at: None,
            error_kind: None,
            error_message: None,
            recovery_action: None,
            recovered_by_turn_id: None,
            created_at,
            updated_at: created_at,
        };
        let delegator = store
            .delegation(session_id)
            .ok()
            .and_then(|delegation| delegation.parent);
        let Some(launching) = self
            .turns
            .admit(session_id)
            .await
            .launching(guard, &turn_id)
            .await
        else {
            return Ok(TurnSubmission::NotStarted);
        };
        let prepared = (|| -> Result<Prepared<_, _>> {
            let guard = launching.reservation();
            let submission = {
                let tx = store.begin_immediate()?;
                let mut flags = if flag_wake {
                    RunsDb(&store).admit_flag_wakes(session_id, &turn.client_turn_id, now_ms())?
                } else {
                    Vec::new()
                };
                if flag_wake && flags.is_empty() {
                    tx.commit()?;
                    None
                } else {
                    if !continuation && turn.flag_input.is_none() {
                        if let Some(current) = store.get_chat_session(session_id)? {
                            flags.extend(runs::flags::carry_cut_flags(
                                &store,
                                &current,
                                &turn.client_turn_id,
                                created_at,
                            )?);
                        }
                    }
                    if !flags.is_empty() {
                        turn.flag_input =
                            Some(runs::flags::batch_text(flags.iter().map(String::as_str)));
                    }
                    let start = guard
                        .prepare(
                            &store,
                            &session,
                            project,
                            &turn,
                            WireMessage {
                                id: assistant_message_id,
                                role: "assistant".into(),
                                parts: Vec::new(),
                                created_at: now_ms(),
                                completed_at: None,
                                parent_id: None,
                            },
                        )?
                        .delivering(delivery, continuation);
                    let admitted = TurnsDb(&store).append_chat_turn(stored_user.as_ref(), &turn)?;
                    if matches!(admitted, ChatTurnAdmission::Inserted) {
                        if let Some(previous) = previous_flag_turn {
                            RunsDb(&store).reattach_flag_wakes(
                                session_id,
                                &previous,
                                &turn.client_turn_id,
                            )?;
                        }
                        tx.commit()?;
                    }
                    Some((start, admitted))
                }
            };
            let Some((start, admitted)) = submission else {
                return Ok(Prepared::Skip(Ok(TurnSubmission::NotStarted)));
            };
            match admitted {
                ChatTurnAdmission::Inserted => {}
                ChatTurnAdmission::Existing(existing) => {
                    if let Some(pending) = pending_client_turn.take() {
                        pending.finish();
                    }
                    return Ok(Prepared::Skip(Ok(TurnSubmission::Existing(existing.id))));
                }
                ChatTurnAdmission::Conflict => {
                    return Ok(Prepared::Skip(Err(client_turn_conflict())));
                }
            }
            if let Some(pending) = pending_client_turn.take() {
                pending.finish();
            }
            if starts_session {
                account::telemetry::capture(account::telemetry::Event::ChatSessionStarted {
                    harness: &session.harness,
                });
            }
            if let Some(user_msg) = user_msg.as_ref() {
                self.emit(TurnEvent::message(user_msg, &session.id));
            }
            let _ = TurnsDb(&store).touch_chat_session(&session.id);
            let session = store
                .get_chat_session(&session.id)
                .ok()
                .flatten()
                .unwrap_or(session);
            self.emit(ChatEvent::ChatSession {
                session: Box::new(session_json(&session, true)),
            });
            guard.announce(delegator);
            let title = title_seed.map(|seed| {
                (
                    start.session_id().to_string(),
                    start.harness().to_string(),
                    seed,
                    start.model().map(str::to_string),
                    start.profile().map(str::to_string),
                )
            });
            Ok(Prepared::Launch(Box::new(start), title))
        })();
        let (start, title) = match prepared {
            Ok(Prepared::Launch(start, title)) => (start, title),
            Ok(Prepared::Skip(submission)) => {
                launching.skip().await;
                return submission;
            }
            Err(error) => {
                drop(launching);
                return Err(error);
            }
        };
        let launched = launching.launch(*start)?;
        if let Some((sid, harness, seed, model, profile)) = title {
            self.spawn_title_generation(sid, harness, seed, model, profile);
        }
        Ok(launched.map_or(TurnSubmission::NotStarted, TurnSubmission::Started))
    }

    pub(crate) async fn stop_delegates(self: &Arc<Self>, id: &str) -> Result<Vec<String>> {
        let store = Store::open()?;
        let mut stopped = Vec::new();
        let mut parents = vec![id.to_string()];
        while let Some(parent) = parents.pop() {
            for child in ChatsDb(&store).chat_delegates_of(&parent)? {
                let interrupted = self.turns.stop(&child, Stop::Hold).await?;
                if interrupted {
                    news::mark_told(&store, self.leases(), &parent, &child)?;
                }
                if interrupted || interrupt_background(&child).await {
                    stopped.push(child.clone());
                }
                parents.push(child);
            }
        }
        Ok(stopped)
    }

    pub(crate) async fn interrupt_by_user(self: &Arc<Self>, session_id: &str) -> Result<()> {
        ChatsDb(&Store::open()?).pause_chat(session_id)?;
        if !self.turns.stop(session_id, Stop::User).await? {
            self.stop_delegates_of_stopped(session_id).await;
        }
        self.emit_session(Store::open()?.get_chat_session(session_id)?)
            .await;
        Ok(())
    }

    pub(crate) fn stop_delegates_of_stopped<'a>(
        self: &'a Arc<Self>,
        session_id: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            if let Err(error) = self.stop_delegates(session_id).await {
                eprintln!("orx up: delegates of {session_id} not stopped: {error}");
            }
        })
    }

    pub(crate) async fn respond(self: &Arc<Self>, mut req: PromptAnswer) -> Result<()> {
        let gate = self.turns.permissions().respond_lock(&req.session_id).await;
        let _gate = gate.lock().await;

        let session = Store::open()?
            .get_chat_session(&req.session_id)?
            .ok_or_else(|| anyhow!("chat session not found"))?;
        let Some(prompt) = unresolved_prompt(&req.session_id, &req.prompt_id)? else {
            if let Some(native) = session_harness(&session.harness, &session.id)
                .as_deref()
                .and_then(|agent| agent.native_config())
            {
                native.missing_prompt()?;
            }
            return Ok(());
        };
        if prompt.kind == "env" {
            return self.answer_env_request(session, prompt, req).await;
        }
        if prompt.kind == "instructions" {
            return self.answer_instructions(session, prompt, req).await;
        }
        if prompt.kind == "swarm_setup" {
            if req.from.is_some() {
                return Err(anyhow!(
                    "Only the user can approve or decline a swarm setup."
                ));
            }
            if !req.approve {
                let told = "The user declined the proposed Swarm setup.";
                let _ = self
                    .steer_message(
                        &session.id,
                        format!("{ORX_MESSAGE_PREFIX}{told}"),
                        TurnOverrides::default(),
                        Vec::new(),
                        Vec::new(),
                        None,
                        Some(OrxDisplay {
                            text: told.into(),
                            source: OrxSource {
                                kind: OrxKind::Message,
                                from: None,
                                status: None,
                                post_ids: Vec::new(),
                            },
                        }),
                    )
                    .await;
            }
            self.turns.permissions().settle(&req);
            return Ok(());
        }
        if prompt.kind == "permission"
            && first_unresolved_permission_id(&req.session_id)?.as_deref()
                != Some(req.prompt_id.as_str())
        {
            return Err(anyhow!("another approval must be answered before this one"));
        }
        if let Some(mode) = req.resume_mode.as_deref() {
            if agents::harness_options(&session.harness)
                .and_then(|options| options.permission_mode(mode))
                .is_none()
            {
                return Err(anyhow!("invalid resume mode for the selected agent"));
            }
        }
        let harness = session_harness(&session.harness, &session.id)
            .ok_or_else(|| anyhow!("unknown agent: {}", session.harness))?;

        let action = self
            .turns
            .permissions()
            .answer(harness.as_ref(), &session, &prompt, &req)
            .await?;
        ensure_annotation_answer_display(&prompt, &mut req);

        // Each arm delivers the answer FIRST and only then marks the card
        // resolved (`resolve_prompt_card`). The old order (resolve, then
        // deliver) had a stranding failure mode: if `send_message` was
        // rejected — e.g. the session was still busy because a held bridge
        // request kept the turn alive — the card was already read-only but
        // the answer was dropped, leaving no recourse but an interrupt.
        // Resolving after a successful delivery keeps a failed answer
        // retryable: nothing has been mutated, the card is still actionable.
        // (The resolve itself is best-effort — see `resolve_prompt_card`.)
        match action {
            ResumeAction::SendMessage {
                text,
                mode,
                plan_mode,
            } => {
                if prompt.native_id.is_some()
                    && self.turns.state().occupied(&req.session_id).await.is_some()
                {
                    self.turns.stop(&req.session_id, Stop::Cancel).await?;
                }
                let overrides = TurnOverrides {
                    model: None,
                    clear_model: false,
                    service_tier: None,
                    permission_mode: mode.and_then(|mode| {
                        agents::harness_options(&session.harness)
                            .and_then(|options| options.permission_id_for_mode(mode))
                    }),
                    permission_revision: None,
                    plan_mode,
                    plan_revision: None,
                    reasoning_level: None,
                };
                let transcript = match prompt.kind.as_str() {
                    "plan" | "permission" => Some(req.note.clone().unwrap_or_default()),
                    "question" if !req.annotations.is_empty() => {
                        let answer = req.plain_answer_text();
                        Some(if answer.is_empty() {
                            "Asked about selected text".to_string()
                        } else {
                            answer
                        })
                    }
                    _ => None,
                };
                let (text, shown) = req.as_written(text);
                self.send_message_showing(
                    &req.session_id,
                    SendTurnRequest {
                        messages: vec![AnnotatedText {
                            text,
                            annotations: Vec::new(),
                        }],
                        prepared_input: None,
                        replace_settings: false,
                        transcript: TranscriptDisplay {
                            text: transcript,
                            annotations: Some(req.annotations.clone()),
                            orx: shown.into_iter().collect(),
                            record_user_message: true,
                        },
                        overrides,
                        images: TurnAttachments::Attached(Vec::new()),
                        admission: TurnAdmission::RejectIfBusy,
                        client_turn_id: None,
                        request_hash: None,
                        continuation: false,
                    },
                )
                .await?;
                let mut prompt_echo = req;
                prompt_echo.annotations.clear();
                self.turns.permissions().settle(&prompt_echo);
                Ok(())
            }
            ResumeAction::Handled { plan_mode } => {
                if let Some(plan_mode) = plan_mode {
                    self.set_plan_mode(&req.session_id, plan_mode).await?;
                }
                self.turns.permissions().settle(&req);
                if prompt.native_id.is_some()
                    && req.from.is_some()
                    && agents::agent(&session.harness)
                        .is_some_and(|agent| agent.spec().caps.steering)
                {
                    let (text, shown) = req.as_written(req.plain_answer_text());
                    self.steer_message(
                        &req.session_id,
                        text,
                        TurnOverrides::default(),
                        Vec::new(),
                        Vec::new(),
                        None,
                        shown,
                    )
                    .await?;
                }
                Ok(())
            }
            ResumeAction::Nothing => {
                self.turns.permissions().settle(&req);
                if let Ok(Some(session)) = Store::open()?.get_chat_session(&req.session_id) {
                    self.emit(ChatEvent::ChatSession {
                        session: Box::new(session_json(&session, false)),
                    });
                }
                Ok(())
            }
        }
    }

    pub(crate) async fn session_json(
        &self,
        session: &StoredChatSession,
        busy: bool,
    ) -> ChatSessionView {
        let mut value = session_json(session, busy);
        if let Some(payload) = self.harnesses.lock().unwrap().clone() {
            project_model(&mut value, session, &payload);
        }
        value
    }

    pub fn leases(&self) -> &system::lease::Leases {
        &self.lease_gate.leases
    }

    pub fn agent_token(&self, session_id: &str) -> String {
        self.env.agent_token(session_id)
    }

    pub async fn emit_session(
        &self,
        session: Option<StoredChatSession>,
    ) -> Option<StoredChatSession> {
        let session = session?;
        let busy = self.turns.state().occupied(&session.id).await.is_some();
        self.emit(ChatEvent::ChatSession {
            session: Box::new(self.session_json(&session, busy).await),
        });
        if self.turns.steering().live(&session.id).is_some()
            && self
                .queued
                .lock()
                .unwrap()
                .get(&session.id)
                .is_some_and(|q| !q.is_empty())
        {
            self.emit_queued(&session.id);
        }
        Some(session)
    }

    pub(crate) async fn delete_session(self: &Arc<Self>, session_id: &str) -> Result<()> {
        let deleting = self
            .begin_session_delete(session_id)
            .ok_or_else(|| anyhow!("session deletion is already in progress"))?;
        let mut preserved_companion_id: Option<String> = None;
        if let Some(swarm) = ChatsDb(&Store::open()?).get_swarm_by_session(session_id)? {
            let (members, companion_id) = {
                let _dispatch_guard = crate::swarm::lock_swarm_dispatch().await;
                let store = Store::open()?;
                let fresh_swarm = TurnsDb(&store).get_swarm(&swarm.id)?.unwrap_or(swarm);
                let members = ChatsDb(&store).list_swarm_members(&fresh_swarm.id)?;
                let member_ids: Vec<String> = members.iter().map(|m| m.id.clone()).collect();
                ChatsDb(&store).update_swarm_status(
                    &fresh_swarm.id,
                    "stopped",
                    Some("Swarm deleted."),
                )?;
                if matches!(fresh_swarm.status.as_str(), "running" | "paused") {
                    account::telemetry::capture(account::telemetry::Event::SwarmEnded {
                        reason: "deleted",
                        duration_ms: system::now_ms().saturating_sub(fresh_swarm.started_at),
                        members: members.len(),
                    });
                }
                crate::swarm::forget_swarm_runtime(&fresh_swarm.id, &member_ids);
                (members, fresh_swarm.companion_session_id)
            };
            preserved_companion_id = companion_id;
            for member in members {
                Box::pin(self.delete_session(&member.session_id)).await?;
            }
        }
        for side_chat in ChatsDb(&Store::open()?).side_chats_of(session_id)? {
            Box::pin(self.delete_session(&side_chat)).await?;
        }
        (self.session_teardown)(session_id).await;
        self.clear_queue(session_id)?;
        deleting.end_chat().await;
        self.recovery_locks.lock().await.remove(session_id);
        self.submission_locks.lock().await.remove(session_id);
        self.queue_dispatch_cancelled
            .lock()
            .unwrap()
            .remove(session_id);
        self.queue_dispatch_suppressed
            .lock()
            .unwrap()
            .remove(session_id);
        self.queue_dispatch_in_flight
            .lock()
            .unwrap()
            .remove(session_id);
        self.pending_client_turns
            .lock()
            .unwrap()
            .retain(|(queued_session_id, _), _| queued_session_id != session_id);
        let store = Store::open()?;
        let native_deletion = ChatsDb(&store).lock_native_deletion()?;
        let session = store.get_chat_session(session_id)?;
        let worktree_owner = store.chat_worktree_owner(session_id)?;
        Self::purge_native_history(&[session_id.to_string()]).await?;
        ChatsDb(&store).delete_chat_session(self.leases(), session_id)?;
        drop(native_deletion);
        agents::end_session(session_id, EndReason::Deleted).await;
        self.emit(ChatEvent::ChatSessionDeleted {
            session_id: session_id.to_string(),
        });
        if let Some(companion_id) = preserved_companion_id {
            if let Ok(Some(preserved)) = store.get_chat_session(&companion_id) {
                self.emit_session(Some(preserved)).await;
            }
        }
        if let Some(session) = session {
            cleanup_session_transcript_artifacts(&session.id);
            if worktree_owner == session_id {
                if let Ok(Some(project)) = store.get_local_project(&session.project_id) {
                    cleanup_session_worktree(&project, session_id);
                }
            }
        }
        Ok(())
    }

    pub(crate) async fn purge_native_history(session_ids: &[String]) -> Result<()> {
        let session_ids = session_ids.to_vec();
        tokio::task::spawn_blocking(move || {
            Self::purge_native_history_blocking(&Store::open()?, &session_ids)
        })
        .await?
    }

    pub(crate) fn purge_native_history_blocking(
        store: &Store,
        session_ids: &[String],
    ) -> Result<()> {
        let (ids, retained) = ChatsDb(store).native_sessions_for_deletion(
            session_ids,
            agents::native_chats::SHARED_DATABASE_HARNESSES,
        )?;
        agents::native_chats::delete_shared_sessions(&ids, &retained)?;
        let harnesses = agents::builtin_agents().map(|agent| agent.spec().id.as_ref());
        let (ids, _) = ChatsDb(store).native_sessions_for_deletion(session_ids, &harnesses)?;
        agents::delete_isolated_sessions(&ids, &ChatsDb(store).native_ids_outside(session_ids)?)
    }

    pub async fn delete_project_chats(
        &self,
        store: Store,
        project: &LocalProject,
        close_terminals: impl std::future::Future<Output = ()>,
        delete_rows: impl FnOnce(&Store, &str, Option<NativePurge<'_>>) -> Result<()> + Send + 'static,
    ) -> std::result::Result<(), api::ApiError> {
        let id = project.id.clone();
        let sessions = store.list_chat_sessions_by_project(&id)?;
        let mut _session_deletions = Vec::with_capacity(sessions.len());
        for session in &sessions {
            _session_deletions.push(self.begin_session_delete(&session.id).ok_or_else(|| {
                api::bad_request("a chat session deletion is already in progress")
            })?);
        }
        close_terminals.await;
        for session in &sessions {
            self.clear_queue(&session.id)?;
            let _ = self.interrupt(&session.id).await;
            agents::end_session(&session.id, agents::contract::EndReason::Deleted).await;
        }
        let session_ids = sessions
            .iter()
            .map(|session| session.id.clone())
            .collect::<Vec<_>>();
        let swarm_dispatch = swarm::lock_swarm_dispatch().await;
        let mut ending_swarms = Vec::new();
        for swarm in ChatsDb(&store).list_project_swarms(&id)? {
            if matches!(swarm.status.as_str(), "running" | "paused") {
                let members = ChatsDb(&store).list_swarm_members(&swarm.id)?.len();
                ending_swarms.push((swarm.started_at, members));
            }
        }
        let project_id = id.clone();
        tokio::task::spawn_blocking(move || {
            let native_purge = (!session_ids.is_empty()).then(|| {
                Box::new(|| Chats::purge_native_history_blocking(&store, &session_ids))
                    as NativePurge<'_>
            });
            delete_rows(&store, &project_id, native_purge)
        })
        .await
        .map_err(|error| anyhow!("project row deletion task failed: {error}"))??;
        drop(swarm_dispatch);
        for (started_at, members) in ending_swarms {
            account::telemetry::capture(account::telemetry::Event::SwarmEnded {
                reason: "deleted",
                duration_ms: system::now_ms().saturating_sub(started_at),
                members,
            });
        }
        for session in &sessions {
            agents::end_session(&session.id, agents::contract::EndReason::Deleted).await;
            cleanup_session_transcript_artifacts(&session.id);
            cleanup_session_worktree(project, &session.id);
        }
        Ok(())
    }
}

pub type NativePurge<'a> = Box<dyn FnOnce() -> Result<()> + 'a>;

fn cleanup_session_worktree(project: &LocalProject, session_id: &str) {
    let project = project.clone();
    let session_id = session_id.to_string();
    tokio::task::spawn_blocking(move || {
        projects::remove_checkout(&project, &session_id);
    });
}

#[derive(Debug, Default)]
pub(crate) struct RecoveryOverrides {
    pub model: Option<Option<String>>,
    pub service_tier: Option<Option<String>>,
    pub permission_mode: Option<Option<String>>,
    pub plan_mode: Option<bool>,
    pub reasoning_level: Option<Option<String>>,
}

impl RecoveryOverrides {
    fn apply_to(self, settings: &mut TurnOverrides) {
        if let Some(model) = self.model {
            settings.clear_model = model.is_none();
            settings.model = model;
        }
        if let Some(service_tier) = self.service_tier {
            settings.service_tier = service_tier;
        }
        if let Some(permission_mode) = self.permission_mode {
            settings.permission_mode = permission_mode;
        }
        if let Some(plan_mode) = self.plan_mode {
            settings.plan_mode = Some(plan_mode);
        }
        if let Some(reasoning_level) = self.reasoning_level {
            settings.reasoning_level = reasoning_level;
        }
    }
}

fn message_transcript(text: &str, annotations: &[TextAnnotation]) -> TranscriptDisplay {
    TranscriptDisplay {
        text: (!annotations.is_empty()).then(|| {
            if text.trim().is_empty() {
                "Asked about selected text".to_string()
            } else {
                text.to_string()
            }
        }),
        annotations: None,
        orx: Vec::new(),
        record_user_message: true,
    }
}

fn message_request_hash(
    text: &str,
    overrides: &TurnOverrides,
    attachments: &[AttachmentRef],
    annotations: &[TextAnnotation],
) -> Result<String> {
    turn_request_hash(
        &[AnnotatedText {
            text: text.to_string(),
            annotations: annotations.to_vec(),
        }],
        &message_transcript(text, annotations),
        overrides,
        &TurnAttachments::Attached(attachments.to_vec()),
    )
}

pub(crate) fn turn_request_hash(
    messages: &[AnnotatedText],
    transcript: &TranscriptDisplay,
    overrides: &TurnOverrides,
    images: &TurnAttachments,
) -> Result<String> {
    let mut value = json!({
        "messages": messages.iter().map(|message| json!({
            "text": message.text,
            "annotations": message.annotations,
        })).collect::<Vec<_>>(),
        "transcriptText": transcript.text,
        "transcriptAnnotations": transcript.annotations,
        "settings": overrides,
        "images": images.hash_value(),
    });
    if !transcript.orx.is_empty() {
        value["orx"] = json!(transcript.orx);
    }
    let mut digest = Sha256::new();
    digest.update(serde_json::to_vec(&value)?);
    Ok(format!("{:x}", digest.finalize()))
}

pub(crate) fn list_messages(session_id: &str) -> Result<Vec<WireMessage>> {
    let store = Store::open()?;
    Ok(TurnsDb(&store)
        .list_chat_messages(session_id)?
        .iter()
        .map(stored_to_wire)
        .collect())
}

impl Chats {
    pub(crate) async fn reconcile_expired_turn_leases(self: &Arc<Self>) -> Result<()> {
        if keep::handing_off() {
            return Ok(());
        }
        let turns = self.turns.adopt(turns::Adopt::Expired).await?;
        self.resume_turns_on_their_own(turns).await;
        self.resume_persisted_queues();
        Ok(())
    }
}

async fn keep_reconciling(chat: Arc<Chats>) {
    let gate = chat.lease_gate.clone();
    let interval =
        system::clock::paced(system::lease::CHAT_TURN_LEASE_TTL + Duration::from_secs(1));
    loop {
        tokio::time::sleep(interval).await;
        if gate.moving.load(std::sync::atomic::Ordering::SeqCst) {
            continue;
        }
        let _gate = gate.lock.lock().await;
        if gate.moving.load(std::sync::atomic::Ordering::SeqCst) {
            continue;
        }
        if let Err(err) = chat.reconcile_expired_turn_leases().await {
            eprintln!("orx up: could not reconcile expired chat turns: {err}");
        }
        chat.apply_project_moves().await;
    }
}

async fn keep_delivering_news(chat: Arc<Chats>) {
    let gate = chat.lease_gate.clone();
    loop {
        tokio::time::sleep(system::clock::paced(Duration::from_secs(3))).await;
        if gate.moving.load(std::sync::atomic::Ordering::SeqCst) {
            continue;
        }
        let _data_dir_guard = gate.lock.lock().await;
        if gate.moving.load(std::sync::atomic::Ordering::SeqCst) {
            continue;
        }
        let Ok(store) = Store::open() else { continue };
        if let Err(err) = news::deliver_news(&chat, store, Some(&gate.moving)).await {
            eprintln!("orx up: news watcher: {err}");
        }
    }
}

pub fn disabled_lit_sources(
    store: &Store,
    chat: Option<&str>,
    project_id: Option<&str>,
) -> Result<Vec<String>> {
    if let Some(own) = chat
        .map(|chat| ChatsDb(store).chat_lit_sources(chat))
        .transpose()?
        .flatten()
    {
        return Ok(own);
    }
    projects::disabled_lit_sources(store, project_id)
}

pub fn import_session(
    store: &Store,
    session: &StoredChatSession,
    messages: &[StoredChatMessage],
) -> Result<()> {
    ChatsDb(store).create_chat_session(session)?;
    for message in messages {
        TurnsDb(store).upsert_chat_message(message)?;
    }
    TurnsDb(store).set_chat_session_active_leaf(&session.id, session.active_leaf_id.as_deref())
}
