use agents_contract::SessionNote;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use keep::{self, KeptHandle, KeptStdin, KeptStdout};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::AsyncWriteExt;
use tokio::sync::{mpsc, oneshot, Mutex};

use super::accounting::{capture_reroute, unowned_usage};
use crate::process::native::{find_codex, find_codex_required, MIN_APP_SERVER_VERSION};
use agents_contract::SetupFailure;
use agents_contract::{SessionHost, SkillsFingerprint, UsageEvent};
use agents_shared::agent_home::AgentHome;
use agents_shared::detect::{bin_version, parse_version};
use agents_shared::lifecycle::IdlePolicy;
use system::error::{anyhow, Result};

pub(crate) async fn app_server_supported() -> bool {
    static SUPPORTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if SUPPORTED.load(std::sync::atomic::Ordering::Relaxed) {
        return true;
    }
    let supported = match find_codex() {
        Some(bin) => bin_version(&bin, &crate::process::native::COPY)
            .await
            .as_deref()
            .and_then(parse_version)
            .is_some_and(|v| v >= MIN_APP_SERVER_VERSION),
        None => false,
    };
    if supported {
        SUPPORTED.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    supported
}

const REQUEST_TIMEOUT: Duration = Duration::from_secs(150);
const HISTORY_READ_TIMEOUT: Duration = Duration::from_secs(2);
const INTERRUPT_TIMEOUT: Duration = Duration::from_secs(5);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const TERMINATION_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, PartialEq)]
pub enum Line {
    Request {
        id: Value,
        method: String,
        params: Value,
    },
    Response {
        id: i64,
        result: std::result::Result<Value, JsonRpcError>,
    },
    Notification {
        method: String,
        params: Value,
    },
    Junk,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct JsonRpcError {
    pub code: i64,
    pub message: String,
    pub data: Option<Value>,
}

impl std::fmt::Display for JsonRpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} (JSON-RPC {})", self.message, self.code)
    }
}

impl std::error::Error for JsonRpcError {}

pub fn classify_line(line: &str) -> Line {
    let Ok(msg) = serde_json::from_str::<Value>(line) else {
        return Line::Junk;
    };
    let method = msg
        .get("method")
        .and_then(Value::as_str)
        .map(str::to_string);
    let id = msg.get("id");
    match (id, method) {
        (Some(id), Some(method)) => Line::Request {
            id: id.clone(),
            method,
            params: msg.get("params").cloned().unwrap_or(Value::Null),
        },
        (Some(id), None) => {
            let Some(id) = id.as_i64() else {
                return Line::Junk;
            };
            let result = match msg.get("error") {
                Some(err) => Err(JsonRpcError {
                    code: err.get("code").and_then(Value::as_i64).unwrap_or(-32000),
                    message: err
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("codex app-server error")
                        .to_string(),
                    data: err.get("data").cloned(),
                }),
                None => Ok(msg.get("result").cloned().unwrap_or(Value::Null)),
            };
            Line::Response { id, result }
        }
        (None, Some(method)) => Line::Notification {
            method,
            params: msg.get("params").cloned().unwrap_or(Value::Null),
        },
        (None, None) => Line::Junk,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ServerReqKind {
    Approval,
    McpApproval,
    UserInput,
    Other,
}

pub fn server_req_kind(method: &str) -> ServerReqKind {
    match method {
        "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
            ServerReqKind::Approval
        }
        "mcpServer/elicitation/request" => ServerReqKind::McpApproval,
        "item/tool/requestUserInput" => ServerReqKind::UserInput,
        _ => ServerReqKind::Other,
    }
}

#[derive(Debug)]
pub enum TurnEvent {
    StartResult(std::result::Result<Value, JsonRpcError>),
    At {
        offset: u64,
        event: Box<TurnEvent>,
    },
    Notification {
        method: String,
        params: Value,
    },
    Request {
        id: Value,
        method: String,
        params: Value,
    },
    Closed,
}

pub struct CodexClient {
    child: KeptHandle,
    terminated: AtomicBool,
    login_changed: AtomicBool,
    stdin: Mutex<Option<KeptStdin>>,
    durable: std::sync::Mutex<ClientState>,
    reader_ready: tokio::sync::Notify,
    next_id: AtomicI64,
    pending:
        std::sync::Mutex<HashMap<i64, oneshot::Sender<std::result::Result<Value, JsonRpcError>>>>,
    turn: std::sync::Mutex<Option<mpsc::UnboundedSender<TurnEvent>>>,
    unanswered: std::sync::Mutex<HashMap<String, ServerReqKind>>,
    active_turn: std::sync::Mutex<Option<String>>,
    resumed_thread: std::sync::Mutex<Option<String>>,
    thread_model: std::sync::Mutex<Option<String>>,
    last_collab_mode: std::sync::Mutex<Option<&'static str>>,
    agent_home: AgentHome,
    pub profile: Option<String>,
    alphaxiv_signed_in: bool,
    skills: Option<u64>,
    bin: PathBuf,
    session_id: String,
    events: Arc<dyn SessionHost>,
    turn_models: std::sync::Mutex<HashMap<(String, String), String>>,
    last_active: std::sync::Mutex<Instant>,
}

#[derive(Clone, Serialize, Deserialize)]
struct OutboundRequest {
    method: String,
    response_at: Option<u64>,
}

#[derive(Default, Clone, Serialize, Deserialize)]
struct ClientState {
    #[serde(rename = "legacy")]
    personal: bool,
    profile: Option<String>,
    bin: PathBuf,
    alphaxiv_signed_in: bool,
    #[serde(default)]
    skills: Option<u64>,
    initialize: Option<Value>,
    offset: u64,
    models: Vec<((String, String), String)>,
    collab_mode: Option<String>,
    next_id: i64,
    outbound: HashMap<i64, OutboundRequest>,
    inbound: HashMap<String, (String, Value)>,
    answered: std::collections::HashSet<String>,
    outbox: HashMap<String, Value>,
    thread: Option<String>,
    model: Option<String>,
    active_turn: Option<String>,
}

impl CodexClient {
    pub async fn try_request(
        &self,
        method: &str,
        params: Value,
    ) -> Result<std::result::Result<Value, JsonRpcError>> {
        self.try_request_with_timeout(method, params, REQUEST_TIMEOUT)
            .await
    }

    pub async fn try_request_with_timeout(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<std::result::Result<Value, JsonRpcError>> {
        let id = self
            .next_id
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .map_err(|_| anyhow!("Codex request id space is exhausted"))?;
        {
            let mut state = self.durable.lock().unwrap();
            state.next_id = state.next_id.max(id + 1);
            state.outbound.insert(
                id,
                OutboundRequest {
                    method: method.into(),
                    response_at: None,
                },
            );
            if method == "turn/start" {
                state.active_turn = None;
                *self.active_turn.lock().unwrap() = None;
            }
            self.save_owner(&state)?;
        }
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, tx);
        let _pending = PendingRequest { client: self, id };
        self.write_line(&json!({ "id": id, "method": method, "params": params }))
            .await?;
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(result)) => Ok(result),
            Ok(Err(_)) => {
                Err(self.closed_error(format!("codex app-server closed during {method}")))
            }
            Err(_) => Err(anyhow!(
                "codex app-server did not answer {method} within {}s",
                timeout.as_secs()
            )),
        }
    }

    pub async fn request(&self, method: &str, params: Value) -> Result<Value> {
        match self.try_request(method, params).await? {
            Ok(result) => Ok(result),
            Err(err) => Err(anyhow!("codex {method} failed: {err}")),
        }
    }

    pub async fn respond(&self, id: &Value, result: Value) -> Result<()> {
        if self
            .unanswered
            .lock()
            .unwrap()
            .remove(&id.to_string())
            .is_none()
        {
            return Err(anyhow!("this request is no longer pending"));
        }
        self.write_line(&json!({ "id": id, "result": result }))
            .await
    }

    pub fn approval_reply(&self, id: &Value, approve: bool) -> Value {
        if self.unanswered.lock().unwrap().get(&id.to_string()) == Some(&ServerReqKind::McpApproval)
        {
            json!({"action":if approve {"accept"} else {"decline"}, "content":if approve {json!({})} else {Value::Null}, "_meta":null})
        } else {
            json!({"decision":if approve {"accept"} else {"decline"}})
        }
    }

    pub async fn respond_decline(&self, id: &Value) -> Result<()> {
        self.respond(id, self.approval_reply(id, false)).await
    }

    pub async fn respond_method_unsupported(&self, id: &Value) -> Result<()> {
        if self
            .unanswered
            .lock()
            .unwrap()
            .remove(&id.to_string())
            .is_none()
        {
            return Err(anyhow!("this request is no longer pending"));
        }
        self.write_line(&json!({
            "id": id,
            "error": { "code": -32601, "message": "orx does not handle this request type" },
        }))
        .await
    }

    pub async fn settle_pending_requests(&self) {
        let ids: Vec<(String, ServerReqKind)> = self.unanswered.lock().unwrap().drain().collect();
        for (id, kind) in ids {
            let Ok(id) = serde_json::from_str::<Value>(&id) else {
                continue;
            };
            let msg = match kind {
                ServerReqKind::McpApproval => {
                    json!({"id":id,"result":{"action":"cancel","content":null,"_meta":null}})
                }
                ServerReqKind::Approval => json!({ "id": id, "result": { "decision": "cancel" } }),
                ServerReqKind::UserInput => json!({ "id": id, "result": { "answers": {} } }),
                ServerReqKind::Other => json!({
                    "id": id,
                    "error": { "code": -32601, "message": "orx does not handle this request type" },
                }),
            };
            let _ = self.write_line(&msg).await;
        }
    }

    pub fn closed_error(&self, detail: impl std::fmt::Display) -> system::error::Error {
        if self.login_changed.load(Ordering::Acquire) {
            anyhow!("Codex stopped because its sign-in changed. Send a message to continue.")
        } else if self.child.sent_oversized_message() {
            agents_shared::oversized_message_error("Codex")
        } else {
            anyhow!("{detail}")
        }
    }

    pub fn sent_oversized_message(&self) -> bool {
        self.child.sent_oversized_message()
    }

    fn report_output_limit_hit(&self) {
        let state = self.durable.lock().unwrap();
        let oldest_unanswered = state
            .outbound
            .iter()
            .filter(|(_, request)| request.response_at.is_none())
            .min_by_key(|(id, _)| **id);
        let version = state
            .initialize
            .as_ref()
            .and_then(|initialize| initialize.get("userAgent")?.as_str())
            .and_then(|agent| agent.split_once('/')?.1.split_whitespace().next())
            .filter(|version| semver::Version::parse(version).is_ok());
        account::telemetry::capture(account::telemetry::Event::AgentOutputLimitHit {
            harness: account::telemetry::Harness::new(&crate::process::native::SPEC.id),
            request: oldest_unanswered.map(|(_, request)| request.method.as_str()),
            agent_version: version,
        });
    }

    async fn terminate(self: &Arc<Self>) {
        self.end(false).await;
    }

    async fn end(self: &Arc<Self>, interrupt: bool) {
        let client = self.clone();
        let ended = tokio::spawn(async move { client.end_detached(interrupt).await });
        if let Err(error) = ended.await {
            eprintln!("orx up: stopping a codex app-server failed: {error}");
        }
    }

    async fn end_detached(&self, interrupt: bool) {
        if keep::handing_off() || self.terminated.swap(true, Ordering::AcqRel) {
            return;
        }
        let input_closed = self.stdin.try_lock().map(|mut stdin| stdin.take()).is_ok();
        if self
            .child
            .end_agent(input_closed && !interrupt, TERMINATION_TIMEOUT)
            .await
            .is_none()
            && !keep::handing_off()
        {
            eprintln!("orx up: timed out reaping codex app-server");
        }
    }

    async fn write_line(&self, msg: &Value) -> Result<()> {
        if msg.get("method").is_none() {
            if let Some(id) = msg.get("id") {
                let mut state = self.durable.lock().unwrap();
                state.outbox.insert(id.to_string(), msg.clone());
                self.save_owner(&state)?;
            }
        }
        let mut stdin = self.stdin.lock().await;
        let stdin = stdin
            .as_mut()
            .ok_or_else(|| self.closed_error("codex app-server stdin: closed to stop Codex"))?;
        stdin
            .write_all(format!("{msg}\n").as_bytes())
            .await
            .map_err(|e| self.closed_error(format!("codex app-server stdin: {e}")))?;
        stdin
            .flush()
            .await
            .map_err(|e| self.closed_error(format!("codex app-server stdin: {e}")))?;
        Ok(())
    }

    fn save_owner(&self, state: &ClientState) -> Result<()> {
        let mut state = state.clone();
        state.models = self
            .turn_models
            .lock()
            .unwrap()
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        self.child.set_owner(
            &keep::Owner::Agent {
                harness: crate::process::native::SPEC.id.to_string(),
                session_id: self.session_id.clone(),
                state: serde_json::to_value(&state)?,
            }
            .to_value(),
        )
    }

    pub fn checkpoint_offset(&self) -> u64 {
        self.durable.lock().unwrap().offset
    }

    pub fn saved_through(&self, offset: u64) -> Result<()> {
        let mut state = self.durable.lock().unwrap();
        state.offset = state.offset.max(offset);
        state
            .outbound
            .retain(|_, request| request.response_at.is_none_or(|end| end > offset));
        self.save_owner(&state)
    }

    pub fn preparing_turn(&self) -> Result<()> {
        *self.active_turn.lock().unwrap() = None;
        let mut state = self.durable.lock().unwrap();
        state.active_turn = None;
        self.save_owner(&state)
    }

    pub fn awaiting_turn_start(&self) -> bool {
        self.durable
            .lock()
            .unwrap()
            .outbound
            .values()
            .any(|request| request.method == "turn/start")
    }

    pub fn active_turn(&self) -> Option<String> {
        self.active_turn.lock().unwrap().clone()
    }

    pub fn keeper(&self) -> &KeptHandle {
        &self.child
    }

    pub fn register_turn(self: &Arc<Self>, tx: mpsc::UnboundedSender<TurnEvent>) -> TurnRoute {
        *self.turn.lock().unwrap() = Some(tx.clone());
        let state = self.durable.lock().unwrap();
        for (id, (method, params)) in &state.inbound {
            if state.outbox.contains_key(id) {
                continue;
            }
            if let Ok(id) = serde_json::from_str(id) {
                let _ = tx.send(TurnEvent::Request {
                    id,
                    method: method.clone(),
                    params: params.clone(),
                });
            }
        }
        self.reader_ready.notify_one();
        TurnRoute {
            client: self.clone(),
            tx,
        }
    }

    fn touch(&self) {
        *self.last_active.lock().unwrap() = Instant::now();
    }

    async fn running_a_command(&self) -> bool {
        let pid = self.child.pid();
        tokio::task::spawn_blocking(move || system::process::runs_a_detached_command(pid))
            .await
            .unwrap_or(true)
    }

    fn idle_since(&self) -> Option<Instant> {
        if self.terminated.load(Ordering::Acquire)
            || self.turn.lock().unwrap().is_some()
            || !self.pending.lock().unwrap().is_empty()
        {
            return None;
        }
        Some(*self.last_active.lock().unwrap())
    }

    pub fn resumed_thread(&self) -> Option<String> {
        self.resumed_thread.lock().unwrap().clone()
    }

    pub fn set_resumed_thread(&self, thread_id: &str) {
        *self.resumed_thread.lock().unwrap() = Some(thread_id.to_string());
        let mut state = self.durable.lock().unwrap();
        state.thread = Some(thread_id.to_string());
        if let Err(error) = self.save_owner(&state) {
            eprintln!("codex owner state: {error:#}");
        }
    }

    pub fn thread_model(&self) -> Option<String> {
        self.thread_model.lock().unwrap().clone()
    }

    pub fn set_thread_model(&self, model: Option<&str>) {
        if let Some(model) = model.filter(|m| !m.is_empty()) {
            *self.thread_model.lock().unwrap() = Some(model.to_string());
            let mut state = self.durable.lock().unwrap();
            state.model = Some(model.to_string());
            if let Err(error) = self.save_owner(&state) {
                eprintln!("codex owner state: {error:#}");
            }
        }
    }

    pub fn last_collab_mode(&self) -> Option<&'static str> {
        *self.last_collab_mode.lock().unwrap()
    }

    pub fn set_last_collab_mode(&self, mode: &'static str) {
        *self.last_collab_mode.lock().unwrap() = Some(mode);
        let mut state = self.durable.lock().unwrap();
        state.collab_mode = Some(mode.into());
        if let Err(error) = self.save_owner(&state) {
            eprintln!("codex collaboration mode: {error:#}");
        }
    }

    pub fn agent_home(&self) -> AgentHome {
        self.agent_home
    }

    pub fn turn_models(&self) -> &std::sync::Mutex<HashMap<(String, String), String>> {
        &self.turn_models
    }

    pub fn set_active_turn(&self, turn_id: &str) {
        *self.active_turn.lock().unwrap() = Some(turn_id.to_string());
        let mut state = self.durable.lock().unwrap();
        state.active_turn = Some(turn_id.to_string());
        if let Err(error) = self.save_owner(&state) {
            eprintln!("codex owner state: {error:#}");
        }
    }

    pub async fn read_latest_turn_items(
        &self,
        thread_id: &str,
        turn_id: &str,
    ) -> Option<Vec<Value>> {
        let result = self
            .try_request_with_timeout(
                "thread/turns/list",
                json!({ "threadId": thread_id, "limit": 1, "itemsView": "full" }),
                HISTORY_READ_TIMEOUT,
            )
            .await
            .ok()?
            .ok()?;
        result
            .get("data")?
            .as_array()?
            .iter()
            .find(|turn| turn.get("id").and_then(Value::as_str) == Some(turn_id))?
            .get("items")?
            .as_array()
            .cloned()
    }

    pub async fn interrupt_active_turn(&self) {
        let turn_id = self.active_turn.lock().unwrap().clone();
        self.interrupt_turn(turn_id.as_deref()).await;
    }

    async fn interrupt_turn(&self, turn_id: Option<&str>) {
        self.settle_pending_requests().await;
        let thread_id = self.resumed_thread();
        if let (Some(thread_id), Some(turn_id)) = (thread_id, turn_id) {
            let _ = tokio::time::timeout(
                INTERRUPT_TIMEOUT,
                self.request(
                    "turn/interrupt",
                    json!({ "threadId": thread_id, "turnId": turn_id }),
                ),
            )
            .await;
        }
    }
}

struct PendingRequest<'a> {
    client: &'a CodexClient,
    id: i64,
}

impl Drop for PendingRequest<'_> {
    fn drop(&mut self) {
        self.client.pending.lock().unwrap().remove(&self.id);
    }
}

pub struct TurnRoute {
    client: Arc<CodexClient>,
    tx: mpsc::UnboundedSender<TurnEvent>,
}

impl Drop for TurnRoute {
    fn drop(&mut self) {
        let mut turn = self.client.turn.lock().unwrap();
        if turn.as_ref().is_some_and(|t| t.same_channel(&self.tx)) {
            *turn = None;
            drop(turn);
            *self.client.active_turn.lock().unwrap() = None;
            self.client.touch();
        }
    }
}

async fn read_loop(client: Arc<CodexClient>, stdout: KeptStdout) {
    read_loop_at(client, stdout, None).await;
}

async fn read_loop_at(client: Arc<CodexClient>, stdout: KeptStdout, resume_at: Option<u64>) {
    let mut lines = stdout.lines();
    if let Some(Err(error)) = resume_at.map(|offset| lines.skip_to(offset)) {
        eprintln!("codex resume offset: {error}");
        client.terminate().await;
        return;
    }
    let mut deferred_usage: Vec<(u64, String, Value)> = Vec::new();
    loop {
        deferred_usage.retain(|(offset, _, _)| *offset > client.checkpoint_offset());
        let next = tokio::select! {
            biased;
            line = lines.next_line() => line,
            _ = client.child.wait() => break,
        };
        let (line, offset) = match next {
            Ok(Some(line)) => line,
            Ok(None) => break,
            Err(error) => {
                eprintln!("codex app-server stdout: {error}");
                if client.child.sent_oversized_message() {
                    client.report_output_limit_hit();
                }
                break;
            }
        };
        match classify_line(&line) {
            Line::Response { id, result } => {
                client.touch();
                let starting;
                {
                    let mut state = client.durable.lock().unwrap();
                    starting = state.outbound.get_mut(&id).is_some_and(|request| {
                        request.response_at = Some(offset);
                        request.method == "turn/start"
                    });
                    if starting {
                        if let Ok(value) = &result {
                            state.active_turn = value
                                .pointer("/turn/id")
                                .and_then(Value::as_str)
                                .map(str::to_string);
                            *client.active_turn.lock().unwrap() = state.active_turn.clone();
                        }
                    }
                    if let Err(error) = client.save_owner(&state) {
                        eprintln!("codex request state: {error:#}");
                        break;
                    }
                }
                if let Some(tx) = client.pending.lock().unwrap().remove(&id) {
                    let _ = tx.send(result);
                } else if starting {
                    if let Some(tx) = client.turn.lock().unwrap().as_ref() {
                        let _ = tx.send(TurnEvent::At {
                            offset,
                            event: Box::new(TurnEvent::StartResult(result)),
                        });
                    }
                }
            }
            Line::Request { id, method, params } => {
                client.touch();
                let kind = server_req_kind(&method);
                if client
                    .durable
                    .lock()
                    .unwrap()
                    .outbox
                    .contains_key(&id.to_string())
                {
                    continue;
                }
                {
                    let mut state = client.durable.lock().unwrap();
                    if state.answered.contains(&id.to_string()) {
                        continue;
                    }
                    state
                        .inbound
                        .insert(id.to_string(), (method.clone(), params.clone()));
                    if let Err(error) = client.save_owner(&state) {
                        eprintln!("codex inbound request state: {error:#}");
                        break;
                    }
                }
                client
                    .unanswered
                    .lock()
                    .unwrap()
                    .insert(id.to_string(), kind);
                let routed = {
                    let turn = client.turn.lock().unwrap();
                    turn.as_ref().is_some_and(|tx| {
                        tx.send(TurnEvent::At {
                            offset,
                            event: Box::new(TurnEvent::Request {
                                id: id.clone(),
                                method,
                                params,
                            }),
                        })
                        .is_ok()
                    })
                };
                if !routed {
                    if keep::handing_off() {
                        continue;
                    }
                    match kind {
                        ServerReqKind::Approval | ServerReqKind::McpApproval => {
                            let _ = client.respond_decline(&id).await;
                        }
                        ServerReqKind::UserInput => {
                            let _ = client.respond(&id, json!({ "answers": {} })).await;
                        }
                        ServerReqKind::Other => {
                            let _ = client.respond_method_unsupported(&id).await;
                        }
                    }
                }
            }
            Line::Notification { method, params } => {
                if params.get("threadId").is_some() {
                    client.touch();
                }
                if method == "serverRequest/resolved" {
                    if let Some(request_id) = params.get("requestId") {
                        let mut state = client.durable.lock().unwrap();
                        state.inbound.remove(&request_id.to_string());
                        state.outbox.remove(&request_id.to_string());
                        state.answered.insert(request_id.to_string());
                        if let Err(error) = client.save_owner(&state) {
                            eprintln!("codex resolved request state: {error:#}");
                            break;
                        }
                        client
                            .unanswered
                            .lock()
                            .unwrap()
                            .remove(&request_id.to_string());
                    }
                }
                if method == "model/rerouted" {
                    capture_reroute(client.events.as_ref(), &client.turn_models, &params);
                }
                let turn = client.turn.lock().unwrap();
                static EVENT_LOG: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
                    std::env::var("ORX_CODEX_EVENT_LOG").is_ok_and(|v| !v.is_empty() && v != "0")
                });
                if *EVENT_LOG {
                    eprintln!(
                        "[codex-event] listener={} method={} thread={} turn={}",
                        turn.is_some(),
                        method,
                        params
                            .get("threadId")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("-"),
                        params
                            .get("turnId")
                            .or_else(|| params.pointer("/turn/id"))
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("-")
                    );
                }
                if turn.is_some()
                    && matches!(
                        method.as_str(),
                        "thread/tokenUsage/updated" | "turn/completed"
                    )
                {
                    deferred_usage.push((offset, method.clone(), params.clone()));
                }
                let event = TurnEvent::Notification { method, params };
                let unsent = match turn.as_ref() {
                    Some(tx) => tx
                        .send(TurnEvent::At {
                            offset,
                            event: Box::new(event),
                        })
                        .err()
                        .map(|error| error.0),
                    None => Some(event),
                };
                drop(turn);
                if let Some(TurnEvent::Notification { method, params }) = unsent {
                    if keep::handing_off() {
                        continue;
                    }
                    let usage: Vec<UsageEvent> = deferred_usage
                        .iter()
                        .chain(std::iter::once(&(offset, method, params)))
                        .filter_map(|(_, method, params)| {
                            unowned_usage(
                                client.events.as_ref(),
                                &client.turn_models,
                                method,
                                params,
                            )
                        })
                        .collect();
                    let settled = client.events.idle_usage(&usage).and_then(|()| {
                        client.saved_through(offset)?;
                        client.child.ack(offset);
                        Ok(())
                    });
                    match settled {
                        Ok(()) => deferred_usage.clear(),
                        Err(error) => {
                            eprintln!("codex idle output: {error:#}");
                            break;
                        }
                    }
                }
            }
            Line::Junk => {}
        }
    }
    if client.child.try_wait().is_none() {
        client.terminate().await;
    }
    client.pending.lock().unwrap().clear();
    client.unanswered.lock().unwrap().clear();
    if let Some(tx) = client.turn.lock().unwrap().as_ref() {
        let _ = tx.send(TurnEvent::Closed);
    }
    client.events.notify(SessionNote::Closed);
}

pub fn alphaxiv_config(servers: &Value, write_tools: &[&str]) -> Result<Value> {
    let name = if servers.get("alphaxiv").is_some() {
        "orx_alphaxiv"
    } else {
        "alphaxiv"
    };
    if name == "orx_alphaxiv" && servers.get(name).is_some() {
        return Err(anyhow!("Codex's orx_alphaxiv server name is reserved for OpenResearch. Rename that server in your Codex configuration."));
    }
    let mut overrides = json!({});
    if name == "orx_alphaxiv" {
        overrides["alphaxiv"] = json!({"enabled":false});
    }
    let tools: serde_json::Map<_, _> = write_tools
        .iter()
        .map(|name| ((*name).to_owned(), json!({"approval_mode":"prompt"})))
        .collect();
    overrides[name] = json!({
        "command":system::paths::spawnable_exe()?, "args":["alphaxiv-mcp"],
        "env_vars":["XDG_CONFIG_HOME", "ALPHAXIV_API_URL"],
        "tool_timeout_sec":300,
        "default_tools_approval_mode":"approve",
        "tools":tools
    });
    Ok(overrides)
}

const GIT_HOOK_ENV_VARS: [&str; 4] = [
    "ORX_GIT_GUARD_REPO",
    "GIT_CONFIG_COUNT",
    "GIT_CONFIG_KEY_0",
    "GIT_CONFIG_VALUE_0",
];

fn convert_git_hook_env_to_codex_args(command: &std::process::Command) -> Vec<String> {
    let vars: Vec<_> = command
        .get_envs()
        .filter_map(|(key, value)| Some((key.to_str()?, value?.to_str()?)))
        .filter(|(key, _)| GIT_HOOK_ENV_VARS.contains(key))
        .collect();
    if vars.len() != GIT_HOOK_ENV_VARS.len() || !vars.contains(&("GIT_CONFIG_COUNT", "1")) {
        return Vec::new();
    }
    vars.iter()
        .flat_map(|(key, value)| {
            [
                "-c".to_owned(),
                format!("shell_environment_policy.set.{key}={}", json!(value)),
            ]
        })
        .collect()
}

async fn spawn_client(
    session_id: &str,
    events: Arc<dyn SessionHost>,
    agent_home: AgentHome,
    profile: Option<String>,
    bin: PathBuf,
    codex_home: PathBuf,
    skills: Option<u64>,
) -> Result<Arc<CodexClient>> {
    let mut cmd = system::process::tokio_command(&bin);
    cmd.arg("app-server");
    if let Some(override_arg) =
        super::home::codex_sqlite_override(agent_home, &codex_home, profile.is_some())
    {
        cmd.args(["-c", &override_arg]);
    }

    agents_shared::prepare_env(&mut cmd);
    cmd.env("CODEX_HOME", codex_home);
    events.prepare_command(&mut cmd).await?;
    let args = convert_git_hook_env_to_codex_args(cmd.as_std());
    cmd.args(args);
    let state = ClientState {
        personal: agent_home == AgentHome::Personal,
        profile: profile.clone(),
        bin: bin.clone(),
        alphaxiv_signed_in: account::alphaxiv::signed_in(),
        skills,
        next_id: 1,
        ..Default::default()
    };
    let mut child = keep::spawn(keep::Keep {
        command: cmd.as_std(),
        io: keep::Io::Pipes {
            stderr: Some(system::paths::data_dir().join("agent-codex.log")),
        },
        retain: keep::LOSSLESS,
        owner: keep::Owner::Agent {
            harness: crate::process::native::SPEC.id.to_string(),
            session_id: session_id.into(),
            state: serde_json::to_value(&state)?,
        }
        .to_value(),
    })
    .await?;
    let stdout = child
        .take_stdout()
        .ok_or_else(|| anyhow!("Codex keeper has no stdout"))?;
    let client = client_from_kept(child, session_id, state, events)?;
    tokio::spawn(read_loop(client.clone(), stdout));
    Ok(client)
}

fn client_from_kept(
    mut child: keep::Kept,
    session_id: &str,
    state: ClientState,
    events: Arc<dyn SessionHost>,
) -> Result<Arc<CodexClient>> {
    let stdin = child
        .take_stdin()
        .ok_or_else(|| anyhow!("Codex keeper has no stdin"))?;
    let unanswered = state
        .inbound
        .iter()
        .filter(|(id, _)| !state.outbox.contains_key(*id))
        .map(|(id, (method, _))| (id.clone(), server_req_kind(method)))
        .collect();
    Ok(Arc::new(CodexClient {
        child: child.handle(),
        stdin: Mutex::new(Some(stdin)),
        next_id: AtomicI64::new(state.next_id.max(1)),
        pending: std::sync::Mutex::new(HashMap::new()),
        turn: std::sync::Mutex::new(None),
        unanswered: std::sync::Mutex::new(unanswered),
        active_turn: std::sync::Mutex::new(state.active_turn.clone()),
        resumed_thread: std::sync::Mutex::new(state.thread.clone()),
        thread_model: std::sync::Mutex::new(state.model.clone()),
        last_collab_mode: std::sync::Mutex::new(match state.collab_mode.as_deref() {
            Some("plan") => Some("plan"),
            Some("default") => Some("default"),
            _ => None,
        }),
        agent_home: if state.personal {
            AgentHome::Personal
        } else {
            AgentHome::Isolated
        },
        profile: state.profile.clone(),
        alphaxiv_signed_in: state.alphaxiv_signed_in,
        skills: state.skills,
        bin: state.bin.clone(),
        session_id: session_id.into(),
        events,
        turn_models: std::sync::Mutex::new(state.models.iter().cloned().collect()),
        last_active: std::sync::Mutex::new(Instant::now()),
        durable: std::sync::Mutex::new(state),
        reader_ready: tokio::sync::Notify::new(),
        terminated: AtomicBool::new(false),
        login_changed: AtomicBool::new(false),
    }))
}

async fn handshake(client: &CodexClient) -> Result<()> {
    let init = client.request(
        "initialize",
        json!({
            "clientInfo": {
                "name": "orx",
                "title": "OpenResearch",
                "version": env!("CARGO_PKG_VERSION"),
            },
            // Unconditional: `turn/start.collaborationMode` (the plan-mode mask,
            // see harness/codex.rs) is rejected with -32600 "requires
            // experimentalApi capability" without this. Harmless when unused —
            // it only unlocks the experimental surface. Pinned in the 0.144
            // live spike.
            "capabilities": { "experimentalApi": true },
        }),
    );
    let result = match tokio::time::timeout(HANDSHAKE_TIMEOUT, init).await {
        Ok(Ok(result)) => result,
        Ok(Err(e)) => return Err(e),
        Err(_) => {
            return Err(anyhow!(
                "codex app-server did not answer initialize within {}s; see {}",
                HANDSHAKE_TIMEOUT.as_secs(),
                system::paths::data_dir().join("agent-codex.log").display()
            ));
        }
    };
    client
        .write_line(&json!({ "method": "initialized" }))
        .await?;
    let mut state = client.durable.lock().unwrap();
    state.initialize = Some(result);
    client.save_owner(&state)
}

static HOST: std::sync::LazyLock<Arc<CodexHost>> =
    std::sync::LazyLock::new(|| Arc::new(CodexHost::new()));

pub fn host() -> &'static Arc<CodexHost> {
    &HOST
}

pub struct CodexHost {
    spawn_lock: Mutex<()>,
    inner: Mutex<HashMap<String, Arc<CodexClient>>>,
}

impl Default for CodexHost {
    fn default() -> Self {
        Self::new()
    }
}

impl CodexHost {
    pub fn new() -> Self {
        Self {
            spawn_lock: Mutex::new(()),
            inner: Mutex::new(HashMap::new()),
        }
    }

    pub async fn adopt(
        &self,
        adoption: agents_contract::Adoption,
        events: Arc<dyn SessionHost>,
    ) -> Result<()> {
        if adoption.state["per_turn"] == true {
            return Err(anyhow!(
                "This Codex turn ran through `codex exec`, which OpenResearch no longer runs. Send the message again."
            ));
        }
        let _spawning = self.spawn_lock.lock().await;
        let state: ClientState = serde_json::from_value(adoption.state)?;
        if state.initialize.is_none() {
            return Err(anyhow!(
                "Codex keeper has no completed initialize handshake"
            ));
        }
        if state.profile.is_none() && !state.personal {
            super::home::check_terminal_login_unlinked()?;
        }
        if self.inner.lock().await.contains_key(&adoption.session_id) {
            return Err(anyhow!(
                "Codex session {} already has an app-server",
                adoption.session_id
            ));
        }
        let mut child = keep::attach(&adoption.keep_id).await?;
        let stdout = child
            .take_stdout()
            .ok_or_else(|| anyhow!("Codex keeper has no stdout"))?;
        let client = client_from_kept(child, &adoption.session_id, state, events)?;
        let answers: Vec<_> = client
            .durable
            .lock()
            .unwrap()
            .outbox
            .values()
            .cloned()
            .collect();
        for answer in answers {
            client.write_line(&answer).await?;
        }
        self.inner
            .lock()
            .await
            .insert(adoption.session_id, client.clone());
        tokio::spawn(async move {
            if adoption.resume_at.is_some() {
                client.reader_ready.notified().await;
            }
            read_loop_at(client, stdout, adoption.resume_at).await;
        });
        Ok(())
    }

    pub async fn ensure(
        self: &Arc<Self>,
        session_id: &str,
        agent_home: AgentHome,
        profile: Option<&str>,
        events: Arc<dyn SessionHost>,
        skills_fingerprint: SkillsFingerprint,
    ) -> Result<Arc<CodexClient>> {
        let profile = profile.map(str::to_string);
        let preparing_profile = profile.clone();
        let (codex_home, skills) = tokio::task::spawn_blocking(move || {
            let skills = skills_fingerprint(&agents_contract::Harness::Codex);
            match preparing_profile {
                Some(id) => super::home::prepare_profile(&id),
                None => super::home::prepare_codex(agent_home),
            }
            .map(|home| (home, skills))
        })
        .await
        .map_err(|error| anyhow!("Codex config preparation failed: {error}"))?
        .map_err(|e| SetupFailure::tag("codex_setup_agent_home", e))?;
        let session = session_id.to_string();
        let spawn_profile = profile.clone();
        let selected = find_codex();
        self.ensure_with_spawn(
            session_id,
            agent_home,
            profile,
            selected,
            skills,
            async move {
                let bin = find_codex_required()
                    .map_err(|e| SetupFailure::tag("codex_setup_binary", e))?;
                Ok(move || async move {
                    spawn_client(
                        &session,
                        events,
                        agent_home,
                        spawn_profile,
                        bin,
                        codex_home,
                        skills,
                    )
                    .await
                })
            },
        )
        .await
    }

    async fn ensure_with_spawn<F, Fut>(
        self: &Arc<Self>,
        session_id: &str,
        agent_home: AgentHome,
        profile: Option<String>,
        bin: Option<PathBuf>,
        skills: Option<u64>,
        prepare: impl std::future::Future<Output = Result<F>>,
    ) -> Result<Arc<CodexClient>>
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<Arc<CodexClient>>> + Send,
    {
        {
            let _spawning = self.spawn_lock.lock().await;
            if let Some(existing) = self
                .reusable_client(
                    session_id,
                    agent_home,
                    profile.as_deref(),
                    bin.as_deref(),
                    skills,
                )
                .await
            {
                return Ok(existing);
            }
        }
        let spawn = prepare.await?;
        let host = self.clone();
        let session = session_id.to_string();
        let (ready_tx, ready_rx) = oneshot::channel();
        let (accepted_tx, mut accepted_rx) = oneshot::channel();
        tokio::spawn(async move {
            let _spawning = host.spawn_lock.lock().await;
            if ready_tx.is_closed() {
                return;
            }
            if let Some(existing) = host
                .reusable_client(
                    &session,
                    agent_home,
                    profile.as_deref(),
                    bin.as_deref(),
                    skills,
                )
                .await
            {
                let _ = ready_tx.send(Ok(existing));
                return;
            }
            let stale = host.inner.lock().await.remove(&session);
            if let Some(stale) = stale {
                stale.terminate().await;
            }
            if ready_tx.is_closed() {
                return;
            }
            let client = match spawn().await {
                Ok(client) => client,
                Err(error) => {
                    let _ = ready_tx.send(Err(SetupFailure::tag("codex_setup_spawn", error)));
                    return;
                }
            };
            if ready_tx.is_closed() {
                client.terminate().await;
                return;
            }
            host.inner
                .lock()
                .await
                .insert(session.clone(), client.clone());
            let initialized = tokio::select! {
                result = handshake(&client) => result.map_err(|e| SetupFailure::tag("codex_setup_initialize", e)),
                _ = &mut accepted_rx => Err(anyhow!("Codex startup was cancelled")),
            };
            if let Err(error) = initialized {
                host.retire_client(&session, &client).await;
                let _ = ready_tx.send(Err(error));
                return;
            }
            if ready_tx.send(Ok(client.clone())).is_err() || accepted_rx.await.is_err() {
                host.retire_client(&session, &client).await;
            }
        });
        let result = ready_rx
            .await
            .map_err(|error| anyhow!("codex app-server bring-up task failed: {error}"))?;
        // No await between receiving and accepting: cancellation before this
        // hand-off closes accepted_rx and leaves cleanup to the bring-up task.
        let _ = accepted_tx.send(());
        result
    }

    async fn reusable_client(
        &self,
        session_id: &str,
        agent_home: AgentHome,
        profile: Option<&str>,
        bin: Option<&Path>,
        skills: Option<u64>,
    ) -> Option<Arc<CodexClient>> {
        let client = self.inner.lock().await.get(session_id)?.clone();
        if client.agent_home() == agent_home
            && client.profile.as_deref() == profile
            && bin.is_none_or(|bin| bin == client.bin)
            && client.alphaxiv_signed_in == account::alphaxiv::signed_in()
            && (!agents_contract::playbook::skills_changed(client.skills, skills)
                || client.running_a_command().await)
            && client.child.try_wait().is_none()
        {
            client.touch();
            Some(client)
        } else {
            None
        }
    }

    async fn retire_client(&self, session_id: &str, client: &Arc<CodexClient>) {
        let mut guard = self.inner.lock().await;
        if guard
            .get(session_id)
            .is_some_and(|c| Arc::ptr_eq(c, client))
        {
            guard.remove(session_id);
        }
        drop(guard);
        client.terminate().await;
    }

    pub async fn resume_client(&self, session_id: &str, keep_id: &str) -> Option<Arc<CodexClient>> {
        self.inner
            .lock()
            .await
            .get(session_id)
            .filter(|client| client.child.id() == keep_id)
            .cloned()
    }

    pub async fn client_for(&self, session_id: &str) -> Option<Arc<CodexClient>> {
        let mut guard = self.inner.lock().await;
        let client = guard.get(session_id)?;
        if client.child.try_wait().is_none() {
            client.touch();
            return Some(client.clone());
        }
        let dead = guard.remove(session_id)?;
        drop(guard);
        dead.terminate().await;
        None
    }

    pub async fn live_client(&self, profile: Option<&str>) -> Option<Arc<CodexClient>> {
        let _spawning = self.spawn_lock.lock().await;
        let clients: Vec<_> = self.inner.lock().await.values().cloned().collect();
        for client in clients {
            let uses_terminal_login = client.agent_home() == AgentHome::Personal
                && super::home::login_separate_from_terminal();
            if client.profile.as_deref() == profile
                && !uses_terminal_login
                && client.child.try_wait().is_none()
            {
                return Some(client);
            }
        }
        None
    }

    pub async fn interrupt_session(&self, session_id: &str) -> Option<Vec<Value>> {
        let client = self.client_for(session_id).await?;
        let thread_id = client.resumed_thread();
        let turn_id = client
            .active_turn()
            .or_else(|| client.durable.lock().unwrap().active_turn.clone());
        client.interrupt_turn(turn_id.as_deref()).await;
        let items = match (thread_id, turn_id) {
            (Some(thread_id), Some(turn_id)) => {
                client.read_latest_turn_items(&thread_id, &turn_id).await
            }
            _ => None,
        };
        let retired = {
            let mut guard = self.inner.lock().await;
            if guard
                .get(session_id)
                .is_some_and(|current| Arc::ptr_eq(current, &client))
            {
                guard.remove(session_id)
            } else {
                None
            }
        };
        if let Some(retired) = retired {
            retired.terminate().await;
        }
        items
    }

    pub fn start_reaper(self: &Arc<Self>) {
        agents_shared::lifecycle::spawn_reaper(self, None, Self::reap_idle_at);
    }

    async fn reap_idle_at(self: Arc<Self>, now: Instant, policy: IdlePolicy) {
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
            let exited = !client.child.try_wait().is_none();
            let Some(idle_since) = client.idle_since() else {
                continue;
            };
            if exited {
                doomed.push((session_id, client, idle_since, "exited"));
            } else {
                idle.push((session_id, client, idle_since));
            }
        }
        let idle_for = idle
            .iter()
            .map(|(_, _, idle_since)| now.duration_since(*idle_since))
            .collect::<Vec<_>>();
        for (index, reason) in agents_shared::lifecycle::pick_idle(policy, &idle_for) {
            let (session_id, client, idle_since) = idle[index].clone();
            doomed.push((session_id, client, idle_since, reason));
        }
        for (session_id, client, idle_since, reason) in doomed {
            // A replacement waits for the exit: two app-servers on one thread race its writer lock.
            let _spawning = self.spawn_lock.lock().await;
            let removed = {
                let mut guard = self.inner.lock().await;
                let untouched = guard
                    .get(&session_id)
                    .is_some_and(|current| Arc::ptr_eq(current, &client))
                    && client.idle_since() == Some(idle_since);
                untouched.then(|| guard.remove(&session_id)).flatten()
            };
            if let Some(client) = removed {
                eprintln!(
                    "orx up: stopping codex app-server session={session_id} reason={reason} idle_s={}",
                    now.duration_since(idle_since).as_secs()
                );
                client.terminate().await;
            }
        }
    }

    pub async fn kill_session(&self, session_id: &str) {
        // A replacement waits for the exit: two app-servers on one thread race its writer lock.
        let _spawning = self.spawn_lock.lock().await;
        let client = self.inner.lock().await.remove(session_id);
        if let Some(client) = client {
            client.terminate().await;
        }
    }

    pub async fn close_first_account_clients(&self) {
        let _spawning = self.spawn_lock.lock().await;
        let clients: Vec<_> = self
            .inner
            .lock()
            .await
            .extract_if(|_, client| {
                client.profile.is_none() && client.agent_home() == AgentHome::Isolated
            })
            .collect();
        futures::future::join_all(clients.iter().map(|(_, client)| {
            client.login_changed.store(true, Ordering::Release);
            client.terminate()
        }))
        .await;
    }

    pub async fn shutdown(&self) {
        if keep::handing_off() {
            return;
        }
        let clients = self.inner.lock().await.drain().collect::<Vec<_>>();
        futures::future::join_all(clients.iter().map(|(_, client)| client.end(true))).await;
    }
}
