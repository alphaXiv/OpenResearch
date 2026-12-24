use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SessionKind {
    Terminal,
    Command,
    SignIn,
    AgentSetup,
    Ssh,
    Share,
    Import,
    DataDirectoryMove,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PendingSession {
    pub kind: SessionKind,
    pub detail: Option<String>,
    pub project_id: Option<String>,
    pub project: Option<String>,
}

impl PendingSession {
    pub fn new(kind: SessionKind, detail: impl Into<Option<String>>) -> Self {
        Self {
            kind,
            detail: detail.into(),
            project_id: None,
            project: None,
        }
    }

    pub fn in_project(kind: SessionKind, project_id: &str) -> Self {
        Self {
            project_id: Some(project_id.into()),
            ..Self::new(kind, None)
        }
    }

    pub fn survives_restart(&self) -> bool {
        self.kind == SessionKind::Terminal
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PendingWrite {
    pub request: String,
    pub session_id: Option<String>,
}

enum Holder {
    Request {
        write: Option<PendingWrite>,
        since: Instant,
    },
    Session(PendingSession),
}

const LASTING: Duration = Duration::from_secs(1);

static HOLDS: Mutex<BTreeMap<u64, Holder>> = Mutex::new(BTreeMap::new());
static NEXT: AtomicU64 = AtomicU64::new(0);

#[must_use]
pub struct Hold(u64);

impl Hold {
    pub fn request(write: Option<PendingWrite>) -> Self {
        Self::register(Holder::Request {
            write,
            since: Instant::now(),
        })
    }

    pub fn session(session: PendingSession) -> Self {
        Self::register(Holder::Session(session))
    }

    fn register(holder: Holder) -> Self {
        let id = NEXT.fetch_add(1, Ordering::SeqCst);
        holds().insert(id, holder);
        Self(id)
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        holds().remove(&self.0);
    }
}

fn holds() -> std::sync::MutexGuard<'static, BTreeMap<u64, Holder>> {
    HOLDS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub fn sessions() -> Vec<PendingSession> {
    holds()
        .values()
        .filter_map(|holder| match holder {
            Holder::Session(session) => Some(session.clone()),
            Holder::Request { .. } => None,
        })
        .collect()
}

pub fn writes() -> Vec<PendingWrite> {
    writes_open_for(Duration::ZERO)
}

pub fn lasting_writes() -> Vec<PendingWrite> {
    writes_open_for(LASTING)
}

fn writes_open_for(least: Duration) -> Vec<PendingWrite> {
    holds()
        .values()
        .filter_map(|holder| match holder {
            Holder::Request { write, since } if since.elapsed() >= least => write.clone(),
            Holder::Request { .. } | Holder::Session(_) => None,
        })
        .collect()
}

pub fn is_empty() -> bool {
    holds().is_empty()
}
