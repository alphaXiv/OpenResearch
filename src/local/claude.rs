//! Persistent Claude Code host — one long-lived `claude --print --input-format
//! stream-json` child per chat session, mirroring `AgentHost`/`CodexHost`. The
//! child stays resident across turns: a stable `session_id` survives every turn,
//! stdin never closes, and each user message is one JSON line
//! (`{"type":"user","message":{"role":"user","content":[…]}}`). This replaces
//! today's spawn-per-turn + `--resume` fork (`harness/claude.rs`'s old
//! `run_turn`), whose ~3–6s of per-turn spawn/config/MCP-handshake overhead the
//! latency probe measured.
//!
//! Wire shapes were pinned live against claude CLI 2.1.197 (the echo contract
//! below re-verified on 2.1.200/2.1.212). In persistent mode `--print
//! --input-format stream-json --output-format stream-json` accepts one user
//! message per stdin line and ends each turn with a `result` event; the
//! `session_id` is stable across turns in one process, and `--resume <id>`
//! composes with stream-json input, so a crash/restart or config-change respawn
//! recovers cheaply. A `--resume` respawn can replay prior-session output
//! *before* touching the new message — including a stale `result` — so
//! `--replay-user-messages` re-emits each submitted stdin message on stdout and
//! the echo, not the send, is a turn's start boundary
//! (`harness/claude.rs`'s `belongs_to_current_turn`). The flag long predates
//! the pinned CLI version (the Claude Agent SDK's stream-json transport has
//! always passed it); a CLI without it fails loudly at spawn, never silently.
//!
//! Control requests ride the same stdin stream
//! (`{"type":"control_request","request_id":…,"request":{"subtype":…}}`) and are
//! answered by a `control_response`. Interrupts kill the child because native
//! `interrupt` gave no response.
//!
//! The child lives in a keeper (`crate::keep`), so a restarting server hands it to the next,
//! which adopts it from its owner record. Output is acknowledged only once it is durable:
//! during a turn by the turn's checkpoints, between turns once the reader has handled it, and
//! never while a segment the child started on its own is held in memory.
//!
//! Non-goals (separate tasks): MCP config isolation (`--strict-mcp-config`);
//! codex/opencode paths; the UI rendering fix.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::AsyncWriteExt;
use tokio::sync::{mpsc, oneshot, Mutex, Notify};

use crate::error::{anyhow, Result};
use crate::keep::{self, KeptHandle, KeptLines, KeptStdin};
use crate::local::agent_lifecycle::{IdlePolicy, REAPER_INTERVAL};
use crate::local::harness::claude::{
    check_full_access, claude_permission_mode, full_access, uses_permission_bridge,
    write_mcp_config, write_settings, FullAccess, CLAUDE_ENTRYPOINT,
};
use crate::local::harness::{HarnessAuthState, PermissionMode, SetupFailure};
use crate::local::native_store::NativeStore;

/// Ceiling on a control request's response wait. Control requests
/// are quick; a wedged child must never hold the respawn path for long.
const CONTROL_TIMEOUT: Duration = Duration::from_secs(10);
const TERMINATION_TIMEOUT: Duration = Duration::from_secs(5);

const STALE_AFTER: Duration = Duration::from_secs(90 * 60);

/// How long a child is kept after a background task finishes for the segment
/// reporting it to begin; the CLI starts it at once.
const TASK_REPORT_GRACE: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LifecycleStopReason {
    IdleExpired,
    IdleLimit,
    Stale,
    Exited,
}

impl LifecycleStopReason {
    fn as_str(self) -> &'static str {
        match self {
            Self::IdleExpired => "idle-expired",
            Self::IdleLimit => "idle-limit",
            Self::Stale => "stale",
            Self::Exited => "exited",
        }
    }
}

struct TurnSlot {
    sender: Option<mpsc::UnboundedSender<TurnEvent>>,
    idle_since: Instant,
    /// A turn has ended on this child, so a segment it starts with no turn
    /// listening is its own continuation rather than startup output.
    served: bool,
    /// Background tasks the child reported started and not yet finished, with
    /// their descriptions, by task id. It resumes on its own when one finishes,
    /// so it must outlive them, even one that never ends.
    background: BTreeMap<String, String>,
    /// When `background` last went from empty to not, in epoch milliseconds.
    background_since: Option<i64>,
    /// A segment the child began on its own after a turn ended, held until a
    /// turn takes it; each line with the output offset after it.
    unclaimed: Option<Vec<(Value, u64)>>,
    /// Where `unclaimed` starts in the child's output.
    held_from: u64,
    /// The output offset the reader has handled through.
    position: u64,
    /// The last turn let go without ending, so its output may still be resumed from its
    /// checkpoint by the next server; none of it is acknowledged until another turn starts.
    abandoned: bool,
    /// A turn is starting to record `unclaimed`, so no other is started for it.
    /// If that turn never takes the lines, they wait for the chat's next turn.
    recording: bool,
    /// When a background task last finished. The child resumes to report it a
    /// moment later, so it is kept until then.
    task_finished_at: Option<Instant>,
}

impl TurnSlot {
    fn new(now: Instant, position: u64) -> Self {
        Self {
            sender: None,
            idle_since: now,
            served: false,
            background: BTreeMap::new(),
            background_since: None,
            unclaimed: None,
            held_from: position,
            position,
            abandoned: false,
            recording: false,
            task_finished_at: None,
        }
    }

    fn stop_reason(
        &self,
        started_at: Instant,
        now: Instant,
        idle_timeout: Duration,
    ) -> Option<LifecycleStopReason> {
        if !self.idle(now) {
            return None;
        }
        // A turn just released may be one the user stopped, whose stop interrupts it at once.
        let settled = now.saturating_duration_since(self.idle_since) >= REAPER_INTERVAL;
        if now.duration_since(started_at) >= STALE_AFTER && settled {
            return Some(LifecycleStopReason::Stale);
        }
        if now.duration_since(self.idle_since) >= idle_timeout {
            return Some(LifecycleStopReason::IdleExpired);
        }
        None
    }

    fn idle(&self, now: Instant) -> bool {
        let resuming = self
            .task_finished_at
            .is_some_and(|at| now.saturating_duration_since(at) < TASK_REPORT_GRACE);
        self.sender.is_none() && self.background.is_empty() && self.unclaimed.is_none() && !resuming
    }

    /// Hands any held continuation to the new turn first; returns whether the
    /// child has served a turn before, and the output offset the turn starts at.
    fn register(&mut self, sender: mpsc::UnboundedSender<TurnEvent>) -> (bool, u64) {
        let start = match self.unclaimed.take() {
            Some(lines) => {
                for (line, offset) in lines {
                    let _ = sender.send(TurnEvent::Line(line, offset));
                }
                self.held_from
            }
            None => self.position,
        };
        self.recording = false;
        self.abandoned = false;
        self.sender = Some(sender);
        (self.served, start)
    }

    fn release(&mut self, sender: &mpsc::UnboundedSender<TurnEvent>, now: Instant) -> bool {
        if !self
            .sender
            .as_ref()
            .is_some_and(|current| current.same_channel(sender))
        {
            return false;
        }
        self.sender = None;
        self.idle_since = now;
        self.served = true;
        true
    }

    /// Follows the child's background tasks; returns whether they changed.
    fn track_background(&mut self, event: &Value, now: Instant) -> bool {
        if event.get("type").and_then(Value::as_str) != Some("system") {
            return false;
        }
        let was_empty = self.background.is_empty();
        let text =
            |value: &Value, key: &str| value.get(key).and_then(Value::as_str).map(str::to_string);
        let task_id = text(event, "task_id");
        let changed = match event.get("subtype").and_then(Value::as_str) {
            Some("task_started") => {
                let Some(id) = task_id else { return false };
                let description = text(event, "description").unwrap_or_default();
                if self.background.get(&id) == Some(&description) {
                    return false;
                }
                self.background.insert(id, description);
                true
            }
            Some("task_updated") => {
                let description = event
                    .get("patch")
                    .and_then(|patch| text(patch, "description"));
                let (Some(id), Some(description)) = (task_id, description) else {
                    return false;
                };
                let Some(known) = self.background.get_mut(&id) else {
                    return false;
                };
                if *known == description {
                    return false;
                }
                *known = description;
                true
            }
            Some("task_notification") => {
                self.task_finished_at = Some(now);
                task_id.is_some_and(|id| self.background.remove(&id).is_some())
            }
            Some("background_tasks_changed") => {
                let Some(tasks) = event.get("tasks").and_then(Value::as_array) else {
                    return false;
                };
                let updated = tasks
                    .iter()
                    .filter_map(|task| {
                        let id = text(task, "task_id")?;
                        let description = text(task, "description")
                            .or_else(|| self.background.get(&id).cloned())
                            .unwrap_or_default();
                        Some((id, description))
                    })
                    .collect();
                if self.background == updated {
                    return false;
                }
                self.background = updated;
                true
            }
            _ => return false,
        };
        if self.background.is_empty() {
            self.background_since = None;
        } else if was_empty {
            self.background_since = Some(crate::store::now_ms());
        }
        changed
    }

    /// Whether a line no turn is listening for starts a segment the child
    /// began on its own; if so it is held for a turn to record.
    fn starts_continuation(&mut self, event: &Value, offset: u64) -> bool {
        if !self.served || !starts_segment(event) {
            return false;
        }
        self.held_from = self.position;
        self.unclaimed = Some(vec![(event.clone(), offset)]);
        true
    }
}

/// What the resident child was spawned with. Any field that can only be applied
/// at launch (permission mode, effort, the `orx mcp` bridge) forces a respawn
/// when it changes, including the model carried in the child's environment. Kept in the
/// child's owner record, so its fields only grow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpawnConfig {
    pub permission_mode: Option<PermissionMode>,
    pub effort: Option<String>,
    pub model: Option<String>,
    pub native_store: NativeStore,
    pub profile: Option<String>,
    #[serde(default)]
    pub alphaxiv_signed_in: bool,
    /// Whether the child has its input bridge; failed setup is retried on the next turn.
    #[serde(default)]
    pub bridge_active: bool,
    /// The executable detection selected, so a newer install respawns the child.
    pub bin: Option<PathBuf>,
}

/// Everything needed to spawn (or respawn) a session's child, built per turn by
/// the harness. `resume` carries the native session id for `--resume` recovery
/// (crash/restart or config-change respawn); `None` on a session's first spawn.
/// `chat` is the spawn-time handle for the plan-mode bridge (`up_port` +
/// `mint_gate_token`) — the spec is transient (built per turn, consumed by
/// `ensure`), so the strong ref cannot cycle.
#[derive(Clone)]
pub struct SpawnSpec {
    pub chat: Arc<crate::local::chat::ChatHost>,
    pub session_id: String,
    pub repo: PathBuf,
    pub playbook: PathBuf,
    pub resume: Option<String>,
    /// Message within `resume` to branch from: the child starts a new native
    /// session holding `resume`'s history up to it.
    pub fork_at: Option<String>,
    pub config: SpawnConfig,
    /// [`crate::local::user_skills::fingerprint`] of the catalog this turn loads.
    pub skills: Option<u64>,
}

/// A segment a child started on its own, routed to the turn that records it.
pub type ClaudeContinuation = (TurnRoute, mpsc::UnboundedReceiver<TurnEvent>);

/// One event delivered to the session's in-flight turn.
#[derive(Debug)]
pub enum TurnEvent {
    /// A stream-json output line (an `assistant`/`user`/`system`/`result`
    /// object) and the output offset after it. The turn loop folds these
    /// through `apply_event`.
    Line(Value, u64),
    /// Child died (EOF on stdout). The turn cannot continue.
    Closed,
}

/// One inbound stdout line, classified. Claude interleaves two shapes on the
/// same stream: `control_response` (settling one of our control requests) and
/// ordinary stream-json output objects (turn events).
#[derive(Debug, PartialEq)]
pub enum ClaudeLine {
    /// A `control_response` for a request we sent: `request_id` echoed back,
    /// plus `Ok`/`Err` from the response `subtype`.
    ControlResponse {
        request_id: String,
        result: Result<Value, String>,
    },
    /// A stream-json output object (turn event) — routed to the live turn.
    Event(Value),
    /// Unparseable, or a control message we don't originate (`control_request`
    /// from the child). Ignored.
    Junk,
}

/// Classify one stdout line. Pure — the reader task and the tests share it.
pub fn classify_line(line: &str) -> ClaudeLine {
    let Ok(msg) = serde_json::from_str::<Value>(line) else {
        return ClaudeLine::Junk;
    };
    match msg.get("type").and_then(Value::as_str) {
        Some("control_response") => {
            let response = msg.get("response").unwrap_or(&Value::Null);
            let Some(request_id) = response
                .get("request_id")
                .and_then(Value::as_str)
                .map(str::to_string)
            else {
                return ClaudeLine::Junk;
            };
            let result = match response.get("subtype").and_then(Value::as_str) {
                Some("success") => Ok(response.get("response").cloned().unwrap_or(Value::Null)),
                _ => Err(response
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("claude control request failed")
                    .to_string()),
            };
            ClaudeLine::ControlResponse { request_id, result }
        }
        // A control_request FROM the child (e.g. a permission prompt) rides the
        // `orx mcp` bridge over HTTP, not this stream — we never answer it here.
        Some("control_request") | None => ClaudeLine::Junk,
        // Everything else is a stream-json output object: assistant/user/system/
        // result. The turn loop discriminates on `type`.
        Some(_) => ClaudeLine::Event(msg),
    }
}

/// What a successor needs to take a kept child back: the `state` of its owner record.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    config: SpawnConfig,
    /// The approval bridge token the child's `orx mcp` presents.
    #[serde(default)]
    gate: Option<String>,
    /// The sign-in the child started under.
    #[serde(default)]
    auth: AuthIdentity,
    /// Counts the servers that attached to the child, so their control request ids differ.
    #[serde(default)]
    generation: u64,
    #[serde(default)]
    started_at_ms: i64,
    /// Background tasks still running; the child must outlive them.
    #[serde(default)]
    background: BTreeMap<String, String>,
    /// The model in the child's `ORX_INVOCATION_CONTEXT`.
    #[serde(default)]
    invocation_model: Option<String>,
    /// [`crate::local::user_skills::fingerprint`] of the catalog the child loaded.
    #[serde(default)]
    skills: Option<u64>,
}

impl Record {
    fn owner(&self, session_id: &str) -> Value {
        keep::Owner::Agent {
            harness: "claude-code".into(),
            session_id: session_id.to_string(),
            state: serde_json::to_value(self).expect("Claude records serialize"),
        }
        .to_value()
    }
}

/// A sign-in as `claude auth status` reports it. A generation number only means something
/// within one server, so an adopted child is matched to the new server's by this.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AuthIdentity {
    method: Option<String>,
    provider: Option<String>,
}

impl AuthIdentity {
    fn of(auth: &AuthSnapshot) -> Self {
        Self {
            method: auth.method.map(str::to_string),
            provider: auth.provider.clone(),
        }
    }
}

/// An adopted child's auth generation until it is matched to this server's.
const UNBOUND: u64 = u64::MAX;

/// A live connection to one session's resident `claude` child.
pub struct ClaudeClient {
    chat: Weak<crate::local::chat::ChatHost>,
    session_id: String,
    keeper: KeptHandle,
    /// Held open for the life of the child: stdin EOF ends the session, so it
    /// closes only to stop the child. One JSON line per user message / control
    /// request.
    stdin: Mutex<Option<KeptStdin>>,
    generation: u64,
    next_id: AtomicI64,
    /// Our outstanding control requests. Sync mutex: touched from the reader
    /// task and from `control_request`, held only for map ops, never across an
    /// await.
    pending: std::sync::Mutex<HashMap<String, oneshot::Sender<Result<Value, String>>>>,
    /// The session's in-flight turn, if any (one per session-child). The
    /// registration guard drops synchronously on task abort, hence sync mutex.
    turn: std::sync::Mutex<TurnSlot>,
    /// What this child was spawned with, used by the reuse/respawn decision.
    config: std::sync::Mutex<SpawnConfig>,
    /// The inherited model stays fixed even when the catalog resolves its alias differently.
    invocation_model: Option<String>,
    skills: Option<u64>,
    gate: Option<String>,
    auth: AuthIdentity,
    auth_generation: AtomicU64,
    started_at: Instant,
    started_at_ms: i64,
    terminated: AtomicBool,
    /// Steers written to this child, which its exit gives back to the queue.
    steers: std::sync::Mutex<Vec<String>>,
}

impl ClaudeClient {
    /// Takes over a kept child described by `record`. With `resume_at`, everything the child
    /// wrote from there is held for the turn that resumes on it.
    fn new(
        chat: Weak<crate::local::chat::ChatHost>,
        session_id: &str,
        mut kept: keep::Kept,
        record: Record,
        auth_generation: u64,
        resume_at: Option<u64>,
    ) -> Result<(Arc<Self>, KeptLines)> {
        let keeper = kept.handle();
        let stdin = kept
            .take_stdin()
            .ok_or_else(|| anyhow!("Claude Code's keeper has no stdin"))?;
        let mut lines = kept
            .take_stdout()
            .ok_or_else(|| anyhow!("Claude Code's keeper has no output"))?
            .lines();
        let now = Instant::now();
        let age = crate::store::now_ms()
            .saturating_sub(record.started_at_ms)
            .max(0) as u64;
        let mut turn = TurnSlot::new(now, resume_at.unwrap_or(keeper.start()));
        turn.background = record.background;
        if let Some(offset) = resume_at {
            lines.skip_to(offset).map_err(|error| {
                anyhow!("Claude Code's turn cannot resume from its checkpoint: {error}")
            })?;
            turn.unclaimed = Some(Vec::new());
            turn.recording = true;
        }
        // Every server that attached before handed the child a turn.
        turn.served = record.generation > 0;
        let client = Arc::new(Self {
            chat,
            session_id: session_id.to_string(),
            keeper,
            stdin: Mutex::new(Some(stdin)),
            generation: record.generation,
            next_id: AtomicI64::new(1),
            pending: std::sync::Mutex::new(HashMap::new()),
            turn: std::sync::Mutex::new(turn),
            config: std::sync::Mutex::new(record.config),
            invocation_model: record.invocation_model,
            skills: record.skills,
            gate: record.gate,
            auth: record.auth,
            auth_generation: AtomicU64::new(auth_generation),
            started_at: now.checked_sub(Duration::from_millis(age)).unwrap_or(now),
            started_at_ms: record.started_at_ms,
            terminated: AtomicBool::new(false),
            steers: std::sync::Mutex::new(Vec::new()),
        });
        Ok((client, lines))
    }

    fn record(&self) -> Value {
        Record {
            config: self.config(),
            gate: self.gate.clone(),
            auth: self.auth.clone(),
            generation: self.generation,
            started_at_ms: self.started_at_ms,
            background: self.turn.lock().unwrap().background.clone(),
            invocation_model: self.invocation_model.clone(),
            skills: self.skills,
        }
        .owner(&self.session_id)
    }

    /// Rewrites the owner record after something a successor needs changed.
    fn publish_record(&self) {
        if let Err(error) = self.keeper.set_owner(&self.record()) {
            eprintln!(
                "orx up: could not update Claude worker session={}: {error}",
                self.session_id
            );
        }
    }

    pub(crate) fn keeper(&self) -> &KeptHandle {
        &self.keeper
    }

    /// Releases output through `offset` when nothing in memory still needs it.
    fn release_output(&self, offset: u64) {
        let mut turn = self.turn.lock().unwrap();
        turn.position = turn.position.max(offset);
        if turn.sender.is_none() && turn.unclaimed.is_none() && !turn.abandoned {
            self.keeper.ack(offset);
        }
    }

    /// Whether this child runs under `auth`'s sign-in. An adopted child takes on the first
    /// generation whose sign-in it matches.
    fn matches_auth(&self, auth: &AuthSnapshot) -> bool {
        let bound = self.auth_generation.load(Ordering::Acquire);
        if bound != UNBOUND {
            return bound == auth.generation;
        }
        if auth.state != HarnessAuthState::Ready || AuthIdentity::of(auth) != self.auth {
            return false;
        }
        match self.auth_generation.compare_exchange(
            UNBOUND,
            auth.generation,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => true,
            Err(current) => current == auth.generation,
        }
    }

    /// Marks the held segment as being recorded by a turn that will call
    /// [`ClaudeHost::take_continuation`]; false when there is none to record.
    pub(crate) fn claim_continuation(&self) -> bool {
        let mut turn = self.turn.lock().unwrap();
        let claimable = turn.sender.is_none() && turn.unclaimed.is_some() && !turn.recording;
        turn.recording |= claimable;
        claimable
    }

    /// The config this child is currently running under.
    pub fn config(&self) -> SpawnConfig {
        self.config.lock().unwrap().clone()
    }

    pub fn auth_generation(&self) -> u64 {
        self.auth_generation.load(Ordering::Acquire)
    }

    /// Send a user message as one stream-json line. The child answers with a
    /// stream of output objects ending in a `result`.
    /// Hand a steer to the child, which owns it until it is read or the child exits.
    pub async fn send_steer(&self, steer: &crate::local::chat::SteerMessage) -> Result<()> {
        {
            let mut steers = self.steers.lock().unwrap();
            if let Some(chat) = self.chat.upgrade() {
                steers.retain(|id| chat.steer_pending(&self.session_id, id));
            }
            steers.push(steer.id.clone());
        }
        self.send_user_message(&steer.text).await
    }

    /// Takes back steers a predecessor handed this child, as if this server had.
    pub fn hold_steers(&self, steers: &[crate::local::chat::SteerMessage]) {
        let mut held = self.steers.lock().unwrap();
        held.extend(steers.iter().map(|steer| steer.id.clone()));
    }

    pub async fn send_user_message(&self, text: &str) -> Result<()> {
        let msg = json!({
            "type": "user",
            "message": { "role": "user", "content": [{ "type": "text", "text": text }] },
        });
        self.write_line(&msg).await
    }

    /// Send a control request and await its `control_response`. `Ok(Err(msg))`
    /// is a *child-reported* failure, `Err(..)` a transport failure (child gone
    /// / timeout).
    pub(crate) async fn control_request(&self, request: Value) -> Result<Result<Value, String>> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let request_id = format!("req_{}_{id}", self.generation);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(request_id.clone(), tx);
        let sent = self
            .write_line(&json!({
                "type": "control_request",
                "request_id": request_id,
                "request": request,
            }))
            .await;
        if let Err(e) = sent {
            self.pending.lock().unwrap().remove(&request_id);
            return Err(e);
        }
        match tokio::time::timeout(CONTROL_TIMEOUT, rx).await {
            Ok(Ok(result)) => Ok(result),
            Ok(Err(_)) => Err(anyhow!("claude closed during control request")),
            Err(_) => {
                self.pending.lock().unwrap().remove(&request_id);
                Err(anyhow!(
                    "claude did not answer the control request within {}s",
                    CONTROL_TIMEOUT.as_secs()
                ))
            }
        }
    }

    /// Run Claude's own `/compact` on the resident child and wait for the turn
    /// it opens to finish. The child keeps its session id — the point of using
    /// the native command rather than reseeding a new session.
    pub(crate) async fn compact(
        self: &Arc<Self>,
        mut rx: mpsc::UnboundedReceiver<TurnEvent>,
        timeout: Duration,
    ) -> Result<()> {
        self.send_user_message("/compact").await?;
        let settle = async {
            let mut saw_user_echo = false;
            let mut saw_compacting = false;
            let mut compact_outcome: Option<Result<(), String>> = None;
            while let Some(event) = rx.recv().await {
                match event {
                    TurnEvent::Line(line, _) => {
                        let system = line.get("type").and_then(Value::as_str) == Some("system");
                        let subtype = line.get("subtype").and_then(Value::as_str);
                        // Native /compact emits status events instead of a user-message echo.
                        if system
                            && subtype == Some("status")
                            && line.get("status").and_then(Value::as_str) == Some("compacting")
                        {
                            saw_compacting = true;
                        }
                        if !saw_compacting
                            && !crate::local::harness::claude::belongs_to_current_turn(
                                &line,
                                "/compact",
                                &mut saw_user_echo,
                            )
                        {
                            continue;
                        }
                        if system && subtype == Some("status") {
                            match line.get("compact_result").and_then(Value::as_str) {
                                Some("success") => compact_outcome = Some(Ok(())),
                                Some("failed") => {
                                    compact_outcome = Some(Err(line
                                        .get("compact_error")
                                        .and_then(Value::as_str)
                                        .unwrap_or("compaction failed")
                                        .to_string()))
                                }
                                _ => {}
                            }
                        } else if system && subtype == Some("compact_boundary") {
                            compact_outcome.get_or_insert(Ok(()));
                        }
                        if line.get("type").and_then(Value::as_str) != Some("result") {
                            continue;
                        }
                        // Fail closed, and let `is_error` win over the subtype
                        // as the turn path does: a shape we don't recognize
                        // must not read as a compaction that happened.
                        let subtype = line.get("subtype").and_then(Value::as_str);
                        let failed = line
                            .get("is_error")
                            .and_then(Value::as_bool)
                            .unwrap_or(subtype != Some("success"));
                        return if failed {
                            Err(anyhow!(
                                "claude /compact failed: {}",
                                subtype.unwrap_or("no result status")
                            ))
                        } else {
                            // Local commands can return result.success even when compact_result failed.
                            compact_outcome
                                .unwrap_or_else(|| {
                                    if saw_user_echo {
                                        Ok(())
                                    } else {
                                        Err("Claude did not confirm compaction".to_string())
                                    }
                                })
                                .map_err(|error| anyhow!("claude /compact failed: {error}"))
                        };
                    }
                    TurnEvent::Closed => return Err(anyhow!("claude closed during /compact")),
                }
            }
            Err(anyhow!("claude stopped reporting during /compact"))
        };
        tokio::time::timeout(timeout, settle).await.map_err(|_| {
            anyhow!(
                "claude did not finish /compact within {}s",
                timeout.as_secs()
            )
        })?
    }

    async fn write_line(&self, msg: &Value) -> Result<()> {
        let mut stdin = self.stdin.lock().await;
        let stdin = stdin
            .as_mut()
            .ok_or_else(|| anyhow!("claude stdin: closed to stop Claude Code"))?;
        stdin
            .write_all(format!("{msg}\n").as_bytes())
            .await
            .map_err(|e| anyhow!("claude stdin: {e}"))?;
        stdin
            .flush()
            .await
            .map_err(|e| anyhow!("claude stdin: {e}"))?;
        Ok(())
    }

    /// Register the session's turn event sink. The returned guard deregisters on
    /// drop (including task abort mid-turn).
    fn register_turn(
        self: &Arc<Self>,
        tx: mpsc::UnboundedSender<TurnEvent>,
        reaper_notify: Arc<Notify>,
    ) -> TurnRoute {
        let (served, start) = self.turn.lock().unwrap().register(tx.clone());
        // The reader may have already sent its last `Closed` to no one.
        if self.terminated.load(Ordering::Acquire) {
            let _ = tx.send(TurnEvent::Closed);
        }
        TurnRoute {
            client: self.clone(),
            tx,
            reaper_notify,
            served,
            start,
        }
    }

    fn stop_reason(&self, now: Instant, idle_timeout: Duration) -> Option<LifecycleStopReason> {
        self.turn
            .lock()
            .unwrap()
            .stop_reason(self.started_at, now, idle_timeout)
    }

    fn age_and_idle(&self, now: Instant) -> (Duration, Option<Duration>) {
        let turn = self.turn.lock().unwrap();
        (
            now.duration_since(self.started_at),
            turn.sender
                .is_none()
                .then(|| now.duration_since(turn.idle_since)),
        )
    }
}

/// RAII turn registration — dropping (normal exit or task abort) detaches the
/// event sink so a dangling turn can't receive another turn's events. An
/// aborted task's guard drops *asynchronously*, possibly after a successor turn
/// has already registered — so drop only detaches its *own* channel, never a
/// successor's (the codex `same_channel` guard).
pub struct TurnRoute {
    client: Arc<ClaudeClient>,
    tx: mpsc::UnboundedSender<TurnEvent>,
    reaper_notify: Arc<Notify>,
    served: bool,
    start: u64,
}

impl TurnRoute {
    pub fn client(&self) -> &Arc<ClaudeClient> {
        &self.client
    }

    /// The child ended a turn before this one, so a segment it writes before
    /// the prompt's echo is one it started on its own, not startup replay.
    pub fn served(&self) -> bool {
        self.served
    }

    /// The output offset the turn's first line starts at.
    pub fn start(&self) -> u64 {
        self.start
    }

    /// Detaches the turn from the child unless the reader has already routed
    /// it another event, which is returned instead. Atomic with the reader, so
    /// whatever the child writes next reaches this turn or is held for another.
    pub fn end(&self, rx: &mut mpsc::UnboundedReceiver<TurnEvent>) -> Option<TurnEvent> {
        let mut turn = self.client.turn.lock().unwrap();
        if let Ok(event) = rx.try_recv() {
            return Some(event);
        }
        if turn.release(&self.tx, Instant::now()) {
            drop(turn);
            self.reaper_notify.notify_one();
        }
        None
    }
}

impl Drop for TurnRoute {
    fn drop(&mut self) {
        let mut turn = self.client.turn.lock().unwrap();
        if turn.release(&self.tx, Instant::now()) {
            turn.abandoned = true;
            drop(turn);
            self.reaper_notify.notify_one();
        }
    }
}

/// The `system/init` that opens each segment the CLI writes, prompted or not.
pub(crate) fn starts_segment(event: &Value) -> bool {
    event.get("type").and_then(Value::as_str) == Some("system")
        && event.get("subtype").and_then(Value::as_str) == Some("init")
}

fn reported_permission_mode(event: &Value) -> Option<PermissionMode> {
    if event.get("type").and_then(Value::as_str) != Some("system") {
        return None;
    }
    match event.get("subtype").and_then(Value::as_str) {
        Some("init" | "status") => match event.get("permissionMode").and_then(Value::as_str)? {
            "default" | "manual" => Some(PermissionMode::Ask),
            "auto" => Some(PermissionMode::Auto),
            "acceptEdits" => Some(PermissionMode::AcceptEdits),
            "plan" => Some(PermissionMode::Plan),
            "bypassPermissions" => Some(PermissionMode::Bypass),
            _ => None,
        },
        _ => None,
    }
}

/// Reader task: pump child stdout, route each line. On EOF every pending control
/// request fails and the live turn (if any) gets [`TurnEvent::Closed`].
async fn read_loop(client: Arc<ClaudeClient>, mut lines: KeptLines) {
    loop {
        let (line, offset) = match lines.next_line().await {
            Ok(Some(next)) => next,
            Ok(None) => break,
            Err(error) => {
                eprintln!(
                    "orx up: could not read Claude worker session={}: {error}",
                    client.session_id
                );
                break;
            }
        };
        let value = match classify_line(&line) {
            ClaudeLine::ControlResponse { request_id, result } => {
                // A predecessor's request finds no sender here: ids carry the generation.
                if let Some(tx) = client.pending.lock().unwrap().remove(&request_id) {
                    let _ = tx.send(result);
                }
                client.release_output(offset);
                continue;
            }
            ClaudeLine::Junk => {
                client.release_output(offset);
                continue;
            }
            ClaudeLine::Event(value) => value,
        };
        if let Some(mode) = reported_permission_mode(&value) {
            let previous = {
                let mut config = client.config.lock().unwrap();
                let previous = config.permission_mode.unwrap_or(PermissionMode::Auto);
                config.permission_mode = Some(mode);
                previous
            };
            if previous != mode && !client.terminated.load(Ordering::Acquire) {
                client.publish_record();
                if let Some(chat) = client.chat.upgrade() {
                    if let Err(error) = chat
                        .sync_claude_permission_mode(&client.session_id, previous, mode)
                        .await
                    {
                        eprintln!("orx up: could not synchronize Claude permission mode: {error}");
                    }
                }
            }
        }
        // A segment the child starts itself is held for a turn to record; a line no turn
        // takes, such as an aborted turn's tail, is dropped.
        let (background_changed, dropped) = {
            let mut turn = client.turn.lock().unwrap();
            let background_changed = turn.track_background(&value, Instant::now());
            let dropped = if let Some(tx) = turn.sender.as_ref() {
                let _ = tx.send(TurnEvent::Line(value, offset));
                false
            } else if let Some(lines) = turn.unclaimed.as_mut() {
                lines.push((value, offset));
                false
            } else if turn.starts_continuation(&value, offset) {
                if let Some(chat) = client.chat.upgrade() {
                    let session_id = client.session_id.clone();
                    tokio::spawn(async move { chat.record_continuation(&session_id).await });
                }
                false
            } else {
                true
            };
            turn.position = offset;
            (background_changed, dropped)
        };
        if background_changed {
            client.publish_record();
            if let Some(chat) = client.chat.upgrade() {
                chat.emit_event("chat.background", json!({ "sessionId": client.session_id }));
            }
        }
        if dropped {
            client.release_output(offset);
        }
    }
    // EOF or read error: the connection is unusable. Kill the child if it is
    // somehow still alive (a half-dead child left in the registry would fail
    // every turn until restart), then fail everything still waiting.
    terminate_client(&client).await;
    for (_, tx) in client.pending.lock().unwrap().drain() {
        let _ = tx.send(Err("claude exited".into()));
    }
    // A listening turn reads the echoes still buffered for it first, then stops the session.
    // Sent under the lock, so a turn that is ending either takes `Closed` or stopped listening.
    let delivered = client
        .turn
        .lock()
        .unwrap()
        .sender
        .as_ref()
        .is_some_and(|tx| tx.send(TurnEvent::Closed).is_ok());
    if !delivered {
        release_steers(&client);
    }
}

/// Lets the child exit on its own, then stops it through its keeper.
pub(crate) async fn terminate_client(client: &Arc<ClaudeClient>) {
    end_client(client, false).await;
}

/// With `interrupt`, the child is stopped mid-work at once with SIGTERM: closing its
/// input would let it finish the turn the user stopped first. Detached, so a caller that
/// gives up never leaves a child no stop can reach.
async fn end_client(client: &Arc<ClaudeClient>, interrupt: bool) {
    let client = client.clone();
    let ended = tokio::spawn(async move { end_detached(&client, interrupt).await });
    if let Err(error) = ended.await {
        eprintln!("orx up: stopping a Claude worker failed: {error}");
    }
}

async fn end_detached(client: &ClaudeClient, interrupt: bool) {
    if client.terminated.swap(true, Ordering::AcqRel) || keep::handing_off() {
        return;
    }
    // The tasks die with the child, and nothing will resume to report them.
    let abandoned = {
        let mut turn = client.turn.lock().unwrap();
        turn.background_since = None;
        !std::mem::take(&mut turn.background).is_empty()
    };
    if let Some(chat) = client.chat.upgrade().filter(|_| abandoned) {
        chat.emit_event("chat.background", json!({ "sessionId": client.session_id }));
    }
    // A writer blocked on a wedged child holds stdin; that child gets SIGTERM instead.
    let input_closed = client
        .stdin
        .try_lock()
        .map(|mut stdin| stdin.take())
        .is_ok();
    // Also ends what Claude Code left in its group: tool shells and MCP servers.
    if client
        .keeper
        .end_agent(input_closed && !interrupt, TERMINATION_TIMEOUT)
        .await
        .is_none()
        && !keep::handing_off()
    {
        eprintln!(
            "orx up: timed out stopping Claude worker session={}",
            client.session_id
        );
    }
}

async fn stop_client(client: Arc<ClaudeClient>, reason: &str) {
    stop_client_at(client, reason, Instant::now(), false).await;
}

async fn stop_client_at(client: Arc<ClaudeClient>, reason: &str, now: Instant, interrupt: bool) {
    let (age, idle) = client.age_and_idle(now);
    eprintln!(
        "orx up: stopping Claude worker session={} reason={} age_s={} idle_s={}",
        client.session_id,
        reason,
        age.as_secs(),
        idle.map(|duration| duration.as_secs().to_string())
            .unwrap_or_else(|| "active".to_string())
    );
    end_client(&client, interrupt).await;
    release_steers(&client);
}

/// Steers still in the child's input queue die with it.
fn release_steers(client: &ClaudeClient) {
    let steers = std::mem::take(&mut *client.steers.lock().unwrap());
    if let Some(chat) = client.chat.upgrade() {
        for id in steers {
            chat.release_steer(&client.session_id, &id);
        }
    }
}

/// Spawn a resident `claude` child for one session. Mirrors the flag block the
/// old per-turn `run_turn` built (`harness/claude.rs`), plus the persistent-mode
/// wiring: `--input-format stream-json` and, on recovery/respawn,
/// `--resume <native_id>`. No handshake — the first turn's `system`/`init` line
/// is the health signal.
async fn spawn_client(
    spec: &SpawnSpec,
    auth: &AuthSnapshot,
    invocation_model: Option<String>,
) -> Result<Arc<ClaudeClient>> {
    let bin = spec.config.bin.clone().ok_or_else(|| {
        SetupFailure::tag(
            "claude_setup_binary",
            anyhow!(
                "claude not found on PATH — install Claude Code and run `claude` once to sign in"
            ),
        )
    })?;
    check_full_access(spec.config.permission_mode)?;
    let access = full_access();

    let mut cmd = crate::process::tokio_command(&bin);
    cmd.args([
        "--print",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        // Stream text/thinking deltas (stream_event lines) instead of only
        // complete assistant messages — apply_event paints them token by token.
        "--include-partial-messages",
        // Echo each submitted user message back on stdout — the exact boundary
        // between `--resume`/startup replay output (which can carry a stale
        // `result` that would end the turn instantly) and the turn we sent;
        // the harness ignores events until the echo arrives.
        "--replay-user-messages",
        "--verbose",
        "--permission-mode",
        claude_permission_mode(spec.config.permission_mode),
    ])
    .arg("--append-system-prompt-file")
    .arg(&spec.playbook)
    .current_dir(&spec.repo);
    if let Some(model) = &spec.config.model {
        cmd.args(["--model", model]);
    }
    if let Some(effort) = spec.config.effort.as_deref() {
        cmd.args(["--effort", effort]);
    }
    if let Some(native_id) = &spec.resume {
        cmd.args(["--resume", native_id]);
        if let Some(message_id) = &spec.fork_at {
            cmd.args(["--resume-session-at", message_id, "--fork-session"]);
        }
    }

    let mut config = spec.config.clone();
    let settings = write_settings(
        &spec.repo,
        spec.config.permission_mode == Some(PermissionMode::Plan),
    )?;
    cmd.arg("--settings").arg(settings);
    // The gate token is minted only here, once per child: `request_permission`
    // checks it without expiry, so re-minting would strand the bridge's held requests.
    let gate = if uses_permission_bridge(spec.config.permission_mode) {
        spec.chat.up_port().map(|port| {
            let token = spec.chat.mint_gate_token(
                &spec.session_id,
                spec.config.permission_mode == Some(PermissionMode::Plan),
                spec.config.permission_mode == Some(PermissionMode::Bypass),
            );
            (port, token)
        })
    } else {
        None
    };
    // Record successful bridge setup so reconciliation retries failures next turn.
    config.bridge_active = false;
    let gate_config = gate.as_ref().map(|(port, token)| (*port, token.as_str()));
    match write_mcp_config(&spec.repo, &spec.session_id, gate_config) {
        Ok(path) => {
            cmd.arg("--mcp-config").arg(path);
            config.bridge_active = gate.is_some();
        }
        Err(e) => eprintln!(
            "orx up: MCP config not written, alphaXiv tools are unavailable and gray-area tools will be denied: {e}"
        ),
    }
    // A held approval gets an hour before the CLI abandons the tool call; orx denies at 55 min.
    cmd.env(
        "MCP_TOOL_TIMEOUT",
        if config.bridge_active {
            "3600000"
        } else {
            "300000"
        },
    );
    if config.bridge_active {
        cmd.args(["--permission-prompt-tool", "mcp__orx__approve"]);
        // Sub-agents go through orx's `delegate`, which can reach any model
        // and wakes this chat with the answer.
        cmd.args(["--disallowedTools", "Agent,Task,Workflow"]);
        cmd.args(["--allowedTools", "mcp__orx"]);
    }
    // Claude exits at launch on this flag as root without `IS_SANDBOX`.
    if access != FullAccess::NeedsRootConsent {
        cmd.arg("--allow-dangerously-skip-permissions");
    }
    crate::local::chat::prepare_env(&mut cmd);
    if access == FullAccess::RootConsented {
        cmd.env("IS_SANDBOX", "1");
    }
    cmd.env("CLAUDE_CODE_ENTRYPOINT", CLAUDE_ENTRYPOINT);
    let delegated = crate::store::Store::open()
        .and_then(|store| store.delegation(&spec.session_id))
        .is_ok_and(|delegation| delegation.parent.is_some());
    if let Some(ttl) = delegated
        .then(crate::local::chat::delegation::delegate_prompt_cache_ttl)
        .flatten()
    {
        cmd.env("CLAUDE_CODE_PROMPT_CACHE_TTL", ttl);
    }
    if let Some(profile) = spec.config.profile.as_deref() {
        crate::local::agent_profiles::home(profile, "claude-code")?;
        cmd.envs(crate::local::agent_profiles::login_env(profile)?);
    } else {
        let native_store = spec.config.native_store;
        let config_home = tokio::task::spawn_blocking(move || {
            crate::local::native_store::prepare_claude(native_store)
        })
        .await
        .map_err(|error| anyhow!("Claude config preparation failed: {error}"))??;
        cmd.env("CLAUDE_CONFIG_DIR", config_home);
        cmd.env(
            "CLAUDE_SECURESTORAGE_CONFIG_DIR",
            crate::local::native_store::claude_secure_storage_config_dir(),
        );
    }
    // Stamp the launching session so `orx exp run` (a fresh subprocess the
    // agent shells out) tags its run and can explicitly subscribe this chat.
    // After prepare_env so it wins.
    crate::local::chat::set_chat_session_env(
        &mut cmd,
        &spec.session_id,
        "claude-code",
        spec.chat.up_port(),
    )?;
    if let Some(model) = &invocation_model {
        let identity = crate::store::InvocationIdentity {
            harness: "claude-code".into(),
            model: model.clone(),
            provider: None,
        };
        identity.validate()?;
        cmd.env("ORX_INVOCATION_CONTEXT", serde_json::to_string(&identity)?);
    }
    let record = Record {
        config,
        gate: gate.map(|(_, token)| token),
        auth: AuthIdentity::of(auth),
        generation: 0,
        started_at_ms: crate::store::now_ms(),
        background: BTreeMap::new(),
        invocation_model,
        skills: spec.skills,
    };
    let kept = keep::spawn(keep::Keep {
        command: cmd.as_std(),
        io: keep::Io::Pipes {
            stderr: Some(crate::store::data_dir().join("agent-claude.log")),
        },
        retain: keep::LOSSLESS,
        owner: record.owner(&spec.session_id),
    })
    .await
    .map_err(|e| {
        SetupFailure::tag(
            "claude_setup_spawn",
            anyhow!("Could not spawn {}: {}", bin.display(), e),
        )
    })?;
    let (client, lines) = ClaudeClient::new(
        Arc::downgrade(&spec.chat),
        &spec.session_id,
        kept,
        record,
        auth.generation,
        None,
    )?;
    tokio::spawn(read_loop(client.clone(), lines));
    Ok(client)
}

/// The `orx up` Claude host: one resident `claude` child per chat session, keyed
/// by the orx session id. Share as `Arc<ClaudeHost>` in axum state.
pub struct ClaudeHost {
    /// Reconciliation is serialized per chat session, never across unrelated
    /// concurrent agents.
    spawn_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    spawn_epochs: Mutex<HashMap<String, u64>>,
    inner: Mutex<HashMap<String, Arc<ClaudeClient>>>,
    auth: std::sync::RwLock<AuthSnapshot>,
    auth_recovery_lock: Mutex<()>,
    announced_generation: AtomicU64,
    next_spawn_epoch: AtomicU64,
    reaper_notify: Arc<Notify>,
    /// Session ids are UUIDs and never reused; tombstones block turns queued
    /// before deletion from registering a replacement worker afterward.
    forgotten_sessions: Mutex<HashSet<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthSnapshot {
    pub state: HarnessAuthState,
    pub generation: u64,
    pub runtime_rejected: bool,
    pub method: Option<&'static str>,
    pub provider: Option<String>,
    pub credential_conflict: bool,
    pub auth_check_failed: bool,
    sequence: u64,
    last_recovered_generation: Option<u64>,
}

impl Default for ClaudeHost {
    fn default() -> Self {
        Self::new()
    }
}

impl ClaudeHost {
    pub fn new() -> Self {
        Self {
            spawn_locks: Mutex::new(HashMap::new()),
            spawn_epochs: Mutex::new(HashMap::new()),
            inner: Mutex::new(HashMap::new()),
            auth: std::sync::RwLock::new(AuthSnapshot {
                state: HarnessAuthState::Unknown,
                generation: 0,
                runtime_rejected: false,
                method: None,
                provider: None,
                credential_conflict: false,
                auth_check_failed: false,
                sequence: 0,
                last_recovered_generation: None,
            }),
            auth_recovery_lock: Mutex::new(()),
            announced_generation: AtomicU64::new(0),
            next_spawn_epoch: AtomicU64::new(1),
            reaper_notify: Arc::new(Notify::new()),
            forgotten_sessions: Mutex::new(HashSet::new()),
        }
    }

    pub fn start_reaper(self: &Arc<Self>) {
        let host = Arc::downgrade(self);
        let notify = self.reaper_notify.clone();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(REAPER_INTERVAL);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    _ = interval.tick() => {}
                    _ = notify.notified() => {}
                }
                let Some(host) = host.upgrade() else {
                    break;
                };
                host.reap_expired().await;
            }
        });
    }

    async fn reap_expired(&self) {
        self.reap_expired_at(Instant::now(), IdlePolicy::current())
            .await;
    }

    async fn reap_expired_at(&self, now: Instant, policy: IdlePolicy) {
        let clients = self
            .inner
            .lock()
            .await
            .iter()
            .map(|(session_id, client)| (session_id.clone(), client.clone()))
            .collect::<Vec<_>>();
        let mut doomed = Vec::new();
        let mut idle = Vec::new();
        for (session_id, client) in clients {
            if client.terminated.load(Ordering::Acquire) {
                continue;
            }
            let exited = client.keeper.try_wait().is_some();
            let turn = client.turn.lock().unwrap();
            if turn.sender.is_some() || (!exited && !turn.idle(now)) {
                continue;
            }
            let idle_since = turn.idle_since;
            // An exited child may leave descendants in its group; release it, never keep it warm.
            let reason = if exited {
                Some(LifecycleStopReason::Exited)
            } else {
                turn.stop_reason(client.started_at, now, policy.idle_timeout)
            };
            drop(turn);
            match reason {
                Some(reason) => doomed.push((session_id, client, idle_since, reason)),
                None => idle.push((session_id, client, idle_since)),
            }
        }
        let idle_for = idle
            .iter()
            .map(|(_, _, idle_since)| now.duration_since(*idle_since))
            .collect::<Vec<_>>();
        for index in policy.over_limit(&idle_for) {
            let (session_id, client, idle_since) = idle[index].clone();
            doomed.push((
                session_id,
                client,
                idle_since,
                LifecycleStopReason::IdleLimit,
            ));
        }
        for (session_id, client, idle_since, reason) in doomed {
            let session_lock = {
                let mut locks = self.spawn_locks.lock().await;
                locks
                    .entry(session_id.clone())
                    .or_insert_with(|| Arc::new(Mutex::new(())))
                    .clone()
            };
            let _spawning = session_lock.lock().await;
            let expired = {
                let mut clients = self.inner.lock().await;
                // A turn may have run since the snapshot; only an untouched idle child goes.
                let untouched = clients
                    .get(&session_id)
                    .is_some_and(|current| Arc::ptr_eq(current, &client))
                    && {
                        let turn = client.turn.lock().unwrap();
                        let releasable = reason == LifecycleStopReason::Exited || turn.idle(now);
                        turn.sender.is_none() && releasable && turn.idle_since == idle_since
                    };
                if !untouched {
                    continue;
                }
                clients.remove(&session_id)
            };
            if let Some(client) = expired {
                stop_client_at(client, reason.as_str(), now, false).await;
            }
        }
    }

    pub fn auth_snapshot(&self) -> AuthSnapshot {
        self.auth.read().unwrap().clone()
    }

    pub fn claim_auth_announcement(&self, generation: u64) -> bool {
        let mut announced = self.announced_generation.load(Ordering::Acquire);
        while generation > announced {
            match self.announced_generation.compare_exchange_weak(
                announced,
                generation,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return true,
                Err(current) => announced = current,
            }
        }
        false
    }

    /// Publish one live status result; worker generation is not probe order.
    pub fn observe_auth_probe(&self, probe: &crate::local::harness::claude::AuthProbe) -> bool {
        let mut auth = self.auth.write().unwrap();
        if probe.sequence <= auth.sequence || auth.runtime_rejected {
            return false;
        }
        auth.sequence = probe.sequence;
        let before = auth.clone();
        if probe.failed_check {
            auth.auth_check_failed = true;
            if auth.state == HarnessAuthState::Unknown {
                auth.method = probe.method;
                auth.provider = probe.provider.clone();
            }
        } else {
            let rotate = auth.state != probe.state
                || (auth.state == HarnessAuthState::Ready
                    && probe.state == HarnessAuthState::Ready
                    && (auth.method != probe.method || auth.provider != probe.provider));
            auth.state = probe.state;
            auth.method = probe.method;
            auth.provider = probe.provider.clone();
            auth.credential_conflict = probe.credential_conflict;
            auth.auth_check_failed = false;
            if rotate {
                auth.generation += 1;
                auth.last_recovered_generation = None;
            }
        }
        auth.state != before.state
            || auth.method != before.method
            || auth.provider != before.provider
            || auth.credential_conflict != before.credential_conflict
            || auth.auth_check_failed != before.auth_check_failed
            || auth.generation != before.generation
    }

    fn auth_barrier(auth: &mut AuthSnapshot) {
        auth.sequence = crate::local::harness::claude::auth_barrier_sequence();
    }

    pub fn reserve_auth_check(&self) {
        let mut auth = self.auth.write().unwrap();
        Self::auth_barrier(&mut auth);
    }

    /// Explicit UI re-check after the user changed credentials. This clears a
    /// runtime rejection without initiating login; the following detector is
    /// still responsible for proving readiness.
    pub fn clear_runtime_rejection(&self) -> bool {
        let mut auth = self.auth.write().unwrap();
        if !auth.runtime_rejected {
            return false;
        }
        auth.runtime_rejected = false;
        auth.state = HarnessAuthState::Unknown;
        Self::auth_barrier(&mut auth);
        auth.auth_check_failed = false;
        auth.generation += 1;
        auth.last_recovered_generation = None;
        true
    }

    pub fn defer_auth_verification(&self, expected_generation: u64) -> bool {
        let mut auth = self.auth.write().unwrap();
        if auth.generation != expected_generation
            || auth.runtime_rejected
            || auth.state != HarnessAuthState::Ready
        {
            return false;
        }
        auth.state = HarnessAuthState::Unknown;
        Self::auth_barrier(&mut auth);
        auth.auth_check_failed = false;
        auth.generation += 1;
        auth.last_recovered_generation = None;
        true
    }

    /// Quarantine a failed worker and coordinate one live credential re-check
    /// across every Claude session. A Ready result advances the generation even
    /// when the prior snapshot was Ready: the failed child proved its credential
    /// snapshot stale, so sibling workers must recycle lazily before reuse.
    pub async fn recover_auth_failure(
        &self,
        session_id: &str,
        failed_generation: u64,
    ) -> HarnessAuthState {
        self.kill_session(session_id).await;
        let _recovering = self.auth_recovery_lock.lock().await;
        let current = self.auth_snapshot();
        if current.generation > failed_generation {
            return current.state;
        }
        if current.last_recovered_generation == Some(failed_generation) {
            return current.state;
        }
        if current.state == HarnessAuthState::NeedsLogin {
            return current.state;
        }
        let probe = crate::local::harness::claude::current_auth_state().await;
        let mut auth = self.auth.write().unwrap();
        if auth.generation != current.generation
            || auth.runtime_rejected
            || probe.sequence <= auth.sequence
        {
            return auth.state;
        }
        auth.last_recovered_generation = Some(failed_generation);
        Self::auth_barrier(&mut auth);
        auth.generation += 1;
        auth.state = probe.state;
        auth.method = probe.method;
        auth.provider = probe.provider;
        auth.credential_conflict = probe.credential_conflict;
        auth.auth_check_failed = probe.failed_check;
        auth.runtime_rejected = false;
        auth.state
    }

    /// A replacement from a freshly checked generation failed too. Runtime
    /// rejection is stronger evidence than `auth status` metadata, so keep the
    /// harness non-ready until the user changes credentials and explicitly
    /// re-checks it.
    pub async fn reject_auth_generation(
        &self,
        session_id: &str,
        failed_generation: u64,
    ) -> HarnessAuthState {
        self.kill_session(session_id).await;
        let _recovering = self.auth_recovery_lock.lock().await;
        let mut auth = self.auth.write().unwrap();
        if auth.generation > failed_generation {
            return auth.state;
        }
        auth.state = HarnessAuthState::NeedsLogin;
        auth.runtime_rejected = true;
        Self::auth_barrier(&mut auth);
        auth.auth_check_failed = false;
        auth.generation += 1;
        auth.last_recovered_generation = Some(failed_generation);
        auth.state
    }

    /// Waits for a verdict on the shared sign-in when none is known yet, which a turn needs
    /// before [`Self::acquire_turn`] can start a child; a profile has its own sign-in.
    pub async fn settle_auth(&self, spec: &SpawnSpec) {
        if spec.config.profile.is_some() {
            return;
        }
        let _recovering = self.auth_recovery_lock.lock().await;
        for _ in 0..3 {
            let current = self.auth_snapshot();
            if current.state != HarnessAuthState::Unknown || current.runtime_rejected {
                return;
            }
            let probe = crate::local::harness::claude::current_auth_state().await;
            self.observe_auth_probe(&probe);
            // A check reserved while this one ran discards its answer: still pending, not failed.
            if self.auth_snapshot().sequence == probe.sequence {
                return;
            }
        }
    }

    /// Acquire this session's resident child for one turn, reconciled to
    /// `spec`'s config. The turn route is registered while the per-session
    /// spawn lock is still held, so the lifecycle reaper cannot race the send.
    ///
    /// The spawn runs in a *detached* task: the calling turn task is abortable
    /// (interrupt / delete), and an aborted future would drop its `Arc` while
    /// the reader task keeps the child alive — an unregistered client would be
    /// unreachable by every kill path and leak the process for the rest of `orx
    /// up`'s life. Detached, the bring-up always runs to completion.
    ///
    /// A sign-in [`Self::settle_auth`] has not settled starts no child.
    pub async fn acquire_turn(
        self: &Arc<Self>,
        spec: SpawnSpec,
        tx: mpsc::UnboundedSender<TurnEvent>,
    ) -> Result<TurnRoute> {
        let selected = spec.config.model.as_deref();
        // `None` while the catalog has not resolved the selection, as right after a start.
        let resolved = match selected {
            Some(selected) => {
                let catalog = spec.chat.harnesses.lock().await;
                let entry = catalog.as_ref().and_then(|(_, payload)| {
                    crate::local::harness::catalog_entry(
                        payload,
                        "claude-code",
                        spec.config.profile.as_deref(),
                    )
                });
                entry
                    .and_then(|entry| entry["models"].as_array())
                    .and_then(|models| {
                        models
                            .iter()
                            .find(|model| model["id"].as_str() == Some(selected))
                    })
                    .and_then(|model| model["resolvedModel"].as_str())
                    .map(str::to_owned)
            }
            None => None,
        };
        let invocation_model = resolved.clone().or_else(|| selected.map(str::to_owned));
        // A child started on the bare selection, or before the catalog resolved it, runs what
        // the selection still names; only a different resolution needs another child.
        let runs_selection = |live: &ClaudeClient| match (&live.invocation_model, &resolved) {
            (running, _) if running.as_deref() == selected => true,
            (_, None) => true,
            (running, Some(resolved)) => running.as_ref() == Some(resolved),
        };
        let session = spec.session_id.clone();
        let session_lock = {
            let mut locks = self.spawn_locks.lock().await;
            locks
                .entry(session.clone())
                .or_insert_with(|| Arc::new(Mutex::new(())))
                .clone()
        };
        let _spawning = session_lock.lock().await;
        if self.forgotten_sessions.lock().await.contains(&session) {
            return Err(anyhow!("Claude session was deleted"));
        }
        let profile = spec.config.profile.is_some();
        if let Some(id) = spec.config.profile.as_deref() {
            crate::local::agent_profiles::prepare(id, "claude-code")
                .map_err(|e| SetupFailure::tag("claude_setup_profile", e))?;
        }
        let mut auth = self.auth_snapshot();
        // A sign-in the check could not read is no sign-out: a running child keeps serving, and
        // reports a rejected credential itself. Only starting one needs a verified sign-in.
        let unverified = !profile && auth.state == HarnessAuthState::Unknown;
        match if profile {
            HarnessAuthState::Ready
        } else {
            auth.state
        } {
            HarnessAuthState::NeedsLogin => {
                let note = crate::local::harness::claude::auth_recovery_note(
                    auth.method,
                    auth.provider.as_deref(),
                );
                let error = if crate::local::harness::claude::login_eligible_state(
                    auth.state,
                    auth.method,
                    auth.provider.as_deref(),
                    auth.credential_conflict,
                ) {
                    crate::local::harness::SignedOut(note.into()).into()
                } else {
                    anyhow!("{note}")
                };
                return Err(SetupFailure::tag("claude_setup_sign_in", error));
            }
            HarnessAuthState::Unsupported => {
                return Err(SetupFailure::tag(
                    "claude_setup_version",
                    anyhow!("Claude Code 2.1.211 or newer is required"),
                ));
            }
            HarnessAuthState::Unknown | HarnessAuthState::Ready => {}
        }
        let live = self.inner.lock().await.get(&session).cloned();
        if let Some(live) = live {
            if live.terminated.load(Ordering::Acquire) || live.keeper.try_wait().is_some() {
                self.inner.lock().await.remove(&session);
                stop_client(live, "exited").await;
            } else if let Some(reason) =
                live.stop_reason(Instant::now(), IdlePolicy::current().idle_timeout)
            {
                self.inner.lock().await.remove(&session);
                stop_client(live, reason.as_str()).await;
            } else if !profile && !unverified && !live.matches_auth(&auth) {
                self.inner.lock().await.remove(&session);
                stop_client(live, "authentication-changed").await;
            } else if crate::local::user_skills::changed(live.skills, spec.skills)
                && live.turn.lock().unwrap().idle(Instant::now())
            {
                // Only an idle child: a skills change must not cost running background work.
                self.inner.lock().await.remove(&session);
                stop_client(live, "skills-changed").await;
            } else if live.config() == spec.config && runs_selection(&live) {
                let latest = self.auth_snapshot();
                // Unbound is a child a previous server kept, never checked against this one's.
                let unverified_match = unverified
                    && latest.state == HarnessAuthState::Unknown
                    && [UNBOUND, latest.generation].contains(&live.auth_generation());
                if profile
                    || unverified_match
                    || (latest.state == HarnessAuthState::Ready && live.matches_auth(&latest))
                {
                    return Ok(live.register_turn(tx, self.reaper_notify.clone()));
                }
                self.inner.lock().await.remove(&session);
                stop_client(live, "authentication-changed").await;
            } else {
                self.inner.lock().await.remove(&session);
                stop_client(live, "configuration-changed").await;
            }
        }
        if unverified {
            return Err(SetupFailure::tag("claude_setup_auth_check", anyhow!(
                "Claude Code authentication could not be verified — run `claude auth status`, then re-check the agent"
            )));
        }
        auth = self.auth_snapshot();
        if !profile && auth.state != HarnessAuthState::Ready {
            return Err(anyhow!(
                "Claude Code authentication changed while preparing this session"
            ));
        }
        let spawn_epoch = self.next_spawn_epoch.fetch_add(1, Ordering::AcqRel);
        self.spawn_epochs
            .lock()
            .await
            .insert(session.clone(), spawn_epoch);
        let host = self.clone();
        let client = tokio::spawn(async move {
            let client = spawn_client(&spec, &auth, invocation_model).await?;
            {
                let mut guard = host.inner.lock().await;
                let latest = host.auth_snapshot();
                let latest_epoch = host
                    .spawn_epochs
                    .lock()
                    .await
                    .get(&session)
                    .copied()
                    .unwrap_or_default();
                if latest_epoch != spawn_epoch
                    || (!profile
                        && (latest.state != HarnessAuthState::Ready
                            || latest.generation != client.auth_generation()))
                {
                    drop(guard);
                    stop_client(client, "startup-superseded").await;
                    return Err(anyhow!("Claude Code authentication changed during startup"));
                }
                let duplicate = guard.insert(session.clone(), client.clone());
                drop(guard);
                if let Some(stale) = duplicate {
                    stop_client(stale, "duplicate-worker").await;
                }
            }
            Ok(client)
        })
        .await
        .map_err(|e| anyhow!("claude bring-up task failed: {e}"))??;
        Ok(client.register_turn(tx, self.reaper_notify.clone()))
    }

    /// Each live child's unfinished background tasks as `(task id, description)`,
    /// and since when the first of them has run, by session id.
    pub async fn background_tasks(&self) -> HashMap<String, (Vec<(String, String)>, i64)> {
        let live: Vec<_> = self.inner.lock().await.values().cloned().collect();
        live.iter()
            .filter(|client| !client.terminated.load(Ordering::Acquire))
            .filter_map(|client| {
                let turn = client.turn.lock().unwrap();
                let since = turn
                    .background_since
                    .filter(|_| !turn.background.is_empty())?;
                let tasks = turn
                    .background
                    .iter()
                    .map(|(id, description)| (id.clone(), description.clone()))
                    .collect();
                Some((client.session_id.clone(), (tasks, since)))
            })
            .collect()
    }

    /// Stop one of the session's background tasks with Claude Code's `stop_task`.
    /// `Ok(false)` when the session has no such task running.
    pub async fn stop_task(&self, session_id: &str, task_id: &str) -> Result<bool> {
        let Some(client) = self
            .live(session_id)
            .await
            .filter(|client| client.turn.lock().unwrap().background.contains_key(task_id))
        else {
            return Ok(false);
        };
        client
            .control_request(json!({ "subtype": "stop_task", "task_id": task_id }))
            .await?
            .map_err(|msg| anyhow!("Claude Code could not stop the task: {msg}"))?;
        Ok(true)
    }

    /// Whether the session's child holds a segment it started on its own that
    /// no turn is starting to record.
    #[cfg(test)]
    pub async fn has_continuation(&self, session_id: &str) -> bool {
        let live = self.inner.lock().await.get(session_id).cloned();
        live.is_some_and(|client| {
            let turn = client.turn.lock().unwrap();
            turn.unclaimed.is_some() && !turn.recording
        })
    }

    /// The session's live child, for a caller that claims its held segment
    /// under a lock of its own.
    pub(crate) async fn live(&self, session_id: &str) -> Option<Arc<ClaudeClient>> {
        self.inner.lock().await.get(session_id).cloned()
    }

    /// [`ClaudeClient::claim_continuation`] on the session's live child.
    pub async fn claim_continuation(&self, session_id: &str) -> bool {
        self.live(session_id)
            .await
            .is_some_and(|client| client.claim_continuation())
    }

    /// Route the held segment, and what the child writes after it, to a new
    /// turn. The live child is taken as it is: respawning it would lose the segment.
    pub async fn take_continuation(&self, session_id: &str) -> Option<ClaudeContinuation> {
        let live = self.inner.lock().await.get(session_id).cloned()?;
        let held = {
            let turn = live.turn.lock().unwrap();
            turn.sender.is_none() && turn.unclaimed.is_some()
        };
        if !held {
            return None;
        }
        let (tx, rx) = mpsc::unbounded_channel();
        Some((live.register_turn(tx, self.reaper_notify.clone()), rx))
    }

    /// Takes back a child a previous server kept for `chat`. With a `resume_at`, what the
    /// child wrote from there waits for [`Self::resume_turn`]; without, what the previous
    /// server never acknowledged is read as new.
    pub async fn adopt(
        self: &Arc<Self>,
        chat: &Arc<crate::local::chat::ChatHost>,
        adoption: crate::local::harness::Adoption,
    ) -> Result<()> {
        let session = adoption.session_id;
        let mut record: Record = serde_json::from_value(adoption.state).map_err(|error| {
            anyhow!(
                "The kept Claude Code agent of chat {session} has an unreadable record: {error}"
            )
        })?;
        record.generation += 1;
        let kept = keep::attach(&adoption.keep_id).await?;
        let (client, lines) = ClaudeClient::new(
            Arc::downgrade(chat),
            &session,
            kept,
            record,
            UNBOUND,
            adoption.resume_at,
        )?;
        // Before any request: the new generation is what keeps its ids apart.
        client.keeper.set_owner(&client.record())?;
        if let Some(token) = &client.gate {
            let mode = client.config().permission_mode;
            chat.restore_gate_token(
                &session,
                token,
                mode == Some(PermissionMode::Plan),
                mode == Some(PermissionMode::Bypass),
            );
        }
        let session_lock = {
            let mut locks = self.spawn_locks.lock().await;
            locks
                .entry(session.clone())
                .or_insert_with(|| Arc::new(Mutex::new(())))
                .clone()
        };
        let _spawning = session_lock.lock().await;
        if self.forgotten_sessions.lock().await.contains(&session) {
            return Err(anyhow!("Claude session was deleted"));
        }
        let replaced = self.inner.lock().await.insert(session, client.clone());
        if let Some(replaced) = replaced {
            stop_client(replaced, "adopted-duplicate").await;
        }
        tokio::spawn(read_loop(client, lines));
        Ok(())
    }

    /// Routes the output an adopted child held for the turn that resumes on it, from that
    /// turn's checkpoint, to the turn.
    pub async fn resume_turn(&self, session_id: &str, keep_id: &str) -> Option<ClaudeContinuation> {
        let live = self.inner.lock().await.get(session_id).cloned()?;
        if live.keeper.id() != keep_id {
            return None;
        }
        let (tx, rx) = mpsc::unbounded_channel();
        Some((live.register_turn(tx, self.reaper_notify.clone()), rx))
    }

    /// Kill and reap one session's child. The load-bearing interrupt/delete
    /// path: a resident child survives task-abort/`kill_on_drop`, so it must be
    /// killed explicitly; the next turn respawns with `--resume`.
    pub async fn kill_session(&self, session_id: &str) {
        self.kill_session_for(session_id, "session-stop", false)
            .await;
    }

    /// [`Self::kill_session`] for a child the user or a watchdog stopped mid-work, which is
    /// stopped at once.
    pub async fn interrupt_session(&self, session_id: &str) {
        self.kill_session_for(session_id, "session-interrupted", true)
            .await;
    }

    pub async fn interrupt_background(&self, session_id: &str) -> bool {
        let Some(client) = self.live(session_id).await else {
            return false;
        };
        if client.turn.lock().unwrap().background.is_empty() {
            return false;
        }
        self.interrupt_session(session_id).await;
        true
    }

    /// Stops the session's child so its next turn resumes whatever the store
    /// now names. Refused while the child still owes a reply: stopping it would
    /// end its background tasks and lose what it writes about them.
    pub async fn stop_idle(&self, session_id: &str) -> Result<()> {
        let live = self.inner.lock().await.get(session_id).cloned();
        let owes_reply = live.is_some_and(|client| {
            !client.terminated.load(Ordering::Acquire)
                && !client.turn.lock().unwrap().idle(Instant::now())
        });
        if owes_reply {
            return Err(anyhow!(
                "Claude is still finishing a background task. Wait for its reply, or ask Claude to stop the task."
            ));
        }
        self.kill_session_for(session_id, "stopped-idle", false)
            .await;
        Ok(())
    }

    async fn kill_session_for(&self, session_id: &str, reason: &str, interrupt: bool) {
        let epoch = self.next_spawn_epoch.fetch_add(1, Ordering::AcqRel);
        self.spawn_epochs
            .lock()
            .await
            .insert(session_id.to_string(), epoch);
        // Released before the stop, which can take seconds, so other chats' turns go on.
        let client = self.inner.lock().await.remove(session_id);
        if let Some(client) = client {
            stop_client_at(client, reason, Instant::now(), interrupt).await;
        }
    }

    /// Resume or reuse the session's child before invoking its native compaction.
    pub(crate) async fn compact_session(
        self: &Arc<Self>,
        spec: SpawnSpec,
        timeout: Duration,
    ) -> Result<()> {
        let session_id = spec.session_id.clone();
        let (tx, rx) = mpsc::unbounded_channel();
        let result = tokio::time::timeout(timeout, async {
            self.settle_auth(&spec).await;
            let route = self.acquire_turn(spec, tx).await?;
            route.client().compact(rx, timeout).await
        })
        .await
        .map_err(|_| anyhow!("Claude Code compaction exceeded {}s", timeout.as_secs()))
        .and_then(|result| result);
        if let Err(error) = result {
            // The child is still mid-`/compact`; its trailing `result` would
            // otherwise land in whatever turn registers next.
            self.interrupt_session(&session_id).await;
            return Err(error);
        }
        Ok(())
    }

    /// Permanently remove one deleted session's child and reconciliation state.
    pub async fn forget_session(&self, session_id: &str) {
        let session_lock = {
            let mut locks = self.spawn_locks.lock().await;
            locks
                .entry(session_id.to_string())
                .or_insert_with(|| Arc::new(Mutex::new(())))
                .clone()
        };
        let _spawning = session_lock.lock().await;
        self.forgotten_sessions
            .lock()
            .await
            .insert(session_id.to_string());
        self.kill_session_for(session_id, "session-deleted", false)
            .await;
        drop(_spawning);
        self.spawn_epochs.lock().await.remove(session_id);
        self.spawn_locks.lock().await.remove(session_id);
    }

    /// Stops every child, unless this server is handing them to the next.
    pub async fn shutdown(&self) {
        if keep::handing_off() {
            return;
        }
        let clients = self
            .inner
            .lock()
            .await
            .drain()
            .map(|(_, client)| client)
            .collect::<Vec<_>>();
        // The shutdown already ended their turns without telling them.
        futures::future::join_all(
            clients
                .into_iter()
                .map(|client| stop_client_at(client, "shutdown", Instant::now(), true)),
        )
        .await;
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const IDLE_TIMEOUT: Duration = IdlePolicy::DEFAULT.idle_timeout;

    #[cfg(unix)]
    async fn test_client(
        session_id: &str,
        started_at: Instant,
        idle_since: Instant,
        shell: &str,
    ) -> Arc<ClaudeClient> {
        kept_test_client(session_id, started_at, idle_since, shell, Weak::new())
            .await
            .0
    }

    /// A client of `shell` run in a keeper, and its output, which no reader reads yet.
    #[cfg(unix)]
    async fn kept_test_client(
        session_id: &str,
        started_at: Instant,
        idle_since: Instant,
        shell: &str,
        chat: Weak<crate::local::chat::ChatHost>,
    ) -> (Arc<ClaudeClient>, KeptLines) {
        let mut command = crate::process::command("sh");
        command.args(["-c", shell]);
        let record = test_record(session_id);
        let kept = keep::spawn(keep::Keep {
            command: &command,
            io: keep::Io::Pipes { stderr: None },
            retain: keep::LOSSLESS,
            owner: record.owner(session_id),
        })
        .await
        .unwrap();
        let (mut client, lines) =
            ClaudeClient::new(chat, session_id, kept, record, 0, None).unwrap();
        let only = Arc::get_mut(&mut client).unwrap();
        only.started_at = started_at;
        only.turn.get_mut().unwrap().idle_since = idle_since;
        (client, lines)
    }

    #[cfg(unix)]
    fn test_record(session_id: &str) -> Record {
        Record {
            config: cfg(None, None, None, false),
            gate: Some(format!("gate-{session_id}")),
            auth: AuthIdentity::default(),
            generation: 0,
            started_at_ms: crate::store::now_ms(),
            background: BTreeMap::new(),
            invocation_model: None,
            skills: None,
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_stopped_worker_gives_back_only_the_steers_it_was_handed() {
        if !crate::config::in_test_child(&[]) {
            return;
        }
        let chat = Arc::new(crate::local::chat::ChatHost::new(
            Arc::new(crate::local::opencode::AgentHost::new(None)),
            Arc::new(crate::local::codex::CodexHost::new()),
            Arc::new(ClaudeHost::new()),
        ));
        let store = crate::store::Store::open().unwrap();
        crate::local::chat::steering_tests::add_chat_session(&store, "chat");
        let steer = |id: &str| crate::local::chat::SteerMessage {
            id: id.into(),
            display: id.into(),
            text: id.into(),
            client_turn_id: None,
            orx: None,
            sent_at: 1,
        };
        let now = Instant::now();
        let old = kept_test_client("chat", now, now, "cat >/dev/null", Arc::downgrade(&chat))
            .await
            .0;
        let new = kept_test_client("chat", now, now, "cat >/dev/null", Arc::downgrade(&chat))
            .await
            .0;
        for (client, id) in [(&old, "q_old"), (&new, "q_new")] {
            chat.queue_steer("chat", &steer(id), &store).unwrap();
            client.send_steer(&steer(id)).await.unwrap();
        }

        stop_client(old, "duplicate-worker").await;

        let states = chat
            .queued_items("chat")
            .iter()
            .map(|item| {
                (
                    item["id"].as_str().unwrap().to_string(),
                    item["dispatchState"].as_str().unwrap().to_string(),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            states,
            [
                ("q_old".to_string(), "queued".to_string()),
                ("q_new".to_string(), "steering".to_string())
            ]
        );
        terminate_client(&new).await;
    }

    #[cfg(unix)]
    async fn install_test_client(host: &ClaudeHost, client: Arc<ClaudeClient>) {
        host.spawn_locks
            .lock()
            .await
            .insert(client.session_id.clone(), Arc::new(Mutex::new(())));
        host.inner
            .lock()
            .await
            .insert(client.session_id.clone(), client);
    }

    /// A fake CLI, read by the real read loop, that writes back each line it is
    /// sent and answers a user message with `REPLY`. A prompt containing
    /// `RESUMES_FIRST` finds it resuming on its own with `TASK_DONE` before the echo.
    #[cfg(unix)]
    pub(crate) async fn echo_worker(session_id: &str) -> (Arc<ClaudeHost>, Arc<ClaudeClient>) {
        let host = ready_host();
        let client = chat_echo_worker(&host, session_id, Weak::new()).await;
        (host, client)
    }

    #[cfg(unix)]
    pub(crate) fn ready_host() -> Arc<ClaudeHost> {
        let host = Arc::new(ClaudeHost::new());
        host.auth.write().unwrap().state = HarnessAuthState::Ready;
        host
    }

    /// [`echo_worker`] on `host`, recording what the child starts on its own in `chat`.
    #[cfg(unix)]
    pub(crate) async fn chat_echo_worker(
        host: &ClaudeHost,
        session_id: &str,
        chat: Weak<crate::local::chat::ChatHost>,
    ) -> Arc<ClaudeClient> {
        let shell = r#"while IFS= read -r line; do
            case "$line" in *RESUMES_FIRST*)
                printf '%s\n' '{"type":"system","subtype":"init"}' '{"type":"assistant","message":{"id":"resumed","content":[{"type":"text","text":"TASK_DONE"}]}}' '{"type":"result","subtype":"success"}' ;;
            esac
            printf '%s\n' "$line"
            case "$line" in *'"type":"user"'*)
                printf '%s\n' '{"type":"assistant","message":{"id":"reply","content":[{"type":"text","text":"REPLY"}]}}' '{"type":"result","subtype":"success"}' ;;
            *'"subtype":"stop_task"'*)
                request=${line#*'"request_id":"'}
                request=${request%%'"'*}
                task=${line#*'"task_id":"'}
                task=${task%%'"'*}
                printf '{"type":"system","subtype":"task_notification","task_id":"%s","status":"stopped"}\n' "$task"
                printf '{"type":"control_response","response":{"subtype":"success","request_id":"%s"}}\n' "$request" ;;
            esac
        done"#;
        scripted_worker(host, session_id, shell, chat).await
    }

    /// A fake CLI running `shell` in a keeper, read by the real read loop.
    #[cfg(unix)]
    pub(crate) async fn scripted_worker(
        host: &ClaudeHost,
        session_id: &str,
        shell: &str,
        chat: Weak<crate::local::chat::ChatHost>,
    ) -> Arc<ClaudeClient> {
        let now = Instant::now();
        let (client, lines) = kept_test_client(session_id, now, now, shell, chat).await;
        tokio::spawn(read_loop(client.clone(), lines));
        install_test_client(host, client.clone()).await;
        client
    }

    /// Lets go of `client` the way a server that exits does, leaving its child to a successor.
    #[cfg(unix)]
    pub(crate) fn leave_for_successor(client: &ClaudeClient) {
        client.terminated.store(true, Ordering::Release);
        client.keeper.detach();
    }

    /// A successor's [`ClaudeHost::adopt`] of `client`'s child, from its owner record.
    #[cfg(unix)]
    pub(crate) async fn adopt_in(
        chat: &Arc<crate::local::chat::ChatHost>,
        client: &ClaudeClient,
        resume_at: Option<u64>,
    ) -> Result<Arc<ClaudeClient>> {
        let state = keep::entries()
            .unwrap()
            .into_iter()
            .find(|entry| entry.id == client.keeper.id())
            .and_then(|entry| match entry.owner {
                keep::Record::Known(keep::Owner::Agent { state, .. }) => Some(state),
                _ => None,
            })
            .expect("the kept child has an agent record");
        chat.claude
            .adopt(
                chat,
                crate::local::harness::Adoption {
                    keep_id: client.keeper.id().to_string(),
                    session_id: client.session_id.clone(),
                    state,
                    resume_at,
                    commands: Vec::new(),
                },
            )
            .await?;
        Ok(chat.claude.live(&client.session_id).await.unwrap())
    }

    /// Writes `text` to the fake CLI as one line.
    #[cfg(unix)]
    pub(crate) async fn type_line(client: &ClaudeClient, text: &str) {
        client
            .stdin
            .lock()
            .await
            .as_mut()
            .unwrap()
            .write_all(format!("{text}\n").as_bytes())
            .await
            .unwrap();
    }

    #[cfg(unix)]
    pub(crate) fn chat_with(host: &Arc<ClaudeHost>) -> Arc<crate::local::chat::ChatHost> {
        Arc::new(crate::local::chat::ChatHost::new(
            Arc::new(crate::local::opencode::AgentHost::new(None)),
            Arc::new(crate::local::codex::CodexHost::new()),
            host.clone(),
        ))
    }

    /// Runs one prompted turn on the worker to its result.
    #[cfg(unix)]
    pub(crate) async fn serve_turn(host: &ClaudeHost, client: &Arc<ClaudeClient>) {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let route = client.register_turn(tx, host.reaper_notify.clone());
        assert!(!route.served());
        client.send_user_message("first").await.unwrap();
        while let Some(TurnEvent::Line(line, offset)) = rx.recv().await {
            if line["type"] == "result" {
                // As the turn's last checkpoint would.
                client.keeper.ack(offset);
                break;
            }
        }
    }

    /// Makes the fake CLI write `lines`, and returns once the read loop has handled them.
    #[cfg(unix)]
    pub(crate) async fn emit(client: &ClaudeClient, lines: &[Value]) {
        let request_id = format!("sync-{}", client.next_id.fetch_add(1, Ordering::Relaxed));
        let (tx, rx) = oneshot::channel();
        client
            .pending
            .lock()
            .unwrap()
            .insert(request_id.clone(), tx);
        let sync = json!({"type": "control_response",
            "response": {"subtype": "success", "request_id": request_id}});
        let mut input = String::new();
        for line in lines.iter().chain([&sync]) {
            input.push_str(&line.to_string());
            input.push('\n');
        }
        client
            .stdin
            .lock()
            .await
            .as_mut()
            .unwrap()
            .write_all(input.as_bytes())
            .await
            .unwrap();
        rx.await.unwrap().unwrap();
    }

    fn cfg(
        mode: Option<PermissionMode>,
        effort: Option<&str>,
        model: Option<&str>,
        bridge: bool,
    ) -> SpawnConfig {
        SpawnConfig {
            permission_mode: mode,
            effort: effort.map(str::to_string),
            model: model.map(str::to_string),
            native_store: NativeStore::Isolated,
            profile: None,
            alphaxiv_signed_in: false,
            bridge_active: bridge,
            bin: None,
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn bash_inherits_the_selected_model_without_an_input_hook() {
        use std::os::unix::fs::PermissionsExt;

        let repo = crate::store::data_dir().join(format!("invocation-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&repo).unwrap();
        let bin = repo.join("claude");
        std::fs::write(
            &bin,
            r#"#!/bin/sh
while IFS= read -r input; do
    printf '{"type":"system","identity":%s}\n' "$ORX_INVOCATION_CONTEXT"
done
"#,
        )
        .unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o700)).unwrap();
        let host = Arc::new(ClaudeHost::new());
        host.auth.write().unwrap().state = HarnessAuthState::Ready;
        let chat = Arc::new(crate::local::chat::ChatHost::new(
            Arc::new(crate::local::opencode::AgentHost::new(None)),
            Arc::new(crate::local::codex::CodexHost::new()),
            host.clone(),
        ));
        for (selected, resolved) in [
            ("haiku", Some("claude-haiku-5-5")),
            ("sonnet[1m]", Some("claude-sonnet-5-5")),
            ("sonnet[1m]", Some("claude-sonnet-5-5")),
            ("sonnet[1m]", Some("claude-sonnet-6-0")),
            ("custom-model", None),
        ] {
            *chat.harnesses.lock().await = Some((
                Instant::now(),
                json!({"harnesses":[{
                    "id":"claude-code", "models":[{"id":selected,"resolvedModel":resolved}]
                }]}),
            ));
            let mut config = cfg(Some(PermissionMode::Auto), None, Some(selected), false);
            config.bin = Some(bin.clone());
            let (tx, mut rx) = mpsc::unbounded_channel();
            let route = host
                .acquire_turn(
                    SpawnSpec {
                        chat: chat.clone(),
                        session_id: "invocation-test".into(),
                        repo: repo.clone(),
                        playbook: repo.join("playbook"),
                        resume: None,
                        fork_at: None,
                        config,
                        skills: None,
                    },
                    tx,
                )
                .await
                .unwrap();
            route.client().send_user_message("Run orx").await.unwrap();
            let event = tokio::time::timeout(Duration::from_secs(5), rx.recv())
                .await
                .unwrap()
                .unwrap();
            let TurnEvent::Line(event, _) = event else {
                panic!("Claude exited before replying")
            };
            let identity: crate::store::InvocationIdentity =
                serde_json::from_value(event["identity"].clone()).unwrap();
            assert_eq!(identity.harness, "claude-code");
            assert_eq!(identity.model, resolved.unwrap_or(selected));
            assert_eq!(route.client().config().model.as_deref(), Some(selected));
            let settings: Value = serde_json::from_slice(
                &std::fs::read(write_settings(&repo, false).unwrap()).unwrap(),
            )
            .unwrap();
            assert!(settings["hooks"]["PreToolUse"]
                .as_array()
                .unwrap()
                .is_empty());
            drop(route);
        }
        host.shutdown().await;
        std::fs::remove_dir_all(repo).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn as_root_bypass_needs_the_users_confirmation() {
        use std::os::unix::fs::PermissionsExt;

        if !crate::config::in_test_child(&["IS_SANDBOX"]) {
            return;
        }
        crate::local::harness::claude::TEST_RUNS_AS_ROOT.store(true, Ordering::Relaxed);
        let repo = crate::store::data_dir().join("root-bypass");
        std::fs::create_dir_all(&repo).unwrap();
        let bin = repo.join("claude");
        std::fs::write(
            &bin,
            r#"#!/bin/sh
allow=false
for arg; do [ "$arg" = --allow-dangerously-skip-permissions ] && allow=true; done
while IFS= read -r input; do
    printf '{"type":"system","allow":%s,"sandbox":"%s"}\n' "$allow" "$IS_SANDBOX"
done
"#,
        )
        .unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o700)).unwrap();
        let host = Arc::new(ClaudeHost::new());
        host.auth.write().unwrap().state = HarnessAuthState::Ready;
        let chat = Arc::new(crate::local::chat::ChatHost::new(
            Arc::new(crate::local::opencode::AgentHost::new(None)),
            Arc::new(crate::local::codex::CodexHost::new()),
            host.clone(),
        ));
        let spawn = |session: &str, mode| {
            let mut config = cfg(Some(mode), None, None, false);
            config.bin = Some(bin.clone());
            let (tx, rx) = mpsc::unbounded_channel();
            let spec = SpawnSpec {
                chat: chat.clone(),
                session_id: session.into(),
                repo: repo.clone(),
                playbook: repo.join("playbook"),
                resume: None,
                fork_at: None,
                config,
                skills: None,
            };
            let host = host.clone();
            async move { (host.acquire_turn(spec, tx).await, rx) }
        };
        let launched = |session: &'static str, mode| {
            let spawn = spawn(session, mode);
            async move {
                let (route, mut rx) = spawn.await;
                let route = route.unwrap();
                route.client().send_user_message("hi").await.unwrap();
                let Some(TurnEvent::Line(event, _)) =
                    tokio::time::timeout(Duration::from_secs(5), rx.recv())
                        .await
                        .unwrap()
                else {
                    panic!("Claude exited before replying")
                };
                (event["allow"].clone(), event["sandbox"].clone())
            }
        };

        assert_eq!(
            launched("root-auto", PermissionMode::Auto).await,
            (json!(false), json!(""))
        );
        let refused = spawn("root-bypass", PermissionMode::Bypass).await.0;
        assert!(refused
            .err()
            .unwrap()
            .downcast_ref::<crate::local::harness::claude::RootBypassUnconfirmed>()
            .is_some());

        crate::telemetry::set_claude_root_full_access(true).unwrap();
        assert_eq!(
            launched("root-bypass-confirmed", PermissionMode::Bypass).await,
            (json!(true), json!("1"))
        );
        host.shutdown().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn compaction_waits_for_its_echo_before_accepting_a_result() {
        for failed in [false, true] {
            let now = Instant::now();
            let client = test_client("compact", now, now, "cat >/dev/null").await;
            let (tx, rx) = mpsc::unbounded_channel();
            for line in [
                json!({"type": "result", "subtype": "success"}),
                json!({"type": "user", "message": {"content": "previous message"}}),
                json!({"type": "result", "subtype": "error_during_execution", "is_error": true}),
                json!({"type": "user", "message": {"content": "/compact"}}),
                json!({"type": "result", "subtype": "success", "is_error": failed}),
            ] {
                tx.send(TurnEvent::Line(line, 0)).unwrap();
            }
            let result = client.compact(rx, Duration::from_secs(1)).await;
            terminate_client(&client).await;
            assert_eq!(result.is_err(), failed);
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn compaction_uses_native_status_outcome_without_a_user_echo() {
        for outcome in ["success", "failed"] {
            let now = Instant::now();
            let client = test_client("compact", now, now, "cat >/dev/null").await;
            let (tx, rx) = mpsc::unbounded_channel();
            for line in [
                json!({"type": "system", "subtype": "compact_boundary"}),
                json!({"type": "result", "subtype": "success", "is_error": false}),
                json!({"type": "system", "subtype": "status", "status": "compacting"}),
                json!({"type": "system", "subtype": "status", "status": null,
                    "compact_result": outcome, "compact_error": "Not enough messages to compact."}),
                json!({"type": "system", "subtype": "init"}),
                json!({"type": "result", "subtype": "success", "is_error": false, "local_command": "compact"}),
            ] {
                tx.send(TurnEvent::Line(line, 0)).unwrap();
            }
            let result = client.compact(rx, Duration::from_secs(1)).await;
            terminate_client(&client).await;
            if outcome == "failed" {
                assert_eq!(
                    result.unwrap_err().to_string(),
                    "claude /compact failed: Not enough messages to compact."
                );
            } else {
                assert!(result.is_ok());
            }
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn compaction_requires_confirmation_after_its_live_status() {
        for boundary in [false, true] {
            let now = Instant::now();
            let client = test_client("compact", now, now, "cat >/dev/null").await;
            let (tx, rx) = mpsc::unbounded_channel();
            tx.send(TurnEvent::Line(
                json!({"type": "system", "subtype": "status", "status": "compacting"}),
                0,
            ))
            .unwrap();
            if boundary {
                tx.send(TurnEvent::Line(
                    json!({"type": "system", "subtype": "compact_boundary"}),
                    0,
                ))
                .unwrap();
            }
            tx.send(TurnEvent::Line(
                json!({"type": "result", "subtype": "success", "is_error": false}),
                0,
            ))
            .unwrap();
            let result = client.compact(rx, Duration::from_secs(1)).await;
            terminate_client(&client).await;
            assert_eq!(result.is_ok(), boundary);
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn compaction_does_not_succeed_from_replayed_results_without_its_echo() {
        let now = Instant::now();
        let client = test_client("compact", now, now, "cat >/dev/null").await;
        let (tx, rx) = mpsc::unbounded_channel();
        tx.send(TurnEvent::Line(
            json!({"type": "result", "subtype": "success"}),
            0,
        ))
        .unwrap();
        let result = client.compact(rx, Duration::from_millis(10)).await;
        terminate_client(&client).await;
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("did not finish /compact"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn compaction_reports_a_closed_child_after_its_echo() {
        let now = Instant::now();
        let client = test_client("compact", now, now, "cat >/dev/null").await;
        let (tx, rx) = mpsc::unbounded_channel();
        tx.send(TurnEvent::Line(
            json!({"type": "user", "message": {"content": [{"type": "text", "text": "/compact"}]}}),
            0,
        ))
        .unwrap();
        tx.send(TurnEvent::Closed).unwrap();
        let result = client.compact(rx, Duration::from_secs(1)).await;
        terminate_client(&client).await;
        assert_eq!(
            result.unwrap_err().to_string(),
            "claude closed during /compact"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn compaction_timeout_reaps_the_acquired_worker_and_releases_its_route() {
        let now = Instant::now();
        let host = Arc::new(ClaudeHost::new());
        host.auth.write().unwrap().state = HarnessAuthState::Ready;
        let client = test_client("compact", now, now, "cat >/dev/null").await;
        install_test_client(&host, client.clone()).await;
        let chat = Arc::new(crate::local::chat::ChatHost::new(
            Arc::new(crate::local::opencode::AgentHost::new(None)),
            Arc::new(crate::local::codex::CodexHost::new()),
            host.clone(),
        ));
        let result = host
            .compact_session(
                SpawnSpec {
                    chat,
                    session_id: "compact".into(),
                    repo: PathBuf::new(),
                    playbook: PathBuf::new(),
                    resume: Some("saved-native-id".into()),
                    fork_at: None,
                    config: client.config(),
                    skills: None,
                },
                Duration::from_millis(10),
            )
            .await;
        assert!(result.is_err());
        assert!(client.terminated.load(Ordering::Acquire));
        assert!(!host.inner.lock().await.contains_key("compact"));
        assert!(client.turn.lock().unwrap().sender.is_none());
    }

    #[test]
    fn native_permission_status_reports_fallback_and_ignores_unrelated_events() {
        assert_eq!(
            reported_permission_mode(
                &json!({"type":"system","subtype":"status","permissionMode":"default"})
            ),
            Some(PermissionMode::Ask)
        );
        assert_eq!(
            reported_permission_mode(
                &json!({"type":"system","subtype":"init","permissionMode":"auto"})
            ),
            Some(PermissionMode::Auto)
        );
        assert_eq!(
            reported_permission_mode(
                &json!({"type":"system","subtype":"status","status":"compacting"})
            ),
            None
        );
        assert_eq!(
            reported_permission_mode(&json!({"type":"assistant","permissionMode":"default"})),
            None
        );
        assert_eq!(
            reported_permission_mode(
                &json!({"type":"system","subtype":"status","permissionMode":"unknown"})
            ),
            None
        );
    }

    #[test]
    fn lifecycle_reaps_idle_and_stale_workers_at_the_boundaries() {
        let now = Instant::now();
        let recent_start = now - Duration::from_secs(20 * 60);
        let mut slot = TurnSlot::new(now - IDLE_TIMEOUT + Duration::from_secs(1), 0);

        assert_eq!(slot.stop_reason(recent_start, now, IDLE_TIMEOUT), None);

        slot.idle_since = now - IDLE_TIMEOUT;
        assert_eq!(
            slot.stop_reason(recent_start, now, IDLE_TIMEOUT),
            Some(LifecycleStopReason::IdleExpired)
        );

        // A turn just released may be one the user stopped; its stop goes first.
        slot.idle_since = now;
        assert_eq!(slot.stop_reason(now - STALE_AFTER, now, IDLE_TIMEOUT), None);
        slot.idle_since = now - REAPER_INTERVAL;
        assert_eq!(
            slot.stop_reason(now - STALE_AFTER, now, IDLE_TIMEOUT),
            Some(LifecycleStopReason::Stale)
        );
    }

    #[test]
    fn lifecycle_never_reaps_an_active_turn_and_release_starts_idle_clock() {
        let now = Instant::now();
        let started_at = now - STALE_AFTER - Duration::from_secs(1);
        let mut slot = TurnSlot::new(started_at, 0);
        let (tx, _rx) = mpsc::unbounded_channel();
        slot.register(tx.clone());

        assert_eq!(slot.stop_reason(started_at, now, IDLE_TIMEOUT), None);

        let released_at = now + Duration::from_secs(5);
        assert!(slot.release(&tx, released_at));
        assert_eq!(slot.idle_since, released_at);
        assert_eq!(
            slot.stop_reason(started_at, released_at, IDLE_TIMEOUT),
            None
        );
        assert_eq!(
            slot.stop_reason(started_at, released_at + REAPER_INTERVAL, IDLE_TIMEOUT),
            Some(LifecycleStopReason::Stale)
        );
    }

    #[test]
    fn stale_route_drop_cannot_clear_a_successor_turn() {
        let now = Instant::now();
        let mut slot = TurnSlot::new(now, 0);
        let (old_tx, _old_rx) = mpsc::unbounded_channel();
        let (new_tx, _new_rx) = mpsc::unbounded_channel();
        slot.register(old_tx.clone());
        slot.register(new_tx);

        assert!(!slot.release(&old_tx, now + Duration::from_secs(1)));
        assert!(slot.sender.is_some());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn output_the_child_starts_after_a_turn_waits_for_the_next_turn() {
        let (host, client) = echo_worker("resumes").await;
        let init = json!({"type": "system", "subtype": "init"});
        let reply = json!({"type": "assistant", "message": {"content": [{"type": "text", "text": "TASK_DONE"}]}});
        let result = json!({"type": "result", "subtype": "success"});

        emit(&client, std::slice::from_ref(&init)).await;
        assert!(!host.has_continuation("resumes").await);

        serve_turn(&host, &client).await;
        emit(&client, &[init.clone(), reply.clone(), result.clone()]).await;
        assert!(host.has_continuation("resumes").await);
        host.reap_expired_at(Instant::now() + STALE_AFTER, IdlePolicy::DEFAULT)
            .await;
        assert!(host.inner.lock().await.contains_key("resumes"));

        assert!(host.claim_continuation("resumes").await);
        assert!(!host.has_continuation("resumes").await);
        assert!(!host.claim_continuation("resumes").await);
        let (route, mut rx) = host.take_continuation("resumes").await.unwrap();
        assert!(route.served());
        for expected in [init, reply, result] {
            assert!(matches!(rx.recv().await, Some(TurnEvent::Line(line, _)) if line == expected));
        }
        assert!(host.take_continuation("resumes").await.is_none());
        drop(route);
        host.shutdown().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_held_segment_from_an_exited_child_ends_its_turn() {
        let (host, client) = echo_worker("exits").await;
        serve_turn(&host, &client).await;
        let init = json!({"type": "system", "subtype": "init"});
        emit(&client, std::slice::from_ref(&init)).await;
        terminate_client(&client).await;

        let (_route, mut rx) = host.take_continuation("exits").await.unwrap();
        assert!(matches!(rx.recv().await, Some(TurnEvent::Line(line, _)) if line == init));
        assert!(matches!(rx.recv().await, Some(TurnEvent::Closed)));
        host.shutdown().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn an_ending_turn_takes_what_was_routed_to_it_and_later_output_is_held() {
        let (host, client) = echo_worker("ending").await;
        serve_turn(&host, &client).await;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let route = client.register_turn(tx, host.reaper_notify.clone());
        let init = json!({"type": "system", "subtype": "init"});

        emit(&client, std::slice::from_ref(&init)).await;
        assert!(matches!(route.end(&mut rx), Some(TurnEvent::Line(line, _)) if line == init));
        assert!(route.end(&mut rx).is_none());

        emit(&client, std::slice::from_ref(&init)).await;
        assert!(host.has_continuation("ending").await);
        drop(route);
        host.shutdown().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn reaper_keeps_a_worker_whose_task_just_finished_until_it_reports() {
        let host = ready_host();
        let reporting = chat_echo_worker(&host, "reporting", Weak::new()).await;
        let newer = chat_echo_worker(&host, "newer", Weak::new()).await;
        serve_turn(&host, &reporting).await;
        serve_turn(&host, &newer).await;
        let finished = json!({"type": "system", "subtype": "task_notification", "task_id": "t"});
        emit(&reporting, &[finished]).await;

        let evictable = Instant::now() + crate::local::agent_lifecycle::MIN_IDLE_BEFORE_LIMIT;
        host.reap_expired_at(evictable, IdlePolicy::LOW_MEMORY)
            .await;
        assert!(host.inner.lock().await.contains_key("reporting"));
        host.reap_expired_at(Instant::now() + TASK_REPORT_GRACE, IdlePolicy::LOW_MEMORY)
            .await;
        assert!(!host.inner.lock().await.contains_key("reporting"));
        host.shutdown().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn background_tasks_are_listed_from_the_first_start_until_the_last_finishes() {
        let (host, client) = echo_worker("listed").await;
        let started = |id: &str, description: &str| json!({"type": "system", "subtype": "task_started", "task_id": id, "description": description});
        let finished =
            |id: &str| json!({"type": "system", "subtype": "task_notification", "task_id": id});
        assert!(host.background_tasks().await.is_empty());

        emit(&client, &[started("a", "Train the baseline")]).await;
        let (_, since) = host.background_tasks().await.remove("listed").unwrap();
        emit(&client, &[started("b", "Watch the run"), finished("a")]).await;
        assert_eq!(
            host.background_tasks().await.remove("listed"),
            Some((vec![("b".into(), "Watch the run".into())], since)),
            "a task still runs since the first began"
        );

        emit(
            &client,
            &[
                json!({"type": "system", "subtype": "task_updated", "task_id": "b",
                    "patch": {"description": "Watch run 2"}}),
                json!({"type": "system", "subtype": "background_tasks_changed",
                    "tasks": [{"task_id": "b"}, {"task_id": "c", "description": "Sweep"}]}),
            ],
        )
        .await;
        assert_eq!(
            host.background_tasks().await.remove("listed").unwrap().0,
            [
                ("b".into(), "Watch run 2".into()),
                ("c".into(), "Sweep".into())
            ],
            "the level keeps a description the edge gave"
        );

        assert!(host.stop_task("listed", "b").await.unwrap());
        assert_eq!(
            host.background_tasks().await.remove("listed"),
            Some((vec![("c".into(), "Sweep".into())], since))
        );
        emit(&client, &[finished("c")]).await;
        assert!(host.background_tasks().await.is_empty());
        host.shutdown().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn reaper_keeps_a_worker_until_its_background_tasks_finish() {
        let (host, client) = echo_worker("background").await;
        let started =
            |id: &str| json!({"type": "system", "subtype": "task_started", "task_id": id});
        emit(&client, &[started("shell"), started("agent")]).await;

        let later = Instant::now() + STALE_AFTER;
        for policy in [IdlePolicy::DEFAULT, IdlePolicy::LOW_MEMORY] {
            host.reap_expired_at(later, policy).await;
            assert!(host.inner.lock().await.contains_key("background"));
        }

        emit(
            &client,
            &[
                json!({"type": "system", "subtype": "background_tasks_changed",
                "tasks": [{"task_id": "agent"}]}),
            ],
        )
        .await;
        host.reap_expired_at(later, IdlePolicy::DEFAULT).await;
        assert!(host.inner.lock().await.contains_key("background"));

        emit(
            &client,
            &[json!({"type": "system", "subtype": "task_notification",
                "task_id": "agent", "status": "completed"})],
        )
        .await;
        host.reap_expired_at(later, IdlePolicy::DEFAULT).await;
        assert!(!host.inner.lock().await.contains_key("background"));
        assert!(client.terminated.load(Ordering::Acquire));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn changed_skills_spare_a_busy_worker_and_respawn_an_idle_one() {
        let host = ready_host();
        let chat = Arc::new(crate::local::chat::ChatHost::new(
            Arc::new(crate::local::opencode::AgentHost::new(None)),
            Arc::new(crate::local::codex::CodexHost::new()),
            host.clone(),
        ));
        let spec = |session: &str| SpawnSpec {
            chat: chat.clone(),
            session_id: session.into(),
            repo: PathBuf::new(),
            playbook: PathBuf::new(),
            resume: None,
            fork_at: None,
            config: cfg(None, None, None, false),
            skills: Some(2),
        };

        let busy = chat_echo_worker(&host, "busy", Weak::new()).await;
        emit(
            &busy,
            &[json!({"type": "system", "subtype": "task_started", "task_id": "shell"})],
        )
        .await;
        let (tx, _rx) = mpsc::unbounded_channel();
        host.acquire_turn(spec("busy"), tx).await.unwrap();
        assert!(!busy.terminated.load(Ordering::Acquire));

        let idle = chat_echo_worker(&host, "idle", Weak::new()).await;
        let (tx, _rx) = mpsc::unbounded_channel();
        let _ = host.acquire_turn(spec("idle"), tx).await;
        assert!(idle.terminated.load(Ordering::Acquire));
        host.shutdown().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn reaper_keeps_active_stale_worker_then_reaps_it_after_release() {
        let now = Instant::now();
        let host = ClaudeHost::new();
        let client = test_client(
            "active-stale",
            now - STALE_AFTER - Duration::from_secs(1),
            now,
            "cat >/dev/null",
        )
        .await;
        install_test_client(&host, client.clone()).await;
        let (tx, _rx) = mpsc::unbounded_channel();
        let route = client.register_turn(tx, host.reaper_notify.clone());

        host.reap_expired_at(now, IdlePolicy::DEFAULT).await;
        assert!(host.inner.lock().await.contains_key("active-stale"));

        drop(route);
        host.reap_expired_at(
            Instant::now() + Duration::from_secs(60),
            IdlePolicy::DEFAULT,
        )
        .await;
        assert!(!host.inner.lock().await.contains_key("active-stale"));
        assert!(client.terminated.load(Ordering::Acquire));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn reaper_honors_idle_timeout_and_stale_age() {
        let now = Instant::now();
        let host = ClaudeHost::new();
        let idle = test_client(
            "idle",
            now - Duration::from_secs(20 * 60),
            now - IDLE_TIMEOUT,
            "cat >/dev/null",
        )
        .await;
        let stale = test_client(
            "stale",
            now - STALE_AFTER,
            now - REAPER_INTERVAL,
            "cat >/dev/null",
        )
        .await;
        install_test_client(&host, idle.clone()).await;
        install_test_client(&host, stale.clone()).await;

        host.reap_expired_at(now, IdlePolicy::DEFAULT).await;

        let clients = host.inner.lock().await;
        assert!(!clients.contains_key("idle"));
        assert!(!clients.contains_key("stale"));
        drop(clients);
        assert!(idle.terminated.load(Ordering::Acquire));
        assert!(stale.terminated.load(Ordering::Acquire));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn reaper_keeps_only_the_most_recent_idle_worker_on_low_memory() {
        let now = Instant::now();
        let host = ClaudeHost::new();
        let recent = test_client(
            "recent",
            now,
            now - Duration::from_secs(40),
            "cat >/dev/null",
        )
        .await;
        let older = test_client(
            "older",
            now,
            now - Duration::from_secs(60),
            "cat >/dev/null",
        )
        .await;
        let active = test_client(
            "active",
            now,
            now - Duration::from_secs(90),
            "cat >/dev/null",
        )
        .await;
        install_test_client(&host, recent.clone()).await;
        install_test_client(&host, older.clone()).await;
        install_test_client(&host, active.clone()).await;
        let (tx, _rx) = mpsc::unbounded_channel();
        let _route = active.register_turn(tx, host.reaper_notify.clone());

        host.reap_expired_at(now, IdlePolicy::LOW_MEMORY).await;

        let clients = host.inner.lock().await;
        assert!(clients.contains_key("recent"));
        assert!(clients.contains_key("active"));
        assert!(!clients.contains_key("older"));
        drop(clients);
        assert!(older.terminated.load(Ordering::Acquire));
        host.shutdown().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn exited_worker_is_released_instead_of_kept_warm() {
        let now = Instant::now();
        let host = ClaudeHost::new();
        let warm = test_client("warm", now, now - Duration::from_secs(60), "cat >/dev/null").await;
        let exited = test_client("exited", now, now - Duration::from_secs(40), "exit 0").await;
        exited.keeper.wait().await;
        install_test_client(&host, warm.clone()).await;
        install_test_client(&host, exited.clone()).await;

        host.reap_expired_at(now, IdlePolicy::LOW_MEMORY).await;

        let clients = host.inner.lock().await;
        assert!(clients.contains_key("warm"));
        assert!(!clients.contains_key("exited"));
        drop(clients);
        assert!(!warm.terminated.load(Ordering::Acquire));
        assert!(exited.terminated.load(Ordering::Acquire));
        host.shutdown().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn turn_registration_wins_a_race_with_the_reaper() {
        let now = Instant::now();
        let host = Arc::new(ClaudeHost::new());
        let client = test_client(
            "racing",
            now - Duration::from_secs(20 * 60),
            now - IDLE_TIMEOUT,
            "cat >/dev/null",
        )
        .await;
        install_test_client(&host, client.clone()).await;
        let session_lock = host.spawn_locks.lock().await.get("racing").unwrap().clone();
        let acquiring = session_lock.lock().await;
        let (started_tx, started_rx) = oneshot::channel();
        let reaping = {
            let host = host.clone();
            tokio::spawn(async move {
                let _ = started_tx.send(());
                host.reap_expired_at(now, IdlePolicy::DEFAULT).await;
            })
        };
        started_rx.await.unwrap();

        let (tx, _rx) = mpsc::unbounded_channel();
        let route = client.register_turn(tx, host.reaper_notify.clone());
        drop(acquiring);
        reaping.await.unwrap();

        assert!(host.inner.lock().await.contains_key("racing"));
        drop(route);
        host.shutdown().await;
    }

    #[tokio::test]
    async fn deleted_session_tombstone_rejects_future_turns() {
        let host = Arc::new(ClaudeHost::new());
        let chat = Arc::new(crate::local::chat::ChatHost::new(
            Arc::new(crate::local::opencode::AgentHost::new(None)),
            Arc::new(crate::local::codex::CodexHost::new()),
            host.clone(),
        ));
        host.forget_session("deleted").await;
        let (tx, _rx) = mpsc::unbounded_channel();
        let result = host
            .acquire_turn(
                SpawnSpec {
                    chat,
                    session_id: "deleted".to_string(),
                    repo: PathBuf::new(),
                    playbook: PathBuf::new(),
                    resume: None,
                    fork_at: None,
                    config: cfg(None, None, None, false),
                    skills: None,
                },
                tx,
            )
            .await;

        assert_eq!(
            result.err().unwrap().to_string(),
            "Claude session was deleted"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stopping_a_worker_lets_claude_finish_saving_its_sign_in() {
        let dir = crate::local::git::TemporaryDirectory::new("orx-claude-stop").unwrap();
        let saved = dir.path().join("credentials");
        let now = Instant::now();
        // Like Claude Code, the fake ends its session only once its input closes.
        let shell = format!("cat >/dev/null; echo refreshed > '{}'", saved.display());
        let client = test_client("saving", now, now, &shell).await;

        terminate_client(&client).await;

        assert_eq!(std::fs::read_to_string(&saved).unwrap(), "refreshed\n");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stopping_a_turn_interrupts_claude_without_waiting_for_it_to_finish() {
        let dir = crate::local::git::TemporaryDirectory::new("orx-claude-interrupt").unwrap();
        let stopped = dir.path().join("stopped");
        let now = Instant::now();
        // Mid-turn, Claude Code keeps working after its input closes; only a signal stops it.
        let shell = format!(
            "trap 'echo stopped > \"{}\"; exit 0' TERM; echo ready; while :; do sleep 0.05; done",
            stopped.display()
        );
        let (client, mut lines) = kept_test_client("busy", now, now, &shell, Weak::new()).await;
        lines.next_line().await.unwrap().unwrap();
        let host = ClaudeHost::new();
        install_test_client(&host, client.clone()).await;

        let started = std::time::Instant::now();
        host.interrupt_session("busy").await;

        // Well under the grace a closed input would get first.
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "{:?}",
            started.elapsed()
        );
        assert_eq!(std::fs::read_to_string(&stopped).unwrap(), "stopped\n");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn termination_kills_the_worker_process_group() {
        let now = Instant::now();
        let (client, mut lines) =
            kept_test_client("tree", now, now, "sleep 600 & echo $!; wait", Weak::new()).await;
        let (line, _) = lines.next_line().await.unwrap().unwrap();
        let descendant_pid = line.trim().parse::<u32>().unwrap();

        terminate_client(&client).await;

        let mut live = true;
        for _ in 0..50 {
            live = unsafe { libc::kill(descendant_pid as i32, 0) == 0 };
            if !live {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            !live,
            "descendant process {descendant_pid} survived group kill"
        );
    }

    #[test]
    fn classify_discriminates_control_responses_and_events() {
        // Success control_response carries the request_id and inner response.
        assert_eq!(
            classify_line(
                r#"{"type":"control_response","response":{"subtype":"success","request_id":"req_1","response":{"ok":true}}}"#
            ),
            ClaudeLine::ControlResponse {
                request_id: "req_1".into(),
                result: Ok(json!({"ok": true})),
            }
        );
        // Success with no inner response → Ok(Null).
        assert_eq!(
            classify_line(
                r#"{"type":"control_response","response":{"subtype":"success","request_id":"req_2"}}"#
            ),
            ClaudeLine::ControlResponse {
                request_id: "req_2".into(),
                result: Ok(Value::Null),
            }
        );
        // Error control_response surfaces the message.
        assert_eq!(
            classify_line(
                r#"{"type":"control_response","response":{"subtype":"error","request_id":"req_3","error":"nope"}}"#
            ),
            ClaudeLine::ControlResponse {
                request_id: "req_3".into(),
                result: Err("nope".into()),
            }
        );
        // A control_response without a request_id is junk, not a panic.
        assert_eq!(
            classify_line(r#"{"type":"control_response","response":{"subtype":"success"}}"#),
            ClaudeLine::Junk
        );
        // Ordinary stream-json output objects are Events.
        assert!(matches!(
            classify_line(r#"{"type":"system","subtype":"init","session_id":"abc"}"#),
            ClaudeLine::Event(_)
        ));
        assert!(matches!(
            classify_line(r#"{"type":"assistant","message":{"id":"m1","content":[]}}"#),
            ClaudeLine::Event(_)
        ));
        assert!(matches!(
            classify_line(r#"{"type":"result","subtype":"success","session_id":"abc"}"#),
            ClaudeLine::Event(_)
        ));
        // A control_request FROM the child (bridge rides HTTP, not this stream).
        assert_eq!(
            classify_line(r#"{"type":"control_request","request_id":"x","request":{}}"#),
            ClaudeLine::Junk
        );
        // Junk never panics.
        assert_eq!(classify_line("not json"), ClaudeLine::Junk);
        assert_eq!(classify_line("{}"), ClaudeLine::Junk);
    }

    #[test]
    fn auth_observations_order_without_recycling_on_transient_failure() {
        let host = ClaudeHost::new();
        assert_eq!(host.auth_snapshot().generation, 0);
        let first = crate::local::harness::claude::parse_auth_status(
            Some(1),
            br#"{"loggedIn":false,"authMethod":"none","apiProvider":"firstParty"}"#,
            crate::local::harness::claude::auth_barrier_sequence(),
        );
        assert!(host.observe_auth_probe(&first));
        assert_eq!(host.auth_snapshot().generation, 1);
        assert!(!host.observe_auth_probe(&first));
        assert_eq!(host.auth_snapshot().generation, 1);
        let ready = crate::local::harness::claude::parse_auth_status(
            Some(0),
            br#"{"loggedIn":true,"authMethod":"third_party","apiProvider":"bedrock"}"#,
            crate::local::harness::claude::auth_barrier_sequence(),
        );
        assert!(host.observe_auth_probe(&ready));
        assert_eq!(host.auth_snapshot().generation, 2);
        let unknown = crate::local::harness::claude::parse_auth_status(
            Some(2),
            b"not json",
            crate::local::harness::claude::auth_barrier_sequence(),
        );
        assert!(host.observe_auth_probe(&unknown));
        assert_eq!(host.auth_snapshot().state, HarnessAuthState::Ready);
        assert!(host.auth_snapshot().auth_check_failed);
        assert_eq!(host.auth_snapshot().generation, 2);
        host.reserve_auth_check();
        assert_eq!(host.auth_snapshot().generation, 2);
        assert!(!host.observe_auth_probe(&unknown));
    }

    #[test]
    fn newer_provider_wins_in_both_completion_orders() {
        for newer_first in [false, true] {
            let host = ClaudeHost::new();
            let older = crate::local::harness::claude::parse_auth_status(
                Some(0),
                br#"{"loggedIn":true,"authMethod":"claude.ai","apiProvider":"firstParty"}"#,
                crate::local::harness::claude::auth_barrier_sequence(),
            );
            let newer = crate::local::harness::claude::parse_auth_status(
                Some(0),
                br#"{"loggedIn":true,"authMethod":"third_party","apiProvider":"bedrock"}"#,
                crate::local::harness::claude::auth_barrier_sequence(),
            );
            if newer_first {
                assert!(host.observe_auth_probe(&newer));
                assert!(!host.observe_auth_probe(&older));
                assert_eq!(host.auth_snapshot().generation, 1);
            } else {
                assert!(host.observe_auth_probe(&older));
                assert!(host.observe_auth_probe(&newer));
                assert_eq!(host.auth_snapshot().generation, 2);
            }
            let snapshot = host.auth_snapshot();
            assert_eq!(snapshot.method, Some("thirdParty"));
            assert_eq!(snapshot.provider.as_deref(), Some("bedrock"));
            assert!(!host.observe_auth_probe(&newer));
        }
    }

    #[test]
    fn ready_credential_route_change_recycles_workers() {
        let host = ClaudeHost::new();
        for status in [
            br#"{"loggedIn":true,"authMethod":"claude.ai","apiProvider":"firstParty"}"#.as_slice(),
            br#"{"loggedIn":true,"authMethod":"api-key","apiProvider":"firstParty"}"#.as_slice(),
            br#"{"loggedIn":true,"authMethod":"api-key"}"#.as_slice(),
        ] {
            let probe = crate::local::harness::claude::parse_auth_status(
                Some(0),
                status,
                crate::local::harness::claude::auth_barrier_sequence(),
            );
            assert!(host.observe_auth_probe(&probe));
        }
        assert_eq!(host.auth_snapshot().generation, 3);
    }

    /// A fake `claude` that writes back each line and answers a user message with `REPLY`.
    #[cfg(unix)]
    fn fake_claude() -> (PathBuf, PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::config::test_root().join(format!("claude-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("claude");
        std::fs::write(
            &bin,
            r#"#!/bin/sh
while IFS= read -r line; do
    printf '%s\n' "$line"
    case "$line" in *'"type":"user"'*)
        printf '%s\n' '{"type":"assistant","message":{"id":"reply","content":[{"type":"text","text":"REPLY"}]}}' '{"type":"result","subtype":"success"}' ;;
    esac
done
"#,
        )
        .unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        (dir, bin)
    }

    #[cfg(unix)]
    async fn run_to_result(route: &TurnRoute, rx: &mut mpsc::UnboundedReceiver<TurnEvent>) {
        route.client().send_user_message("hello").await.unwrap();
        let reply = tokio::time::timeout(Duration::from_secs(10), async {
            let mut texts = Vec::new();
            while let Some(TurnEvent::Line(line, _)) = rx.recv().await {
                if let Some(text) = line.pointer("/message/content/0/text") {
                    texts.push(text.clone());
                }
                if line["type"] == "result" {
                    break;
                }
            }
            texts
        })
        .await
        .unwrap();
        assert_eq!(reply.last().unwrap(), "REPLY");
    }

    /// A chat's Claude spawned through the real spawn path, after one turn, left for a
    /// successor.
    #[cfg(unix)]
    async fn kept_fake_claude(session: &str) -> (SpawnSpec, Arc<ClaudeClient>) {
        let (dir, bin) = fake_claude();
        let host = ready_host();
        let mut config = cfg(None, None, Some("sonnet"), false);
        config.bin = Some(bin);
        let spec = SpawnSpec {
            chat: chat_with(&host),
            session_id: session.to_string(),
            repo: dir.clone(),
            playbook: dir.join("playbook.md"),
            resume: None,
            fork_at: None,
            config,
            skills: None,
        };
        // The first server knows what the alias resolves to; a successor's catalog starts empty.
        *spec.chat.harnesses.lock().await = Some((
            Instant::now(),
            json!({"harnesses": [{"id": "claude-code", "profile": {"id": null},
                "models": [{"id": "sonnet", "resolvedModel": "claude-sonnet-5-5"}]}]}),
        ));
        let (tx, mut rx) = mpsc::unbounded_channel();
        let route = host.acquire_turn(spec.clone(), tx).await.unwrap();
        assert_eq!(
            route.client().invocation_model.as_deref(),
            Some("claude-sonnet-5-5")
        );
        run_to_result(&route, &mut rx).await;
        let client = route.client().clone();
        let kept = keep::entries()
            .unwrap()
            .into_iter()
            .find(|entry| entry.id == client.keeper.id())
            .unwrap();
        assert_eq!(kept.liveness, keep::Liveness::Alive);
        assert!(
            matches!(kept.owner, keep::Record::Known(keep::Owner::Agent { harness, session_id, .. })
            if harness == "claude-code" && session_id == session)
        );
        drop(route);
        leave_for_successor(&client);
        (spec, client)
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_kept_claude_is_taken_back_idle_and_reused_by_the_next_server() {
        let session = format!("adopt-{}", uuid::Uuid::new_v4());
        let (spec, previous) = kept_fake_claude(&session).await;

        let host = ready_host();
        let chat = chat_with(&host);
        let adopted = adopt_in(&chat, &previous, None).await.unwrap();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let route = host
            .acquire_turn(SpawnSpec { chat, ..spec }, tx)
            .await
            .unwrap();
        assert!(Arc::ptr_eq(route.client(), &adopted));
        assert!(route.served());
        run_to_result(&route, &mut rx).await;
        drop(route);

        host.shutdown().await;
        assert!(adopted.keeper.try_wait().is_some());
    }

    #[cfg(unix)]
    #[test]
    fn a_kept_claude_serves_on_while_its_sign_in_cannot_be_checked() {
        if !crate::config::in_test_child(&[]) {
            return;
        }
        // No `claude` to ask, so the check cannot say. The rest of PATH stays: orx-host
        // resolves through the cargo toolchain on it.
        let path = std::env::var_os("PATH").unwrap_or_default();
        let without_claude =
            std::env::split_paths(&path).filter(|dir| !dir.join("claude").exists());
        std::env::set_var("PATH", std::env::join_paths(without_claude).unwrap());
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let session = format!("adopt-{}", uuid::Uuid::new_v4());
            let (spec, previous) = kept_fake_claude(&session).await;

            let host = Arc::new(ClaudeHost::new());
            let chat = chat_with(&host);
            let adopted = adopt_in(&chat, &previous, None).await.unwrap();
            host.settle_auth(&spec).await;
            let (tx, mut rx) = mpsc::unbounded_channel();
            let route = host
                .acquire_turn(
                    SpawnSpec {
                        chat: chat.clone(),
                        ..spec.clone()
                    },
                    tx,
                )
                .await
                .unwrap();
            assert_eq!(host.auth_snapshot().state, HarnessAuthState::Unknown);
            assert!(Arc::ptr_eq(route.client(), &adopted));
            run_to_result(&route, &mut rx).await;
            drop(route);

            let (tx, _rx) = mpsc::unbounded_channel();
            let fresh = SpawnSpec {
                chat,
                session_id: format!("fresh-{}", uuid::Uuid::new_v4()),
                ..spec
            };
            let refused = host.acquire_turn(fresh, tx).await.err().unwrap();
            assert!(
                refused.to_string().contains("could not be verified"),
                "{refused:#}"
            );
            assert!(adopted.keeper.try_wait().is_none());
            host.shutdown().await;
        });
    }

    #[cfg(unix)]
    #[test]
    fn a_check_reserved_while_a_turn_waits_on_sign_in_is_no_failure() {
        if !crate::config::in_test_child(&[]) {
            return;
        }
        let dir = crate::config::test_root().join(format!("claude-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let gate = dir.join("gate");
        assert!(crate::process::command("mkfifo")
            .arg(&gate)
            .status()
            .unwrap()
            .success());
        // The first `auth status` answers only once the test has reserved a newer check.
        let bin = dir.join("claude");
        orx_test_support::write_executable(
            &bin,
            format!(
                r#"#!/bin/sh
case "$1" in
--version) echo '2.1.300 (Claude Code)' ;;
auth)
    if [ ! -e '{gated}' ]; then : > '{gated}'; cat '{gate}' > /dev/null; fi
    echo '{{"loggedIn":true,"authMethod":"api_key"}}' ;;
*) while IFS= read -r line; do printf '%s\n' "$line"; done ;;
esac
"#,
                gated = dir.join("gated").display(),
                gate = gate.display(),
            ),
            0o755,
        )
        .unwrap();
        let path = std::env::var_os("PATH").unwrap_or_default();
        let path = std::iter::once(dir.clone()).chain(std::env::split_paths(&path));
        std::env::set_var("PATH", std::env::join_paths(path).unwrap());
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let host = Arc::new(ClaudeHost::new());
            let mut config = cfg(None, None, None, false);
            config.bin = Some(bin);
            let spec = SpawnSpec {
                chat: chat_with(&host),
                session_id: format!("settle-{}", uuid::Uuid::new_v4()),
                repo: dir.clone(),
                playbook: dir.join("playbook.md"),
                resume: None,
                fork_at: None,
                config,
                skills: None,
            };
            // As the dashboard's first catalog fill does at startup.
            let reserving = tokio::task::spawn_blocking({
                let host = host.clone();
                move || {
                    let held = std::fs::OpenOptions::new().write(true).open(gate).unwrap();
                    host.reserve_auth_check();
                    drop(held);
                }
            });

            host.settle_auth(&spec).await;
            reserving.await.unwrap();

            assert_eq!(host.auth_snapshot().state, HarnessAuthState::Ready);
            let (tx, _rx) = mpsc::unbounded_channel();
            let route = host.acquire_turn(spec, tx).await.unwrap();
            drop(route);
            host.shutdown().await;
        });
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_kept_claude_whose_sign_in_changed_is_replaced() {
        let session = format!("adopt-{}", uuid::Uuid::new_v4());
        let (spec, previous) = kept_fake_claude(&session).await;

        let host = ready_host();
        host.auth.write().unwrap().method = Some("apiKey");
        let chat = chat_with(&host);
        let adopted = adopt_in(&chat, &previous, None).await.unwrap();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let route = host
            .acquire_turn(SpawnSpec { chat, ..spec }, tx)
            .await
            .unwrap();
        assert!(!Arc::ptr_eq(route.client(), &adopted));
        assert!(adopted.keeper.try_wait().is_some());
        run_to_result(&route, &mut rx).await;
        drop(route);
        host.shutdown().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_segment_held_when_the_server_restarted_is_a_continuation_for_the_next() {
        let (host, client) = echo_worker("held-across").await;
        serve_turn(&host, &client).await;
        let segment = [
            json!({"type": "system", "subtype": "init"}),
            json!({"type": "assistant", "message": {"content": [{"type": "text", "text": "TASK_DONE"}]}}),
            json!({"type": "result", "subtype": "success"}),
        ];
        emit(&client, &segment).await;
        assert!(host.has_continuation("held-across").await);
        leave_for_successor(&client);

        let successor = ready_host();
        adopt_in(&chat_with(&successor), &client, None)
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while !successor.has_continuation("held-across").await {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let (_route, mut rx) = successor.take_continuation("held-across").await.unwrap();
        for expected in segment {
            assert!(matches!(rx.recv().await, Some(TurnEvent::Line(line, _)) if line == expected));
        }
        successor.shutdown().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_successor_never_takes_a_predecessors_control_response_for_its_own() {
        let host = ready_host();
        let answers = r#"while IFS= read -r line; do
            id=$(printf '%s' "$line" | sed -n 's/.*"request_id":"\([^"]*\)".*/\1/p')
            asked=$(printf '%s' "$line" | sed -n 's/.*"subtype":"\([^"]*\)".*/\1/p')
            printf '{"type":"control_response","response":{"subtype":"success","request_id":"%s","response":{"id":"%s","asked":"%s"}}}\n' "$id" "$id" "$asked"
        done"#;
        let client = scripted_worker(&host, "ids", answers, Weak::new()).await;
        let (tx, _rx) = mpsc::unbounded_channel();
        // A turn is listening, so the answer stays unacknowledged, as mid-turn.
        let _route = client.register_turn(tx, host.reaper_notify.clone());
        let first = client
            .control_request(json!({"subtype": "before"}))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(first["asked"], "before");
        leave_for_successor(&client);

        let successor = ready_host();
        let adopted = adopt_in(&chat_with(&successor), &client, None)
            .await
            .unwrap();
        let answer = adopted
            .control_request(json!({"subtype": "after"}))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(answer["asked"], "after");
        assert_ne!(answer["id"], first["id"]);
        successor.shutdown().await;
    }
}
