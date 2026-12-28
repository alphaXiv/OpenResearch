use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
use tokio::sync::{Notify, Semaphore};

use keep::{Kept, KeptHandle};
use system::error::Result;

const REPLIES_TO_READ_A_STEER: u8 = 2;

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct State {
    pub outbound: HashMap<String, String>,
    pub inbound: HashMap<String, Value>,
    pub answered: HashMap<String, Value>,
    pub prompt_result: Option<Value>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub steer_requests: HashMap<String, String>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub steer_outcomes: HashMap<String, bool>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub steer_replies_left: HashMap<String, u8>,
    #[serde(default, skip_serializing_if = "HashSet::is_empty")]
    pub blocking_tools: HashSet<String>,
}

impl State {
    fn prompting(&self) -> bool {
        self.outbound
            .values()
            .any(|method| method == "session/prompt")
    }

    fn prompt_answered(&mut self, request: &str, answer: &Value) {
        let rejected = answer.get("error").is_some();

        if let Some(id) = self.steer_requests.remove(request) {
            if rejected {
                self.steer_replies_left.remove(&id);
                self.steer_outcomes.insert(id, false);
            } else {
                self.steer_replies_left
                    .entry(id)
                    .or_insert(REPLIES_TO_READ_A_STEER);
            }
        }

        let cancelled = answer["result"]["stopReason"] == "cancelled";
        if rejected || cancelled || !self.prompting() {
            return;
        }

        let mut unaccepted = self
            .steer_requests
            .values()
            .filter(|id| !self.steer_replies_left.contains_key(*id));
        if let (Some(id), None) = (unaccepted.next(), unaccepted.next()) {
            self.steer_replies_left
                .insert(id.clone(), REPLIES_TO_READ_A_STEER);
        }
    }

    fn session_updated(&mut self, update: &Value) {
        let tool = || update["toolCallId"].as_str().unwrap_or_default();

        match update["sessionUpdate"].as_str() {
            Some("agent_message_chunk" | "agent_thought_chunk") => self.blocking_tools.clear(),
            Some("tool_call") => {
                self.blocking_tools.insert(tool().to_owned());
            }
            Some("tool_call_update")
                if matches!(update["status"].as_str(), Some("completed" | "failed"))
                    && self.blocking_tools.remove(tool()) =>
            {
                for left in self.steer_replies_left.values_mut() {
                    *left = 1;
                }
            }
            Some("usage_update") if update["_meta"]["antigravity"]["turnUsage"].is_object() => {
                self.blocking_tools.clear();
                self.model_replied();
            }
            _ => {}
        }
    }

    fn model_replied(&mut self) {
        for left in self.steer_replies_left.values_mut() {
            *left -= 1;
        }
        let read: Vec<String> = self
            .steer_replies_left
            .extract_if(|_, left| *left == 0)
            .map(|(id, _)| id)
            .collect();

        self.steer_requests.retain(|_, id| !read.contains(id));
        self.steer_outcomes
            .extend(read.into_iter().map(|id| (id, true)));
    }
}

pub struct Wire {
    pub keeper: KeptHandle,
    pub state: Mutex<State>,
    pub offset: std::sync::atomic::AtomicU64,
    pub owner: Mutex<Value>,
    io: Arc<super::session::SessionIo>,
    pub(super) gate: Semaphore,
    waiting: std::sync::atomic::AtomicBool,
    pub durable: std::sync::atomic::AtomicBool,
    pub response: Notify,
    checkpoint: Notify,
    pub eof: std::sync::atomic::AtomicBool,
    steers_fenced: std::sync::atomic::AtomicBool,
    send_gate: tokio::sync::Mutex<()>,
    pub discarded: Mutex<String>,
}

impl Wire {
    pub fn persist(&self) -> Result<()> {
        let mut owner = self.owner.lock().unwrap();
        owner["state"]["rpc"] = serde_json::to_value(&*self.state.lock().unwrap())?;
        self.keeper.set_owner(&owner)
    }

    pub(super) fn report_output_limit_hit(&self, harness: &str) {
        let state = self.state.lock().unwrap();
        let mut unanswered = state.outbound.values();
        let request = match (unanswered.next(), unanswered.next()) {
            (Some(only), None) => Some(only.as_str()),
            _ => None,
        };
        let harness = harness
            .parse()
            .unwrap_or(agents_contract::Harness::Unknown(harness.into()));
        account::telemetry::capture(account::telemetry::Event::AgentOutputLimitHit {
            harness: crate::telemetry_id(&harness).map_or_else(
                || account::telemetry::Harness::new(&harness),
                account::telemetry::Harness::acp_preset,
            ),
            request,
            agent_version: None,
        });
    }

    pub fn advance(&self) {
        if self
            .waiting
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            self.gate.add_permits(1);
        }
    }

    pub fn processed(&self) {
        self.waiting
            .store(true, std::sync::atomic::Ordering::SeqCst);
        if !self.durable.load(std::sync::atomic::Ordering::SeqCst)
            || !self.io.emit(super::session::Event::Checkpoint)
        {
            self.advance();
        }
    }

    pub fn take_steer_outcome(&self, steer_id: &str) -> Option<bool> {
        self.state.lock().unwrap().steer_outcomes.remove(steer_id)
    }

    pub fn steer_outcome(&self, steer_id: &str) -> Option<bool> {
        let state = self.state.lock().unwrap();
        state.steer_outcomes.get(steer_id).copied()
    }

    pub fn finish_steers(&self) {
        let state = &mut *self.state.lock().unwrap();
        let read = state.steer_replies_left.drain().map(|(id, _)| (id, true));
        state.steer_outcomes.extend(read);
    }

    pub async fn fence_steers(&self) {
        self.steers_fenced
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let _send = self.send_gate.lock().await;
    }

    pub fn settle_steer_state(&self, steer_id: &str) -> (Option<bool>, bool) {
        let mut state = self.state.lock().unwrap();
        let outcome = state.steer_outcomes.remove(steer_id);
        let sent = state.steer_replies_left.contains_key(steer_id)
            || state.steer_requests.values().any(|id| id == steer_id);
        (outcome, sent)
    }

    pub async fn resumed_response(&self) -> Result<Value> {
        loop {
            let notified = self.response.notified();
            if let Some(value) = self.state.lock().unwrap().prompt_result.take() {
                if let Some(error) = value.get("error") {
                    let error: agent_client_protocol::Error =
                        serde_json::from_value(error.clone())?;
                    return Err(error.into());
                }
                return Ok(value["result"].clone());
            }
            notified.await;
        }
    }
}

pub(super) fn connect(
    mut kept: Kept,
    owner: Value,
    io: Arc<super::session::SessionIo>,
    resume_at: Option<u64>,
) -> Result<(Arc<Wire>, tokio::io::DuplexStream)> {
    let keeper = kept.handle();
    let mut lines = kept.take_stdout().expect("keeper stdout").lines();
    if let Some(offset) = resume_at {
        lines.skip_to(offset)?;
        keeper.ack(offset);
    }
    let state: State = owner["state"]
        .get("rpc")
        .cloned()
        .map(serde_json::from_value)
        .transpose()?
        .unwrap_or_default();
    let wire = Arc::new(Wire {
        offset: std::sync::atomic::AtomicU64::new(resume_at.unwrap_or(keeper.start())),
        keeper,
        state: Mutex::new(state),
        owner: Mutex::new(owner),
        io,
        gate: Semaphore::new(usize::from(resume_at.is_none())),
        waiting: std::sync::atomic::AtomicBool::new(resume_at.is_some()),
        durable: std::sync::atomic::AtomicBool::new(false),
        response: Notify::new(),
        checkpoint: Notify::new(),
        eof: std::sync::atomic::AtomicBool::new(false),
        steers_fenced: std::sync::atomic::AtomicBool::new(false),
        send_gate: tokio::sync::Mutex::new(()),
        discarded: Mutex::new(String::new()),
    });
    let (library, bridge) = tokio::io::duplex(1024 * 1024);
    let (reader, mut writer) = tokio::io::split(bridge);
    let stdin = Arc::new(tokio::sync::Mutex::new(
        kept.take_stdin().expect("keeper stdin"),
    ));
    let replay_stdin = stdin.clone();
    let outgoing = wire.clone();
    let base = wire.owner.lock().unwrap()["state"]["id_base"]
        .as_u64()
        .ok_or_else(|| system::error::anyhow!("ACP keeper has no request id base"))?
        .checked_add(1)
        .ok_or_else(|| system::error::anyhow!("ACP request id base is exhausted"))?;
    wire.owner.lock().unwrap()["state"]["id_base"] = Value::from(base);
    wire.persist()?;
    let ids = Arc::new(Mutex::new(HashMap::<String, Value>::new()));
    let incoming_ids = ids.clone();
    tokio::spawn(async move {
        let result: Result<()> = async {
            let mut messages = tokio::io::BufReader::new(reader).lines();
            while let Some(line) = messages.next_line().await? {
                let mut value: Value = serde_json::from_str(&line)?;
                if value["method"] == "$/cancel_request" {
                    if keep::handing_off() {
                        continue;
                    }
                    if let Some(id) = value.pointer_mut("/params/requestId") {
                        *id = Value::String(format!("{base}:{id}"));
                    }
                }
                let mut answer = false;
                let mut answered_id = None;
                let mut _steer_send = None;
                if let Some(id) = value.get("id").cloned() {
                    if value.get("method").is_some() {
                        let remapped = format!("{base}:{id}");
                        let steer_id = if value["method"] == "session/prompt" {
                            value
                                .get_mut("params")
                                .and_then(Value::as_object_mut)
                                .and_then(|params| {
                                    let steer_id = params
                                        .get_mut("_meta")
                                        .and_then(Value::as_object_mut)
                                        .and_then(|meta| meta.remove("_orxSteerId"))
                                        .and_then(|v| v.as_str().map(str::to_owned));
                                    if params
                                        .get("_meta")
                                        .and_then(Value::as_object)
                                        .is_some_and(serde_json::Map::is_empty)
                                    {
                                        params.remove("_meta");
                                    }
                                    steer_id
                                })
                        } else {
                            None
                        };
                        if steer_id.is_some() {
                            _steer_send = Some(outgoing.send_gate.lock().await);
                            if outgoing
                                .steers_fenced
                                .load(std::sync::atomic::Ordering::SeqCst)
                            {
                                continue;
                            }
                        }
                        ids.lock().unwrap().insert(remapped.clone(), id);
                        value["id"] = Value::String(remapped.clone());
                        let mut state = outgoing.state.lock().unwrap();
                        if let Some(steer_id) = steer_id {
                            state.steer_requests.insert(remapped.clone(), steer_id);
                        }
                        state.outbound.insert(
                            remapped,
                            value["method"]
                                .as_str()
                                .expect("library request method")
                                .to_owned(),
                        );
                    } else {
                        let key = id.to_string();
                        let mut state = outgoing.state.lock().unwrap();
                        if let Some(request) = state.inbound.get(&key).cloned() {
                            answered_id = Some((key, request["_orxOffset"].clone()));
                            answer = !matches!(
                                request["method"].as_str(),
                                Some("session/request_permission" | "terminal/wait_for_exit")
                            );
                            state
                                .answered
                                .insert(request["_orxOffset"].to_string(), value.clone());
                        }
                    }
                    outgoing.persist()?;
                }
                let mut bytes = serde_json::to_vec(&value)?;
                bytes.push(b'\n');
                {
                    let mut stdin = stdin.lock().await;
                    stdin.write_all(&bytes).await?;
                    stdin.flush().await?;
                }
                if let Some((id, offset)) = answered_id {
                    {
                        let mut state = outgoing.state.lock().unwrap();
                        if state
                            .inbound
                            .get(&id)
                            .is_some_and(|request| request["_orxOffset"] == offset)
                        {
                            state.inbound.remove(&id);
                        }
                    }
                    outgoing.persist()?;
                    if answer {
                        outgoing.processed();
                    } else {
                        outgoing.checkpoint.notify_one();
                    }
                }
            }
            Ok(())
        }
        .await;
        if let Err(error) = result {
            eprintln!(
                "orx up: ACP keeper {} input failed: {error}",
                outgoing.keeper.id()
            );
            outgoing.gate.close();
            outgoing
                .keeper
                .stop(std::time::Duration::from_secs(5))
                .await;
        }
    });
    let incoming = wire.clone();
    tokio::spawn(async move {
        let result: Result<()> = async {
            let mut injected = None;
            loop {
                let Ok(permit) = incoming.gate.acquire().await else {
                    break;
                };
                permit.forget();
                let injected = injected.get_or_insert_with(|| {
                    incoming
                        .state
                        .lock()
                        .unwrap()
                        .inbound
                        .values()
                        .cloned()
                        .collect::<Vec<_>>()
                        .into_iter()
                });
                let (mut value, offset) = if let Some(value) = injected.next() {
                    (
                        value,
                        incoming.offset.load(std::sync::atomic::Ordering::SeqCst),
                    )
                } else {
                    let next = tokio::select! {
                        biased;
                        _ = incoming.checkpoint.notified() => {
                            incoming.processed();
                            continue;
                        }
                        next = next_message(&mut lines, &incoming.discarded) => next?,
                    };
                    let Some(next) = next else {
                        break;
                    };
                    next
                };
                incoming
                    .offset
                    .store(offset, std::sync::atomic::Ordering::SeqCst);
                if let Some(id) = value.get("id").cloned() {
                    if value.get("method").is_some() {
                        let key = id.to_string();
                        let request_offset = value
                            .as_object_mut()
                            .and_then(|value| value.remove("_orxOffset"))
                            .unwrap_or_else(|| Value::from(offset));
                        let answered = incoming
                            .state
                            .lock()
                            .unwrap()
                            .answered
                            .get(&request_offset.to_string())
                            .cloned();
                        if let Some(answer) = answered {
                            {
                                let mut stdin = replay_stdin.lock().await;
                                stdin.write_all(format!("{answer}\n").as_bytes()).await?;
                                stdin.flush().await?;
                            }
                            incoming.state.lock().unwrap().inbound.remove(&key);
                            incoming.processed();
                            continue;
                        }
                        let mut pending = value.clone();
                        pending["_orxOffset"] = request_offset.clone();
                        incoming.state.lock().unwrap().inbound.insert(key, pending);
                        if value["method"] == "terminal/create" {
                            let identity = format!("{}:{request_offset}", incoming.keeper.id());
                            let meta = value
                                .get_mut("params")
                                .and_then(Value::as_object_mut)
                                .map(|params| params.entry("_meta").or_insert_with(|| json!({})))
                                .map(|meta| {
                                    if !meta.is_object() {
                                        *meta = json!({});
                                    }
                                    meta
                                })
                                .and_then(Value::as_object_mut);
                            if let Some(meta) = meta {
                                meta.insert(super::session::REQUEST_META.into(), identity.into());
                            }
                        }
                    } else {
                        let key = id
                            .as_str()
                            .map(str::to_owned)
                            .unwrap_or_else(|| id.to_string());
                        let (original, notify) = {
                            let mut ids = incoming_ids.lock().unwrap();
                            let mut state = incoming.state.lock().unwrap();
                            let original = ids.remove(&key);
                            let pending = state.outbound.remove(&key);
                            if pending.as_deref() == Some("session/prompt") {
                                state.prompt_answered(&key, &value);
                            }
                            let notify = if pending.as_deref() == Some("session/prompt") {
                                let still_prompting = if original.is_none() {
                                    state.outbound.iter().any(|(id, method)| {
                                        method == "session/prompt" && !ids.contains_key(id)
                                    })
                                } else {
                                    state.prompting()
                                };
                                if !still_prompting {
                                    state.prompt_result = Some(value.clone());
                                    true
                                } else {
                                    false
                                }
                            } else {
                                false
                            };
                            (original, notify)
                        };
                        if notify {
                            incoming.response.notify_one();
                        }
                        if let Some(original) = original {
                            value["id"] = original;
                        } else {
                            incoming.processed();
                            continue;
                        }
                        writer.write_all(format!("{value}\n").as_bytes()).await?;
                        incoming.processed();
                        continue;
                    }
                }
                if value["method"] == "session/update" && incoming.io.owns(&value["params"]) {
                    incoming
                        .state
                        .lock()
                        .unwrap()
                        .session_updated(&value["params"]["update"]);
                }
                writer.write_all(format!("{value}\n").as_bytes()).await?;
            }
            Ok(())
        }
        .await;
        if let Err(error) = result {
            eprintln!(
                "orx up: ACP keeper {} output failed: {error}",
                incoming.keeper.id()
            );
        }
        incoming
            .eof
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = writer.shutdown().await;
    });
    Ok((wire, library))
}

/// The agent's next JSON-RPC message and the offset after it. The SDK answers every line that
/// is not JSON with a parse error, and some agents exit on it, so other lines are set aside.
async fn next_message(
    lines: &mut keep::KeptLines,
    discarded: &Mutex<String>,
) -> Result<Option<(Value, u64)>> {
    while let Some((mut line, offset)) = lines.next_line().await? {
        // Windows PowerShell starts a redirected stream with a byte-order mark.
        if line.starts_with('\u{feff}') {
            line.drain(..'\u{feff}'.len_utf8());
        }
        if line.trim().is_empty() {
            continue;
        }
        if let Ok(value) = serde_json::from_str(&line) {
            return Ok(Some((value, offset)));
        }
        let mut tail = discarded.lock().unwrap();
        tail.push_str(&line);
        tail.push('\n');
        let mut start = tail
            .len()
            .saturating_sub(super::session::MAX_OUTPUT_TAIL_BYTES);
        while !tail.is_char_boundary(start) {
            start += 1;
        }
        tail.drain(..start);
    }
    Ok(None)
}
