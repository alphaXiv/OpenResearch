use tokio::sync::broadcast;

use super::Phase;
use crate::store::Contact;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunEvent {
    LogCollection {
        run_id: String,
    },
    Host {
        alias: String,
        root: String,
        state: super::transport::HostState,
    },
    Changed {
        run_id: String,
        phase: Phase,
        contact: Contact,
        cancelling: bool,
    },
    Notices {
        chats: Vec<String>,
    },
    FlagReview {
        run_id: String,
    },
    Grew {
        run_id: String,
        file: super::LogFile,
        len: u64,
    },
    Monitor {
        run_id: String,
        event: std::sync::Arc<serde_json::Value>,
    },
}

pub struct Bus(broadcast::Sender<RunEvent>);

impl Default for Bus {
    fn default() -> Self {
        Self::new()
    }
}

impl Bus {
    pub fn new() -> Self {
        Self(broadcast::channel(1024).0)
    }

    pub fn subscribe(&self) -> broadcast::Receiver<RunEvent> {
        self.0.subscribe()
    }

    pub fn publish(&self, event: RunEvent) {
        let _ = self.0.send(event);
    }
}
