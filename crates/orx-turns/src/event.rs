use schemars::JsonSchema;
use serde::Serialize;
use serde_json::{json, Value};

use crate::harness::HarnessAuthState;

#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(tag = "event", content = "data")]
pub enum UiEvent {
    #[serde(rename = "chat.message")]
    ChatMessage(Value),
    #[serde(rename = "chat.session")]
    ChatSession { session: Value },
    #[serde(rename = "chat.session.deleted", rename_all = "camelCase")]
    ChatSessionDeleted { session_id: String },
    #[serde(rename = "chat.busy", rename_all = "camelCase")]
    ChatBusy { session_id: String, busy: bool },
    #[serde(rename = "chat.background", rename_all = "camelCase")]
    ChatBackground { session_id: String },
    #[serde(rename = "chat.usage", rename_all = "camelCase")]
    ChatUsage { session_id: String, usage: Value },
    #[serde(rename = "chat.branch", rename_all = "camelCase")]
    ChatBranch {
        session_id: String,
        active_leaf_id: Option<String>,
    },
    #[serde(rename = "chat.queued")]
    ChatQueued(Value),
    #[serde(rename = "chat.report", rename_all = "camelCase")]
    ChatReport { session_id: String, report: Value },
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
