use schemars::JsonSchema;
use serde::Serialize;
use serde_json::Value;

use tokio::sync::broadcast;

use crate::local::chat::ChatEvent;
use crate::local::datadir::{MoveOutcome, MoveProgress};
use agents::api::{ContextUsage, WireMessage};
use agents::HarnessAuthState;
use turns::TurnEvent;

#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(tag = "event", content = "data")]
pub enum UiEvent {
    #[serde(rename = "resync.required")]
    ResyncRequired {},
    #[serde(rename = "run.updated")]
    RunUpdated { run: crate::commands::up::ApiRun },
    #[serde(rename = "run.monitor")]
    RunMonitor(Value),
    #[serde(rename = "run.log", rename_all = "camelCase")]
    RunLog {
        run_id: String,
        data_base64: String,
        offset: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        generation: Option<String>,
    },
    #[serde(rename = "experiment.updated")]
    ExperimentUpdated { experiment: store::LocalExperiment },
    #[serde(rename = "project.updated")]
    ProjectUpdated {
        project: Box<crate::commands::up::ProjectView>,
    },
    #[serde(rename = "files.updated", rename_all = "camelCase")]
    FilesUpdated { project_id: String },
    #[serde(rename = "host.updated")]
    HostUpdated(crate::commands::up::api_v2::HostView),
    #[serde(rename = "chat.runs")]
    ChatRuns {},
    #[serde(rename = "chat.session")]
    ChatSession {
        session: crate::local::chat::ChatSessionView,
    },
    #[serde(rename = "chat.session.deleted", rename_all = "camelCase")]
    ChatSessionDeleted { session_id: String },
    #[serde(rename = "chat.message", rename_all = "camelCase")]
    ChatMessage {
        session_id: String,
        message: WireMessage,
    },
    #[serde(rename = "chat.busy", rename_all = "camelCase")]
    ChatBusy { session_id: String, busy: bool },
    #[serde(rename = "chat.background", rename_all = "camelCase")]
    ChatBackground { session_id: String },
    #[serde(rename = "chat.usage", rename_all = "camelCase")]
    ChatUsage {
        session_id: String,
        usage: Option<ContextUsage>,
    },
    #[serde(rename = "chat.queued", rename_all = "camelCase")]
    ChatQueued {
        session_id: String,
        #[schemars(with = "Vec<crate::local::chat::QueuedItem>")]
        items: Vec<Value>,
    },
    #[serde(rename = "chat.branch", rename_all = "camelCase")]
    ChatBranch {
        session_id: String,
        active_leaf_id: Option<String>,
    },
    #[serde(rename = "chat.report", rename_all = "camelCase")]
    ChatReport {
        session_id: String,
        report: Option<crate::local::chat::report::ReportView>,
    },
    #[serde(rename = "chat.sidebar")]
    ChatSidebar {
        cards: Vec<SidebarCard>,
        totals: SidebarTotals,
    },
    #[serde(rename = "swarm.updated", rename_all = "camelCase")]
    SwarmUpdated {
        swarm_id: String,
        session_id: String,
        project_id: String,
        status: String,
    },
    #[serde(rename = "harness.auth", rename_all = "camelCase")]
    HarnessAuth {
        harness: String,
        auth_state: HarnessAuthState,
    },
    #[serde(rename = "harness.catalog")]
    HarnessCatalog {},
    #[serde(rename = "usage.changed")]
    UsageChanged {},
    #[serde(rename = "datadir.move.progress")]
    DataDirMoveProgress(MoveProgress),
    #[serde(rename = "datadir.move.done")]
    DataDirMoveDone(MoveOutcome),
    #[serde(rename = "datadir.move.error")]
    DataDirMoveError { error: String },
    #[serde(rename = "update.status")]
    UpdateStatus(crate::updates::UpdateStatus),
    #[serde(rename = "overleaf.live")]
    OverleafLive {
        key: String,
        status: projects::overleaf_live::Status,
    },
    #[serde(rename = "overleaf.pulled", rename_all = "camelCase")]
    OverleafPulled {
        key: String,
        project_id: String,
        session_id: Option<String>,
        paths: Vec<String>,
    },
}

impl From<TurnEvent> for UiEvent {
    fn from(event: TurnEvent) -> Self {
        match event {
            TurnEvent::ChatSession { session } => UiEvent::ChatSession { session: *session },
            TurnEvent::ChatMessage {
                session_id,
                message,
            } => UiEvent::ChatMessage {
                session_id,
                message,
            },
            TurnEvent::ChatBusy { session_id, busy } => UiEvent::ChatBusy { session_id, busy },
            TurnEvent::ChatBackground { session_id } => UiEvent::ChatBackground { session_id },
            TurnEvent::ChatUsage { session_id, usage } => UiEvent::ChatUsage { session_id, usage },
            TurnEvent::UsageChanged {} => UiEvent::UsageChanged {},
        }
    }
}

impl From<ChatEvent> for UiEvent {
    fn from(event: ChatEvent) -> Self {
        match event {
            ChatEvent::Turn(event) => event.into(),
            ChatEvent::ChatSession { session } => UiEvent::ChatSession { session: *session },
            ChatEvent::ChatSessionDeleted { session_id } => {
                UiEvent::ChatSessionDeleted { session_id }
            }
            ChatEvent::ChatQueued { session_id, items } => {
                UiEvent::ChatQueued { session_id, items }
            }
            ChatEvent::ChatBranch {
                session_id,
                active_leaf_id,
            } => UiEvent::ChatBranch {
                session_id,
                active_leaf_id,
            },
            ChatEvent::ChatReport { session_id, report } => {
                UiEvent::ChatReport { session_id, report }
            }
            ChatEvent::SwarmUpdated {
                swarm_id,
                session_id,
                project_id,
                status,
            } => UiEvent::SwarmUpdated {
                swarm_id,
                session_id,
                project_id,
                status,
            },
            ChatEvent::HarnessAuth {
                harness,
                auth_state,
            } => UiEvent::HarnessAuth {
                harness,
                auth_state,
            },
        }
    }
}

#[derive(Clone)]
pub struct UiEvents(broadcast::Sender<UiEvent>);

impl Default for UiEvents {
    fn default() -> Self {
        Self(broadcast::channel(256).0)
    }
}

impl UiEvents {
    pub fn subscribe(&self) -> broadcast::Receiver<UiEvent> {
        self.0.subscribe()
    }

    pub fn emit(&self, event: impl Into<UiEvent>) {
        let _ = self.0.send(event.into());
    }
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SidebarCard {
    pub session_id: String,
    pub session: Option<crate::commands::up::SidebarSession>,
    pub at_work: bool,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct SidebarTotals {
    pub active: i64,
    pub archived: i64,
}
