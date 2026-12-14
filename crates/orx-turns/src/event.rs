use schemars::JsonSchema;
use serde::Serialize;
use serde_json::{json, Value};

use crate::chat::ChatSession;
use crate::harness::api::{ContextUsage, OrxSource, WireMessage};
use crate::harness::HarnessAuthState;

#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(tag = "event", content = "data")]
pub enum UiEvent {
    #[serde(rename = "chat.message")]
    ChatMessage(MessageEvent),
    #[serde(rename = "chat.session")]
    ChatSession { session: Box<ChatSession> },
    #[serde(rename = "chat.session.deleted", rename_all = "camelCase")]
    ChatSessionDeleted { session_id: String },
    #[serde(rename = "chat.busy", rename_all = "camelCase")]
    ChatBusy { session_id: String, busy: bool },
    #[serde(rename = "chat.background", rename_all = "camelCase")]
    ChatBackground { session_id: String },
    #[serde(rename = "chat.usage", rename_all = "camelCase")]
    ChatUsage {
        session_id: String,
        usage: Option<ContextUsage>,
    },
    #[serde(rename = "chat.branch", rename_all = "camelCase")]
    ChatBranch {
        session_id: String,
        active_leaf_id: Option<String>,
    },
    #[serde(rename = "chat.queued")]
    ChatQueued(QueuedList),
    #[serde(rename = "chat.report", rename_all = "camelCase")]
    ChatReport {
        session_id: String,
        report: Option<ReportView>,
    },
    #[serde(rename = "chat.sidebar")]
    ChatSidebar(Value),
    #[serde(rename = "chat.runs")]
    ChatRuns {},
    #[serde(rename = "swarm.updated", rename_all = "camelCase")]
    SwarmUpdated {
        swarm_id: String,
        session_id: String,
        project_id: String,
        status: String,
    },
    #[serde(rename = "harness.auth", rename_all = "camelCase")]
    HarnessAuth {
        #[schemars(with = "orx_system::ids::HarnessId")]
        harness: &'static str,
        auth_state: HarnessAuthState,
    },
    #[serde(rename = "harness.catalog")]
    HarnessCatalog {},
    #[serde(rename = "usage.changed")]
    UsageChanged {},
    #[serde(rename = "resync.required")]
    ResyncRequired {},
    #[serde(rename = "datadir.move.progress")]
    DataDirMoveProgress(orx_system::data_dir::MoveProgress),
    #[serde(rename = "datadir.move.done")]
    DataDirMoveDone(orx_system::data_dir::MoveOutcome),
    #[serde(rename = "datadir.move.error")]
    DataDirMoveError { error: String },
    #[serde(rename = "overleaf.pulled", rename_all = "camelCase")]
    OverleafPulled {
        key: String,
        project_id: String,
        session_id: Option<String>,
        paths: Vec<String>,
    },
    #[serde(rename = "overleaf.live")]
    OverleafLive {
        key: String,
        status: crate::overleaf_live::Status,
    },
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MessageEvent {
    pub session_id: String,
    pub message: WireMessage,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct QueuedList {
    pub session_id: String,
    pub items: Vec<QueuedItem>,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(rename = "QueuedMessage")]
pub struct QueuedItem {
    pub id: String,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(extend("x-nullable" = true))]
    pub orx: Option<Option<OrxSource>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(extend("x-nullable" = true))]
    pub plan_mode: Option<Option<bool>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_steer: Option<bool>,
    pub dispatch_state: DispatchState,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(extend("x-nullable" = true))]
    pub next_retry_at: Option<Option<i64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(extend("x-nullable" = true))]
    pub error: Option<Option<String>>,
}

#[derive(Clone, Copy, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum DispatchState {
    Queued,
    Retrying,
    Blocked,
    Steering,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(rename = "ChatReport")]
pub struct ReportView {
    pub body: Option<String>,
    pub version: Option<i64>,
    pub read: bool,
    pub updated_at: Option<i64>,
    pub enabled: bool,
    pub writing: bool,
    pub error: Option<ReportError>,
    pub needs_model: Option<NeedsModel>,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct ReportError {
    pub message: String,
    pub at: Option<i64>,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct NeedsModel {
    pub same: bool,
}

impl From<crate::overleaf_live::Event> for UiEvent {
    fn from(event: crate::overleaf_live::Event) -> Self {
        use crate::overleaf_live::Event;
        match event {
            Event::Pulled {
                key,
                project_id,
                session_id,
                paths,
            } => Self::OverleafPulled {
                key,
                project_id,
                session_id,
                paths,
            },
            Event::Live { key, status } => Self::OverleafLive { key, status },
        }
    }
}

impl UiEvent {
    pub fn into_parts(self) -> (String, Value) {
        parts(&self)
    }
}

pub fn parts(event: &impl Serialize) -> (String, Value) {
    let mut event = json!(event);
    let name = event["event"].as_str().unwrap_or_default().to_owned();
    (name, event["data"].take())
}
