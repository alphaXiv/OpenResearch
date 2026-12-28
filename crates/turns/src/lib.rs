#![forbid(clippy::disallowed_methods, clippy::disallowed_macros)]

mod adoption;
mod answer;
mod compaction;
mod ctx;
pub mod db;
mod env;
mod git_guard;
mod interrupt;
mod launch;
mod permissions;
mod restart;
mod sink;
mod slot;
mod steer;
mod targets;

pub use crate::compaction::{Compact, ResumeCompaction};
pub use crate::ctx::TurnOverrides;
pub use crate::env::{export_to_chat_shell, AgentEnv, WAIT_MAX_SECONDS};
pub use crate::interrupt::Stop;
pub use crate::launch::interrupt_background;
pub use crate::permissions::Permissions;
pub use crate::restart::Adopt;
pub use crate::sink::{record_native_invocation, record_unowned, session_harness};
pub use crate::slot::{
    Admission, DeletionLease, Launching, Occupied, Reservation, Reserve, SlotHolder, State,
    TurnStart,
};
pub use crate::steer::{LiveSteer, Steering};

pub mod transcript {
    pub use crate::answer::{first_unresolved_permission_id, unresolved_prompt};
    pub use crate::compaction::{
        is_reseeded_compaction, COMPACTED_TOOL, COMPACT_SYSTEM_PROMPT,
        DIRECTOR_COMPACT_SYSTEM_PROMPT,
    };
    pub use crate::targets::{
        cap_tool_text, cleanup_session_transcript_artifacts, record_chat_target,
    };
    pub use crate::{stored_parts, stored_to_wire};
}

use std::collections::{HashMap, HashSet};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Weak};

use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::{broadcast, Mutex, RwLock};

use crate::adoption::Resumable;
use crate::db::{StoredChatMessage, StoredChatTurn};
use crate::permissions::{GateToken, PendingPermission};
use crate::slot::TurnState;
use crate::targets::cap_tool_parts;
use agents::contract::SessionHost;
use agents::transcript::{ContextUsage, SteerMessage, WireMessage, WirePart};
use store::{LocalProject, Store, StoredChatSession};
use system::error::Result;

pub type EnsureOffered = Box<dyn Fn(&str) -> Result<()> + Send + Sync>;

pub struct TurnsConfig {
    pub events: Box<dyn Fn(TurnEvent) + Send + Sync>,
    pub env: Arc<AgentEnv>,
    pub ensure_offered: EnsureOffered,
    pub lease_gate: LeaseGate,
    pub readonly_orx: agents::contract::ReadonlyCommand,
    pub skills_fingerprint: agents::contract::SkillsFingerprint,
    pub owners: store::Owners,
}

#[derive(Clone)]
pub struct LeaseGate {
    moving: Arc<AtomicBool>,
    lock: Arc<RwLock<()>>,
    leases: system::lease::Leases,
}

impl LeaseGate {
    pub fn new(
        leases: system::lease::Leases,
        moving: Arc<AtomicBool>,
        lock: Arc<RwLock<()>>,
    ) -> Self {
        Self {
            moving,
            lock,
            leases,
        }
    }

    pub fn moving(&self) -> bool {
        self.moving.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub async fn read(&self) -> tokio::sync::RwLockReadGuard<'_, ()> {
        self.lock.read().await
    }

    pub fn leases(&self) -> &system::lease::Leases {
        &self.leases
    }
}

pub struct Turns {
    leases: system::lease::Leases,
    observer: Weak<dyn TurnObserver>,
    forward: Box<dyn Fn(TurnEvent) + Send + Sync>,
    env: Arc<AgentEnv>,
    ensure_offered: EnsureOffered,
    readonly_orx: agents::contract::ReadonlyCommand,
    skills_fingerprint: agents::contract::SkillsFingerprint,
    owners: store::Owners,
    events: broadcast::Sender<TurnEvent>,
    slots: Mutex<HashMap<String, TurnState>>,
    durable_turns: std::sync::Mutex<HashMap<String, String>>,
    exiting: AtomicBool,
    deleting_sessions: std::sync::Mutex<HashSet<String>>,
    respond_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    msg_write: std::sync::Mutex<()>,
    prompt_answered: broadcast::Sender<String>,
    pending_permissions: std::sync::Mutex<HashMap<String, PendingPermission>>,
    permission_review_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    gate_tokens: std::sync::Mutex<HashMap<String, GateToken>>,
    bridge_prompted: std::sync::Mutex<HashSet<String>>,
    steering: std::sync::Mutex<HashMap<String, LiveSteer>>,
    resumable: std::sync::Mutex<HashMap<String, Resumable>>,
    stopped: std::sync::Mutex<HashSet<String>>,
}

impl Turns {
    pub fn start(cfg: TurnsConfig, observer: Weak<dyn TurnObserver>) -> Arc<Self> {
        let (events, _) = broadcast::channel(256);
        let turns = Arc::new(Self {
            leases: cfg.lease_gate.leases.clone(),
            observer,
            forward: cfg.events,
            env: cfg.env,
            ensure_offered: cfg.ensure_offered,
            readonly_orx: cfg.readonly_orx,
            skills_fingerprint: cfg.skills_fingerprint,
            owners: cfg.owners,
            events,
            slots: Mutex::new(HashMap::new()),
            durable_turns: std::sync::Mutex::new(HashMap::new()),
            exiting: AtomicBool::new(false),
            deleting_sessions: std::sync::Mutex::new(HashSet::new()),
            respond_locks: Mutex::new(HashMap::new()),
            msg_write: std::sync::Mutex::new(()),
            prompt_answered: broadcast::channel(16).0,
            pending_permissions: std::sync::Mutex::new(HashMap::new()),
            permission_review_locks: Mutex::new(HashMap::new()),
            gate_tokens: std::sync::Mutex::new(HashMap::new()),
            bridge_prompted: std::sync::Mutex::new(HashSet::new()),
            steering: std::sync::Mutex::new(HashMap::new()),
            resumable: std::sync::Mutex::new(HashMap::new()),
            stopped: std::sync::Mutex::new(HashSet::new()),
        });
        tokio::spawn(slot::keep_leases(Arc::downgrade(&turns), cfg.lease_gate));
        turns
    }

    fn observer(&self) -> Arc<dyn TurnObserver> {
        self.observer
            .upgrade()
            .expect("the chat host outlives its turns")
    }

    pub fn subscribe(&self) -> broadcast::Receiver<TurnEvent> {
        self.events.subscribe()
    }

    fn emit(&self, event: TurnEvent) {
        if matches!(event, TurnEvent::ChatMessage { .. }) {
            return (self.forward)(event);
        }
        (self.forward)(event.clone());
        let _ = self.events.send(event);
    }

    fn delegator(&self, store: &Store, session_id: &str) -> Option<String> {
        self.owners.chats.delegation(store, session_id).ok()?.parent
    }

    fn emit_busy(&self, session_id: &str, busy: bool, delegator: Option<String>) {
        self.emit(TurnEvent::ChatBusy {
            session_id: session_id.to_string(),
            busy,
        });
        if let Some(parent) = delegator {
            self.emit(TurnEvent::ChatBackground { session_id: parent });
        }
    }
}

#[derive(Clone, Debug)]
pub enum TurnEvent {
    ChatMessage {
        session_id: String,
        message: WireMessage,
    },
    ChatBusy {
        session_id: String,
        busy: bool,
    },
    ChatBackground {
        session_id: String,
    },
    ChatUsage {
        session_id: String,
        usage: Option<ContextUsage>,
    },
    UsageChanged {},
}

impl TurnEvent {
    pub fn message(m: &WireMessage, session_id: &str) -> Self {
        TurnEvent::ChatMessage {
            session_id: session_id.to_string(),
            message: m.clone(),
        }
    }
}

pub type SessionUpdate = Box<dyn FnOnce(bool) + Send>;

pub enum Usage {
    Limited { reset_at: i64, since: i64 },
    Succeeded { started: std::time::Instant },
}

#[derive(Clone, Copy)]
pub enum QueueQuery {
    Drains,
    Dispatching,
    Paused,
    WaitingForSignIn,
}

pub enum Release<'a> {
    One(&'a str),
    All,
    AllExcept(&'a HashSet<String>),
}

pub enum Notice<'a> {
    SlotPassed {
        session_id: &'a str,
        next: SlotHolder,
        ended: bool,
    },
    DrainQueue(&'a str),
    LeasesLost,
    StoppedByUser(&'a str),
    SignedOut(&'a str),
}

pub enum Transcript<'a> {
    Turn {
        store: &'a Store,
        session: &'a StoredChatSession,
        turn: &'a StoredChatTurn,
    },
    Recovery {
        session_id: &'a str,
        current_turn_id: &'a str,
    },
}

#[async_trait::async_trait]
pub trait TurnObserver: Send + Sync {
    async fn notify(self: Arc<Self>, notice: Notice<'_>);
    fn usage(
        self: Arc<Self>,
        account: (&agents::Harness, Option<&str>),
        model: Option<&str>,
        usage: Usage,
    );
    fn reserved(&self, session_id: &str, overrides: &mut TurnOverrides);
    fn turn_accepted(&self, turn_id: &str);
    fn queue_state(&self, session_id: &str, query: QueueQuery) -> bool;
    fn refresh_queue(&self, session_id: &str) -> Result<()>;
    fn steering_changed(&self, session_id: &str);
    fn queued_sessions(&self) -> Vec<String>;
    fn pending_steers(&self, session_id: &str) -> Vec<SteerMessage>;
    fn hold_steers(&self, session_id: &str, steers: Vec<SteerMessage>)
        -> Result<Vec<SteerMessage>>;
    fn release_steers(self: Arc<Self>, session_id: &str, which: Release<'_>);
    fn forget_steer(&self, session_id: &str, steer_id: &str);
    fn steer_consumed(&self, session_id: &str, steer_id: &str);
    fn block_steer(&self, session_id: &str, steer_id: &str, reason: &str) -> bool;
    fn session_events(
        self: Arc<Self>,
        session_id: &str,
        harness: &agents::Harness,
        project: Option<LocalProject>,
    ) -> Arc<dyn SessionHost>;
    fn session_view(&self, store: Option<&Store>, session: &StoredChatSession) -> SessionUpdate;
    async fn emit_session(&self, session: Option<StoredChatSession>);
    fn transcript(&self, which: Transcript<'_>) -> Result<String>;
    fn compacted(&self, store: &Store, session_id: &str) -> Result<()>;
}

pub fn stored_parts(m: &StoredChatMessage) -> Vec<WirePart> {
    Deserialize::deserialize(&m.parts_json).unwrap_or_else(|error| {
        eprintln!(
            "orx up: message {} of chat {} has unreadable parts, read as none: {error}",
            m.id, m.session_id
        );
        Vec::new()
    })
}

pub fn stored_to_wire(m: &StoredChatMessage) -> WireMessage {
    let mut message = WireMessage {
        id: m.id.clone(),
        role: m.role.clone(),
        parts: stored_parts(m),
        created_at: m.created_at,
        completed_at: m.completed_at,
        parent_id: m.parent_id.clone(),
    };
    for part in &mut message.parts {
        if part.id == "turn-recovery" {
            classify_turn_failure(part);
        }
    }
    cap_tool_parts(&mut message.parts);
    message
}

fn classify_turn_failure(part: &mut WirePart) {
    let Some(state) = part.state.as_mut() else {
        return;
    };
    let Some((input, message)) = state
        .input
        .as_mut()
        .and_then(Value::as_object_mut)
        .zip(state.error.as_deref())
    else {
        return;
    };
    if input.contains_key("cause") {
        return;
    }
    let kind = input.get("errorKind").and_then(Value::as_str);
    if let Some(cause) = agents::failure_cause(kind.unwrap_or_default(), message) {
        input.insert("cause".into(), json!(cause));
    }
}

fn native_recovery_context(ctx: &crate::ctx::TurnCtx, harness: &str) -> Result<Option<String>> {
    let snapshot = ctx.host.observer().transcript(Transcript::Recovery {
        session_id: &ctx.session_id,
        current_turn_id: &ctx.turn_id,
    })?;
    Ok((!snapshot.is_empty()).then(|| format!(
        "<orx-recovery-context>\nThe native {harness} session was unavailable. Continue from the saved conversation and inspect completed work before repeating actions.\n{snapshot}\n</orx-recovery-context>"
    )))
}
