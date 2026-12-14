use crate::store::StoreExt;
use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use agent_client_protocol::schema::{v1::RequestPermissionRequest, ProtocolVersion};
use agent_client_protocol::{Agent, ByteStreams, ConnectionTo, Responder, UntypedMessage};
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot};
use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};

use super::Definition;
use crate::error::{anyhow, bail, Result};

pub(super) const MAX_OUTPUT_TAIL_BYTES: usize = 8192;

pub enum Event {
    Checkpoint,
    Update(Value),
    TerminalOutput { id: String, output: String },
    Permission { id: String, request: Value },
}

struct Permission {
    responder: Responder,
    options: Vec<String>,
    auto_option: Option<String>,
}

#[derive(Default)]
pub(super) struct SessionIo {
    native_id: Mutex<Option<String>>,
    events: Mutex<Option<mpsc::UnboundedSender<Event>>>,
    replay: Mutex<Option<Vec<Event>>>,
    permissions: Mutex<HashMap<String, Permission>>,
    one_shot: std::sync::atomic::AtomicBool,
}

impl SessionIo {
    fn owns(&self, params: &Value) -> bool {
        self.native_id
            .lock()
            .unwrap()
            .as_deref()
            .is_some_and(|id| params["sessionId"].as_str() == Some(id))
    }

    pub(super) fn emit(&self, event: Event) -> bool {
        let events = self.events.lock().unwrap();
        if let Some(sender) = events.as_ref() {
            return sender.send(event).is_ok();
        }
        if matches!(event, Event::Update(_) | Event::TerminalOutput { .. }) {
            if let Some(replay) = self.replay.lock().unwrap().as_mut() {
                replay.push(event);
            }
        }
        false
    }

    fn cancel_permissions(&self) {
        for (_, pending) in self.permissions.lock().unwrap().drain() {
            let _ = pending
                .responder
                .respond(json!({"outcome": {"outcome": "cancelled"}}));
        }
    }
}

pub struct Client {
    alphaxiv_signed_in: bool,
    skills: Option<u64>,
    launch: Definition,
    configuration_lock: tokio::sync::Mutex<()>,
    pub connection: ConnectionTo<Agent>,
    pub initialized: Value,
    io: Arc<SessionIo>,
    stop: Mutex<Option<oneshot::Sender<Stop>>>,
    closed: tokio::sync::watch::Receiver<Option<String>>,
    idle_since: Mutex<Option<Instant>>,
    delegated: Arc<super::delegated::Delegated>,
    pub(crate) wire: Arc<super::wire::Wire>,
}

fn exited(method: &str) -> agent_client_protocol::Error {
    let mut error = agent_client_protocol::Error::internal_error();
    error.message = format!("ACP agent exited while handling {method}");
    error.data(json!({"reason": agent_client_protocol::INCOMING_TRANSPORT_CLOSED_REASON, "method": method}))
}

pub(crate) enum Stop {
    Shutdown(bool),
    Failure(String),
}

struct ConfigurationActivity<'a> {
    client: &'a Client,
    was_idle: bool,
}

impl Drop for ConfigurationActivity<'_> {
    fn drop(&mut self) {
        let events = self.client.io.events.lock().unwrap();
        if self.was_idle && events.is_none() {
            *self.client.idle_since.lock().unwrap() = Some(Instant::now());
        }
    }
}

impl Client {
    pub fn approve_pending(&self) -> Result<Vec<(String, String)>> {
        let mut permissions = self.io.permissions.lock().unwrap();
        let approved: Vec<_> = permissions
            .iter()
            .filter_map(|(id, pending)| {
                pending
                    .auto_option
                    .as_ref()
                    .map(|option| (id.clone(), option.clone()))
            })
            .collect();
        for (id, selected) in &approved {
            let pending = permissions
                .remove(id)
                .expect("permission held under the same lock");
            pending
                .responder
                .respond(json!({"outcome": {"outcome": "selected", "optionId": selected}}))?;
        }
        Ok(approved)
    }

    pub async fn configure(&self, session_id: &str, option_id: &str, value: &str) -> Result<()> {
        let _lock = self.configuration_lock.lock().await;
        let _activity = ConfigurationActivity {
            client: self,
            was_idle: self.idle_since.lock().unwrap().take().is_some(),
        };
        let state = crate::store::Store::open()?
            .acp_session_state(session_id)?
            .ok_or_else(|| anyhow!("ACP session no longer exists"))?;
        let native_id = self
            .native_id()
            .ok_or_else(|| anyhow!("Start the conversation before changing agent options"))?;
        if let Some(options) = state.configuration["configOptions"].as_array() {
            let option = options
                .iter()
                .find(|option| {
                    option["id"].as_str() == Some(option_id) && option["type"] == "select"
                })
                .ok_or_else(|| anyhow!("This agent option is no longer available"))?;
            let valid = select_has_value(option, value);
            if !valid {
                bail!("This agent option value is no longer available");
            }
            let response = self
                .request(
                    "session/set_config_option",
                    json!({"sessionId": native_id, "configId": option_id, "value": value}),
                )
                .await?;
            if !response["configOptions"].is_array() {
                bail!("Agent did not return its updated configuration");
            }
            crate::store::Store::open()?.apply_acp_configuration_update(
                session_id,
                &json!({"sessionUpdate": "config_option_update", "configOptions": response["configOptions"]}),
            )?;
        } else {
            let (section, available, current, method, key) = match option_id {
                "mode" => (
                    "modes",
                    "availableModes",
                    "currentModeId",
                    "session/set_mode",
                    "modeId",
                ),
                "model" => (
                    "models",
                    "availableModels",
                    "currentModelId",
                    "session/set_model",
                    "modelId",
                ),
                _ => bail!("Unknown native agent option"),
            };
            if !state.configuration[section][available]
                .as_array()
                .into_iter()
                .flatten()
                .any(|option| {
                    option[if section == "models" { "modelId" } else { "id" }].as_str()
                        == Some(value)
                })
            {
                bail!("This agent option value is no longer available");
            }
            self.request(method, json!({"sessionId": native_id, key: value}))
                .await?;
            crate::store::Store::open()?.set_acp_configuration_value(
                session_id,
                &format!("$.{section}.{current}"),
                &json!(value),
            )?;
        }
        Ok(())
    }

    pub async fn apply_saved_configuration(&self, session_id: &str, saved: &Value) -> Result<()> {
        if let Some(options) = saved["configOptions"].as_array() {
            for option in options {
                let (Some(id), Some(value)) =
                    (option["id"].as_str(), option["currentValue"].as_str())
                else {
                    continue;
                };
                let current = crate::store::Store::open()?
                    .acp_session_state(session_id)?
                    .map(|state| state.configuration)
                    .unwrap_or_default();
                let available = current["configOptions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|option| option["id"].as_str() == Some(id));
                if let Some(option) = available {
                    if option["currentValue"].as_str() != Some(value)
                        && select_has_value(option, value)
                    {
                        self.configure(session_id, id, value).await?;
                    }
                }
            }
        }
        if !saved["configOptions"].is_array() {
            for (id, section, available, current, key) in [
                (
                    "model",
                    "models",
                    "availableModels",
                    "currentModelId",
                    "modelId",
                ),
                ("mode", "modes", "availableModes", "currentModeId", "id"),
            ] {
                let Some(value) = saved[section][current].as_str() else {
                    continue;
                };
                let configuration = crate::store::Store::open()?
                    .acp_session_state(session_id)?
                    .map(|state| state.configuration)
                    .unwrap_or_default();
                if !configuration["configOptions"].is_array()
                    && configuration[section][current].as_str() != Some(value)
                    && configuration[section][available]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|option| option[key].as_str() == Some(value))
                {
                    self.configure(session_id, id, value).await?;
                }
            }
        }
        Ok(())
    }

    pub async fn restore(
        &self,
        native_id: &str,
        cwd: &Path,
        mcp_servers: Vec<agent_client_protocol::schema::v1::McpServer>,
    ) -> Result<Value> {
        use agent_client_protocol::schema::v1::{LoadSessionRequest, ResumeSessionRequest};
        let capabilities = &self.initialized["agentCapabilities"];
        let method = if capabilities["sessionCapabilities"]["resume"].is_object() {
            "session/resume"
        } else if capabilities["loadSession"].as_bool() == Some(true) {
            "session/load"
        } else {
            bail!("The agent cannot restore this session. Send a message to continue with the saved transcript");
        };
        self.set_native_id(native_id)?;
        let params = if method == "session/resume" {
            serde_json::to_value(
                ResumeSessionRequest::new(native_id.to_owned(), cwd).mcp_servers(mcp_servers),
            )?
        } else {
            serde_json::to_value(
                LoadSessionRequest::new(native_id.to_owned(), cwd).mcp_servers(mcp_servers),
            )?
        };
        let error = match self.request(method, params).await {
            Ok(response) => return Ok(response),
            Err(error) => error,
        };
        let not_found = error
            .downcast_ref::<agent_client_protocol::Error>()
            .is_some_and(|error| error.code == agent_client_protocol::ErrorCode::ResourceNotFound);
        if not_found || !self.lists_without(native_id).await {
            return Err(error);
        }
        let mut missing = agent_client_protocol::Error::resource_not_found(None);
        missing.message = format!("The agent no longer has session {native_id}: {error}");
        Err(missing.into())
    }

    /// Whether the agent's own session list leaves out `native_id`. Some agents answer restoring a
    /// session they no longer have with a generic error instead of `ResourceNotFound`.
    async fn lists_without(&self, native_id: &str) -> bool {
        if !self.initialized["agentCapabilities"]["sessionCapabilities"]["list"].is_object() {
            return false;
        }
        let mut cursor: Option<String> = None;
        for _ in 0..100 {
            let params = match &cursor {
                Some(cursor) => json!({"cursor": cursor}),
                None => json!({}),
            };
            let Ok(page) = self.request("session/list", params).await else {
                return false;
            };
            let Some(sessions) = page["sessions"].as_array() else {
                return false;
            };
            if sessions
                .iter()
                .any(|session| session["sessionId"] == native_id)
            {
                return false;
            }
            match page["nextCursor"].as_str() {
                Some(next) => cursor = Some(next.to_owned()),
                None => return true,
            }
        }
        false
    }

    pub fn awaiting_permission(&self) -> bool {
        !self.io.permissions.lock().unwrap().is_empty()
    }

    /// A tool call the agent reports running proves nothing once its turn ends
    /// (agy never closes an async one), so this asks the processes instead.
    pub(crate) fn running_a_command(&self) -> bool {
        self.delegated.running_a_terminal()
            || crate::process::runs_a_detached_command(self.wire.keeper.pid())
    }

    pub fn native_id(&self) -> Option<String> {
        self.io.native_id.lock().unwrap().clone()
    }

    pub fn set_native_id(&self, id: &str) -> Result<()> {
        self.wire.owner.lock().unwrap()["state"]["native_id"] = json!(id);
        self.wire.persist()?;
        *self.io.native_id.lock().unwrap() = Some(id.to_owned());
        Ok(())
    }

    pub fn mark_one_shot(&self) {
        self.io
            .one_shot
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn cancel_permissions(&self) {
        self.io.cancel_permissions();
    }

    pub fn begin_turn(&self) -> mpsc::UnboundedReceiver<Event> {
        let (sender, receiver) = mpsc::unbounded_channel();
        let mut events = self.io.events.lock().unwrap();
        if let Some(replay) = self.io.replay.lock().unwrap().take() {
            for event in replay {
                if sender.send(event).is_err() {
                    break;
                }
            }
        }
        *events = Some(sender);
        *self.idle_since.lock().unwrap() = None;
        receiver
    }

    pub fn end_turn(&self) {
        if crate::keep::handing_off() {
            return;
        }
        self.wire
            .durable
            .store(false, std::sync::atomic::Ordering::SeqCst);
        self.wire.advance();
        self.io.cancel_permissions();
        self.io.events.lock().unwrap().take();
        *self.idle_since.lock().unwrap() = Some(Instant::now());
    }

    pub fn is_closed(&self) -> bool {
        self.closed.borrow().is_some() || self.wire.eof.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub async fn request(
        &self,
        method: &str,
        params: impl serde::Serialize + Send,
    ) -> Result<Value> {
        self.request_with_timeout(method, params, std::time::Duration::from_secs(30))
            .await
    }

    async fn request_with_timeout(
        &self,
        method: &str,
        params: impl serde::Serialize + Send,
        timeout: std::time::Duration,
    ) -> Result<Value> {
        if self.closed.borrow().is_some() {
            let message = self.connection_error().await.to_string();
            return Err(anyhow!(exited(method)).context(message));
        }
        if matches!(method, "session/new" | "session/load" | "session/resume") {
            self.io.replay.lock().unwrap().take();
        }
        if method == "session/prompt" {
            let mut state = self.wire.state.lock().unwrap();
            if !state
                .outbound
                .values()
                .any(|pending| pending == "session/prompt")
            {
                state.prompt_result = None;
            }
        }
        let request = self
            .connection
            .send_request(UntypedMessage::new(method, params)?)
            .block_task();
        let response = async {
            let mut closed = self.closed.clone();
            tokio::select! {
                biased;
                result = request => {
                    if method == "session/prompt"
                        && result.is_err()
                        && self.wire.eof.load(std::sync::atomic::Ordering::SeqCst)
                        && self.wire.state.lock().unwrap().prompt_result.is_none()
                    {
                        return Err(exited(method).into());
                    }
                    Ok(result?)
                }
                _ = async { closed.wait_for(Option::is_some).await.map(|_| ()) } => {
                    let completed = method == "session/prompt" && self.wire.state.lock().unwrap().prompt_result.is_some();
                    if completed { return self.wire.resumed_response().await; }
                    Err(exited(method).into())
                }
            }
        };
        let result = if method == "session/prompt" {
            response.await
        } else {
            match tokio::time::timeout(timeout, response).await {
                Ok(response) => response,
                Err(_) => {
                    let reason = self
                        .end(Stop::Failure(format!(
                            "{method} timed out after {} seconds",
                            timeout.as_secs()
                        )))
                        .await;
                    return Err(anyhow!(reason));
                }
            }
        };
        match result {
            Err(error) => {
                let stopping =
                    self.closed.borrow().is_some() || self.stop.lock().unwrap().is_none();
                let transport_closed = error
                    .downcast_ref::<agent_client_protocol::Error>()
                    .is_some_and(agent_client_protocol::is_incoming_transport_closed);
                if stopping || transport_closed {
                    let message = self.connection_error().await.to_string();
                    Err(error.context(message))
                } else {
                    Err(error)
                }
            }
            Ok(response) => Ok(response),
        }
    }

    pub(crate) async fn connection_error(&self) -> crate::error::Error {
        match closed_reason(self.closed.clone()).await {
            Ok(message) => anyhow!(message),
            Err(error) => {
                eprintln!("orx up: could not stop {}: {error:#}", self.launch.name);
                error.context(format!(
                    "{} closed its connection before diagnostics were available",
                    self.launch.name
                ))
            }
        }
    }

    pub fn answer(&self, id: &str, selected: &str) -> Result<()> {
        let mut permissions = self.io.permissions.lock().unwrap();
        let pending = permissions
            .get(id)
            .ok_or_else(|| anyhow!("This permission request is no longer pending"))?;
        if !pending.options.iter().any(|option| option == selected) {
            bail!("Select one of the agent's permission options");
        }
        let pending = permissions
            .remove(id)
            .expect("permission checked under the same lock");
        pending
            .responder
            .respond(json!({"outcome": {"outcome": "selected", "optionId": selected}}))?;
        Ok(())
    }

    pub fn cancel(&self) {
        self.io.cancel_permissions();
        if let Some(native_id) = self.native_id() {
            if let Ok(notification) =
                UntypedMessage::new("session/cancel", json!({"sessionId": native_id}))
            {
                let _ = self.connection.send_notification(notification);
            }
        }
    }

    pub async fn shutdown(&self) {
        self.end(Stop::Shutdown(false)).await;
    }

    pub(crate) async fn end(&self, stop: Stop) -> String {
        if crate::keep::handing_off() {
            self.wire.keeper.detach();
            return format!("orx restarted while {} was working.", self.launch.name);
        }
        self.cancel();
        if let Some(sender) = self.stop.lock().unwrap().take() {
            let _ = sender.send(stop);
        }
        self.connection_error().await.to_string()
    }
}

async fn closed_reason(mut closed: tokio::sync::watch::Receiver<Option<String>>) -> Result<String> {
    let completed = tokio::time::timeout(std::time::Duration::from_secs(15), async {
        while closed.changed().await.is_ok() {}
    })
    .await
    .is_ok();
    let reason = closed
        .borrow()
        .clone()
        .ok_or_else(|| anyhow!("The ACP process ended without reporting why"))?;
    if completed {
        Ok(reason)
    } else {
        let message = format!(
            "{reason} Cleanup did not finish within 15 seconds; the agent may still be stopping."
        );
        eprintln!("orx up: {message}");
        Ok(message)
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        if !crate::keep::handing_off() {
            self.io.cancel_permissions();
        }
        self.stop.lock().unwrap().take();
    }
}

pub(super) fn select_has_value(option: &Value, value: &str) -> bool {
    option["type"] == "select"
        && option["options"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|choice| {
                choice["value"].as_str() == Some(value)
                    || choice["options"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|choice| choice["value"].as_str() == Some(value))
            })
}

type ClientSlot = Arc<tokio::sync::Mutex<Option<Arc<Client>>>>;

#[derive(Default)]
pub struct Host {
    clients: Mutex<HashMap<String, ClientSlot>>,
    reaper_started: std::sync::atomic::AtomicBool,
    events: Option<tokio::sync::broadcast::Sender<crate::ui_event::UiEvent>>,
    up_port: std::sync::OnceLock<u16>,
}

impl Host {
    pub fn set_up_port(&self, port: u16) {
        let _ = self.up_port.set(port);
    }

    pub fn new(events: tokio::sync::broadcast::Sender<crate::ui_event::UiEvent>) -> Self {
        Self {
            events: Some(events),
            ..Self::default()
        }
    }

    pub async fn get(
        self: &Arc<Self>,
        session_id: &str,
        definition: &Definition,
        cwd: &Path,
    ) -> Result<Arc<Client>> {
        self.start_reaper();
        let id = definition.id.clone();
        let skills =
            tokio::task::spawn_blocking(move || crate::local::user_skills::fingerprint(&id))
                .await
                .map_err(|error| anyhow!("skill catalog task failed: {error}"))?;
        let slot = self
            .clients
            .lock()
            .unwrap()
            .entry(session_id.to_owned())
            .or_default()
            .clone();
        let mut saved = slot.lock().await;
        if let Some(client) = saved.as_ref().filter(|client| {
            client.closed.borrow().is_none()
                && client.alphaxiv_signed_in == crate::alphaxiv::signed_in()
                && (!crate::local::harness::api::skills_changed(client.skills, skills)
                    || client.running_a_command())
                && client.launch == *definition
        }) {
            *client.idle_since.lock().unwrap() = None;
            return Ok(client.clone());
        }
        if let Some(client) = saved.take() {
            client.shutdown().await;
        }
        let client = spawn(
            definition,
            cwd,
            session_id,
            self.events.clone(),
            self.up_port.get().copied(),
            skills,
        )
        .await?;
        *client.idle_since.lock().unwrap() = None;
        *saved = Some(client.clone());
        Ok(client)
    }

    pub async fn adopt(self: &Arc<Self>, adoption: crate::local::harness::Adoption) -> Result<()> {
        if !adoption.state["initialized"].is_object() {
            bail!(
                "Kept ACP agent {} has no saved initialization result",
                adoption.keep_id
            );
        }
        let definition: Definition = serde_json::from_value(adoption.state["definition"].clone())?;
        let cwd: std::path::PathBuf = serde_json::from_value(adoption.state["cwd"].clone())?;
        let owner = crate::keep::Owner::Agent {
            harness: definition.id.clone(),
            session_id: adoption.session_id.clone(),
            state: adoption.state,
        }
        .to_value();
        let kept = crate::keep::attach(&adoption.keep_id).await?;
        let offset = adoption.resume_at.unwrap_or_else(|| kept.handle().start());
        let client = connect(
            &definition,
            &cwd,
            &adoption.session_id,
            self.events.clone(),
            self.up_port.get().copied(),
            kept,
            owner,
            Some(offset),
            StderrLog::at(stderr_path(&definition, &adoption.session_id), false),
        )
        .await?;
        for (keep_id, command_id, state) in adoption.commands {
            client.delegated.adopt(&keep_id, command_id, state).await?;
        }
        self.clients.lock().unwrap().insert(
            adoption.session_id,
            Arc::new(tokio::sync::Mutex::new(Some(client.clone()))),
        );
        if adoption.resume_at.is_none() {
            client.wire.advance();
        }
        self.start_reaper();
        Ok(())
    }

    pub async fn connected(&self, session_id: &str) -> Result<Arc<Client>> {
        let slot = self
            .clients
            .lock()
            .unwrap()
            .get(session_id)
            .cloned()
            .ok_or_else(|| anyhow!("The ACP connection has ended"))?;
        let client = slot
            .lock()
            .await
            .as_ref()
            .cloned()
            .filter(|client| client.closed.borrow().is_none())
            .ok_or_else(|| anyhow!("The ACP connection has ended"))?;
        Ok(client)
    }

    pub async fn answer(&self, session_id: &str, id: &str, selected: &str) -> Result<()> {
        self.connected(session_id).await?.answer(id, selected)
    }

    pub async fn stop(&self, session_id: &str) {
        let _ = self.stop_and_settle_steers(session_id, &[]).await;
    }

    pub(crate) async fn stop_and_settle_steers(
        &self,
        session_id: &str,
        steers: &[String],
    ) -> crate::local::opencode::InterruptedSteers {
        let mut outcome = crate::local::opencode::InterruptedSteers::default();
        let slot = self.clients.lock().unwrap().get(session_id).cloned();
        if let Some(slot) = slot {
            let mut saved = slot.lock().await;
            if let Some(client) = saved.take() {
                if !steers.is_empty() {
                    client.wire.fence_steers().await;
                    for id in steers {
                        match client.wire.settle_steer_state(id) {
                            (Some(true), _) => outcome.read.push(id.clone()),
                            (None, true) => outcome.unknown.push(id.clone()),
                            (Some(false), _) | (None, false) => {}
                        }
                    }
                    if !outcome.unknown.is_empty() {
                        outcome.unknown_reason =
                            Some("the turn was stopped before the agent answered".into());
                    }
                }
                client.shutdown().await;
            }
        }
        self.prune_slots();
        outcome
    }

    fn prune_slots(&self) {
        self.clients.lock().unwrap().retain(|_, slot| {
            Arc::strong_count(slot) > 1
                || slot.try_lock().map_or(true, |saved| {
                    saved
                        .as_ref()
                        .is_some_and(|client| client.closed.has_changed().is_ok())
                })
        });
    }

    pub async fn shutdown(&self) {
        let slots = std::mem::take(&mut *self.clients.lock().unwrap());
        for slot in slots.into_values() {
            if let Some(client) = slot.lock().await.take() {
                client.shutdown().await;
            }
        }
        super::stop_one_shots().await;
    }

    fn start_reaper(self: &Arc<Self>) {
        if self
            .reaper_started
            .swap(true, std::sync::atomic::Ordering::AcqRel)
        {
            return;
        }
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(crate::local::agent_lifecycle::REAPER_INTERVAL).await;
                let Some(host) = weak.upgrade() else {
                    break;
                };
                host.reap_idle_at(
                    Instant::now(),
                    crate::local::agent_lifecycle::IdlePolicy::current(),
                )
                .await;
            }
        });
    }

    async fn reap_idle_at(&self, now: Instant, policy: crate::local::agent_lifecycle::IdlePolicy) {
        self.prune_slots();
        let slots: Vec<_> = self.clients.lock().unwrap().values().cloned().collect();
        let mut idle = Vec::new();
        for slot in slots {
            if let Ok(saved) = slot.try_lock() {
                if let Some(client) = saved.as_ref() {
                    let since = *client.idle_since.lock().unwrap();
                    if let Some(since) = since.filter(|_| !client.running_a_command()) {
                        idle.push((slot.clone(), now.saturating_duration_since(since)));
                    }
                }
            }
        }
        let over_limit = policy.over_limit(&idle.iter().map(|(_, age)| *age).collect::<Vec<_>>());
        for (index, (slot, age)) in idle.into_iter().enumerate() {
            if age < policy.idle_timeout && !over_limit.contains(&index) {
                continue;
            }
            if let Ok(mut saved) = slot.try_lock() {
                let idle = saved.as_ref().is_some_and(|client| {
                    client.idle_since.lock().unwrap().is_some()
                        && !client.awaiting_permission()
                        && !client.running_a_command()
                });
                if idle {
                    if let Some(client) = saved.take() {
                        client.end(Stop::Shutdown(true)).await;
                    }
                }
            }
        }
    }
}

pub(super) const INITIALIZATION_BOUND: std::time::Duration = std::time::Duration::from_secs(60);

pub(super) async fn spawn(
    definition: &Definition,
    cwd: &Path,
    session_id: &str,
    events: Option<tokio::sync::broadcast::Sender<crate::ui_event::UiEvent>>,
    up_port: Option<u16>,
    skills: Option<u64>,
) -> Result<Arc<Client>> {
    let (mut command, executable) = command(definition, cwd)?;
    if up_port.is_some() {
        crate::local::chat::set_chat_session_env(
            &mut command,
            session_id,
            &definition.id,
            up_port,
        )?;
    }
    let owner = owner(definition, cwd, session_id, skills);
    let stderr = StderrLog::at(stderr_path(definition, session_id), false);
    let kept = crate::keep::spawn(crate::keep::Keep {
        command: command.as_std(),
        io: crate::keep::Io::Pipes {
            stderr: Some(stderr.path.clone()),
        },
        retain: crate::keep::LOSSLESS,
        owner: owner.clone(),
    })
    .await
    .map_err(|error| start_error(definition, &executable, error))?;
    connect(
        definition, cwd, session_id, events, up_port, kept, owner, None, stderr,
    )
    .await
}

pub(super) async fn spawn_here(
    definition: &Definition,
    cwd: &Path,
    session_id: &str,
) -> Result<Arc<Client>> {
    let (mut command, executable) = command(definition, cwd)?;
    let directory = crate::data_dir::data_dir();
    std::fs::create_dir_all(&directory)
        .map_err(|error| anyhow!("Could not create {}: {error}", directory.display()))?;
    let path = directory.join(format!(
        "agent-acp-here-{}.log",
        uuid::Uuid::new_v4().simple()
    ));
    let stderr = StderrLog::at(path, true);
    let kept = crate::keep::spawn_here(&mut command, Some(&stderr.path))
        .map_err(|error| start_error(definition, &executable, error))?;
    let owner = owner(definition, cwd, session_id, None);
    connect(
        definition, cwd, session_id, None, None, kept, owner, None, stderr,
    )
    .await
}

fn start_error(
    definition: &Definition,
    executable: &Path,
    error: crate::error::Error,
) -> crate::error::Error {
    anyhow!(
        "Could not start {} ({}): {error}",
        definition.name,
        executable.display()
    )
}

fn stderr_path(definition: &Definition, session_id: &str) -> std::path::PathBuf {
    if definition.id == "antigravity" {
        crate::local::harness::antigravity::log_path(session_id)
    } else {
        crate::data_dir::data_dir().join(format!("agent-acp-{session_id}.log"))
    }
}

struct StderrLog {
    path: std::path::PathBuf,
    start: u64,
    temporary: bool,
}

impl StderrLog {
    fn at(path: std::path::PathBuf, temporary: bool) -> Self {
        let start = std::fs::metadata(&path).map_or(0, |metadata| metadata.len());
        Self {
            path,
            start,
            temporary,
        }
    }

    fn tail(&self) -> std::io::Result<Vec<u8>> {
        use std::io::{Read, Seek};
        let mut file = std::fs::File::open(&self.path)?;
        let length = file.metadata()?.len();
        let from = self
            .start
            .max(length.saturating_sub(MAX_OUTPUT_TAIL_BYTES as u64))
            .min(length);
        file.seek(std::io::SeekFrom::Start(from))?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(bytes)
    }
}

impl Drop for StderrLog {
    fn drop(&mut self) {
        if self.temporary {
            if let Err(error) = std::fs::remove_file(&self.path) {
                if error.kind() != std::io::ErrorKind::NotFound {
                    eprintln!("orx up: could not remove {}: {error}", self.path.display());
                }
            }
        }
    }
}

fn owner(definition: &Definition, cwd: &Path, session_id: &str, skills: Option<u64>) -> Value {
    crate::keep::Owner::Agent {
        harness: definition.id.clone(),
        session_id: session_id.to_owned(),
        state: json!({"definition": definition, "cwd": cwd, "alphaxiv_signed_in": crate::alphaxiv::signed_in(), "skills": skills, "id_base": 0}),
    }
    .to_value()
}

fn command(
    definition: &Definition,
    cwd: &Path,
) -> Result<(tokio::process::Command, std::path::PathBuf)> {
    definition.validate_launch()?;
    let executable = super::executable_path(&definition.executable).ok_or_else(|| {
        anyhow!(
            "Executable not found: {}. Install {} or check its launch command.",
            definition.executable,
            definition.name
        )
    })?;
    let zcode = Path::new(&definition.executable)
        .file_stem()
        .is_some_and(|name| name == "zcode-acp-server")
        && definition.arguments.is_empty();
    let mut command = if zcode {
        let node = crate::local::harness::managed::node()
            .or_else(|| super::executable_path("node"))
            .ok_or_else(|| anyhow!("ZCode ACP requires Node.js on PATH"))?;
        let mut command = crate::process::tokio_command(node);
        command
            .args(["-e", orx_agents::harness::acp::auth::ZCODE_RUNTIME])
            .arg(&executable)
            .arg("--orx-launch");
        crate::local::shell_env::prepare_env(&mut command);
        crate::local::harness::managed::environment(&mut command, &executable);
        command
    } else {
        crate::local::harness::managed::command(&executable)
    };
    command.args(&definition.arguments).current_dir(cwd);
    Ok((command, executable))
}

#[allow(clippy::too_many_arguments)]
async fn connect(
    definition: &Definition,
    cwd: &Path,
    session_id: &str,
    events: Option<tokio::sync::broadcast::Sender<crate::ui_event::UiEvent>>,
    up_port: Option<u16>,
    kept: crate::keep::Kept,
    owner: Value,
    resume_at: Option<u64>,
    stderr: StderrLog,
) -> Result<Arc<Client>> {
    let alphaxiv_signed_in: bool =
        serde_json::from_value(owner["state"]["alphaxiv_signed_in"].clone())?;
    let skills = owner["state"]["skills"].as_u64();
    let saved_initialized = owner["state"].get("initialized").cloned();
    let saved_native_id = owner["state"]["native_id"].as_str().map(str::to_owned);
    let io = Arc::new(SessionIo::default());
    if resume_at.is_some() {
        *io.replay.lock().unwrap() = Some(Vec::new());
    }
    *io.native_id.lock().unwrap() = saved_native_id;
    let (wire, transport) = super::wire::connect(kept, owner, io.clone(), resume_at)?;
    let (reader, writer) = tokio::io::split(transport);
    let transport = ByteStreams::new(writer.compat_write(), reader.compat());
    let mut delegated = super::delegated::Delegated::new(cwd);
    delegated.set_session(session_id, &definition.id, up_port);
    let delegated = Arc::new(delegated);
    if Path::new(&definition.executable)
        .file_stem()
        .is_some_and(|name| name == "grok")
        && definition
            .arguments
            .iter()
            .map(String::as_str)
            .eq(["agent", "stdio"])
    {
        delegated.set_agent("grok");
    }
    let request_tools = delegated.clone();
    let notifications = io.clone();
    let chat_id = session_id.to_owned();
    let requests = io.clone();
    let (ready_sender, ready_receiver) = oneshot::channel();
    let ready_sender = Arc::new(Mutex::new(Some(ready_sender)));
    let initialized_sender = ready_sender.clone();
    let (stop_sender, mut stop_receiver) = oneshot::channel();
    let (closed_sender, closed_receiver) = tokio::sync::watch::channel(None);
    let task_io = io.clone();
    let initialized_tools = delegated.clone();
    let client_tools = delegated.clone();
    let task_wire = wire.clone();
    let notification_wire = wire.clone();
    let request_wire = wire.clone();
    let launch = definition.clone();
    tokio::spawn(async move {
        let run = agent_client_protocol::Client
            .builder()
            .on_receive_notification(
                async move |notification: UntypedMessage, _connection| {
                    let handled = async {
                        if notification.method == "session/update"
                            && notifications.owns(&notification.params)
                        {
                            let update = &notification.params["update"];
                            let one_shot = notifications
                                .one_shot
                                .load(std::sync::atomic::Ordering::Relaxed);
                            if !one_shot
                                && matches!(
                                    update["sessionUpdate"].as_str(),
                                    Some("config_option_update" | "current_mode_update")
                                )
                            {
                                let store = crate::store::Store::open().map_err(|error| {
                                    agent_client_protocol::Error::internal_error()
                                        .data(error.to_string())
                                })?;
                                store
                                    .apply_acp_configuration_update(&chat_id, update)
                                    .map_err(|error| {
                                        agent_client_protocol::Error::internal_error()
                                            .data(error.to_string())
                                    })?;
                                if let (Some(events), Ok(Some(session))) =
                                    (&events, store.get_chat_session(&chat_id))
                                {
                                    let busy = notifications.events.lock().unwrap().is_some();
                                    let _ = events.send(crate::ui_event::UiEvent::ChatSession {
                                        session: crate::local::chat::session_json(&session, busy),
                                    });
                                }
                            }
                            let delivered = notifications.emit(Event::Update(update.clone()));
                            if !delivered && update["sessionUpdate"] == "session_info_update" {
                                if let Some(title) = update["title"].as_str() {
                                    if let Ok(store) = crate::store::Store::open() {
                                        if store
                                            .set_chat_session_title_if_placeholder(&chat_id, title)
                                            .unwrap_or(false)
                                        {
                                            if let (Some(events), Ok(Some(session))) =
                                                (&events, store.get_chat_session(&chat_id))
                                            {
                                                let _ = events.send(
                                                    crate::ui_event::UiEvent::ChatSession {
                                                        session: crate::local::chat::session_json(
                                                            &session, false,
                                                        ),
                                                    },
                                                );
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        Ok(())
                    }
                    .await;
                    notification_wire.processed();
                    handled
                },
                agent_client_protocol::on_receive_notification!(),
            )
            .on_receive_request(
                async move |request: UntypedMessage, responder, connection| {
                    if !requests.owns(&request.params) {
                        if matches!(
                            request.method.as_str(),
                            "session/request_permission" | "terminal/wait_for_exit"
                        ) {
                            request_wire.processed();
                        }
                        return responder.respond_with_error(
                            agent_client_protocol::Error::invalid_params()
                                .data("Unknown ACP session"),
                        );
                    }
                    if request.method != "session/request_permission" {
                        if requests.one_shot.load(std::sync::atomic::Ordering::Relaxed) {
                            if request.method == "terminal/wait_for_exit" {
                                request_wire.processed();
                            }
                            return responder.respond_with_error(
                                agent_client_protocol::Error::invalid_params()
                                    .data("Tools are disabled for one-shot requests"),
                            );
                        }
                        if request.method == "terminal/wait_for_exit" {
                            request_wire.processed();
                        }
                        let delegated = request_tools.clone();
                        let terminal_io = requests.clone();
                        connection.spawn(async move {
                            let terminal_id =
                                request.params["terminalId"].as_str().map(str::to_owned);
                            let final_output = if request.method == "terminal/release" {
                                delegated
                                    .request("terminal/output", request.params.clone())
                                    .await
                                    .ok()
                            } else {
                                None
                            };
                            match delegated.request(&request.method, request.params).await {
                                Ok(response) => {
                                    let output = final_output.as_ref().or_else(|| {
                                        (request.method == "terminal/output").then_some(&response)
                                    });
                                    if let (Some(id), Some(output)) = (
                                        terminal_id,
                                        output.and_then(|value| value["output"].as_str()),
                                    ) {
                                        terminal_io.emit(Event::TerminalOutput {
                                            id,
                                            output: output.to_owned(),
                                        });
                                    }
                                    let _ = responder.respond(response);
                                }
                                Err(error) => {
                                    let _ = responder.respond_with_error(
                                        agent_client_protocol::Error::invalid_params()
                                            .data(error.to_string()),
                                    );
                                }
                            }
                            Ok(())
                        })?;
                        return Ok(());
                    }
                    let permission: RequestPermissionRequest =
                        match serde_json::from_value::<RequestPermissionRequest>(
                            request.params.clone(),
                        ) {
                            Ok(permission) if !permission.options.is_empty() => permission,
                            _ => {
                                request_wire.processed();
                                return responder.respond_with_error(
                                    agent_client_protocol::Error::invalid_params()
                                        .data("Invalid native permission options"),
                                );
                            }
                        };
                    let auto_option = (request.params["toolCall"]["kind"] != "switch_mode")
                        .then(|| {
                            request.params["options"]
                                .as_array()?
                                .iter()
                                .find(|option| option["kind"] == "allow_once")?["optionId"]
                                .as_str()
                                .map(str::to_owned)
                        })
                        .flatten();
                    let options = permission
                        .options
                        .iter()
                        .map(|option| option.option_id.to_string())
                        .collect();
                    let id = request_wire
                        .state
                        .lock()
                        .unwrap()
                        .inbound
                        .iter()
                        .find(|(_, value)| {
                            value["method"] == request.method && value["params"] == request.params
                        })
                        .map(|(_, request)| {
                            format!("{}:{}", request_wire.keeper.id(), request["_orxOffset"])
                        })
                        .expect("keeper recorded the permission request");
                    requests.permissions.lock().unwrap().insert(
                        id.clone(),
                        Permission {
                            responder,
                            options,
                            auto_option,
                        },
                    );
                    if !requests.emit(Event::Permission {
                        id: id.clone(),
                        request: request.params,
                    }) && !crate::keep::handing_off()
                    {
                        if let Some(pending) = requests.permissions.lock().unwrap().remove(&id) {
                            let _ = pending
                                .responder
                                .respond(json!({"outcome": {"outcome": "cancelled"}}));
                        }
                    }
                    request_wire.processed();
                    Ok(())
                },
                agent_client_protocol::on_receive_request!(),
            )
            .connect_with(transport, |connection: ConnectionTo<Agent>| async move {
                let initialized = if let Some(initialized) = saved_initialized {
                    initialized
                } else {
                    let initialized = connection
                        .send_request(super::initialization())
                        .block_task()
                        .await?;
                    if initialized.protocol_version != ProtocolVersion::V1 {
                        return Err(agent_client_protocol::Error::invalid_params()
                            .data("Incompatible ACP protocol: stable v1 is required"));
                    }
                    serde_json::to_value(initialized).expect("ACP response is serializable")
                };
                if let Some(agent) = initialized["agentInfo"]["name"].as_str() {
                    initialized_tools.set_agent(agent);
                }
                if let Some(sender) = initialized_sender.lock().unwrap().take() {
                    let _ = sender.send(Ok((connection.clone(), initialized)));
                }
                connection.incoming_closed().await;
                Ok(())
            });
        tokio::pin!(run);
        let run = std::future::poll_fn(|cx| {
            let mut result = std::task::Poll::Pending;
            closed_sender.send_if_modified(|reason| {
                result = std::future::Future::poll(run.as_mut(), cx);
                if result.is_ready() {
                    *reason = Some(format!("{} closed its connection.", launch.name));
                    true
                } else {
                    false
                }
            });
            result
        });
        tokio::pin!(run);
        let (spare_detached, failure) = tokio::select! {
            stopped = &mut stop_receiver => {
                match stopped.unwrap_or(Stop::Shutdown(false)) {
                    Stop::Shutdown(spare) => {
                        let _ = tokio::time::timeout(std::time::Duration::from_millis(500), &mut run).await;
                        (spare, None)
                    }
                    Stop::Failure(message) => (false, Some(anyhow!(message))),
                }
            }
            result = &mut run => {
                let error = match result {
                    Ok(()) => anyhow!("closed its connection"),
                    Err(error) if agent_client_protocol::is_incoming_transport_closed(&error) => {
                        anyhow!(error).context("closed its connection")
                    }
                    Err(error) => {
                        let mut data = error.data.as_ref();
                        while let Some(Value::Object(fields)) = data {
                            data = fields.get("data").or_else(|| fields.get("error"));
                        }
                        let cause = data.and_then(Value::as_str).unwrap_or(&error.message);
                        let message = format!("connection failed: {cause}");
                        anyhow!(error).context(message)
                    }
                };
                (false, Some(error))
            }
        };
        drop(stop_receiver);
        closed_sender.send_replace(Some(match &failure {
            Some(error) => format!("{} {error}.", launch.name),
            None => format!("{} was stopped.", launch.name),
        }));
        if crate::keep::handing_off() {
            task_wire.keeper.detach();
            task_wire.gate.close();
            task_io.events.lock().unwrap().take();
            return;
        }
        task_io.cancel_permissions();
        task_io.events.lock().unwrap().take();
        if spare_detached && cfg!(unix) {
            task_wire.keeper.signal(crate::keep::Signal::Kill);
            let _ =
                tokio::time::timeout(std::time::Duration::from_secs(5), task_wire.keeper.wait())
                    .await;
        }
        let exit = match task_wire
            .keeper
            .stop(std::time::Duration::from_secs(5))
            .await
        {
            Some(exit) => crate::keep::describe_exit(&exit),
            None => "still running 5 seconds after it was stopped".to_owned(),
        };
        task_wire.gate.close();
        delegated.shutdown().await;
        let message = if let Some(error) = failure {
            let (mut stderr, stderr_read) = match stderr.tail() {
                Ok(bytes) => (String::from_utf8_lossy(&bytes).trim().to_owned(), None),
                Err(error) => (
                    String::new(),
                    Some(format!("could not read {}: {error}", stderr.path.display())),
                ),
            };
            let mut start = stderr.len().saturating_sub(MAX_OUTPUT_TAIL_BYTES);
            while !stderr.is_char_boundary(start) {
                start += 1;
            }
            stderr.drain(..start);
            let excerpt = stderr
                .lines()
                .rev()
                .find(|line| !line.trim().is_empty())
                .unwrap_or("");
            let mut start = excerpt.len().saturating_sub(320);
            while !excerpt.is_char_boundary(start) {
                start += 1;
            }
            let excerpt = &excerpt[start..];
            let detail = if excerpt.is_empty() {
                String::new()
            } else {
                format!(" Agent output: {excerpt}.")
            };
            let record = json!({
                "agent": launch.name,
                "executable": super::executable_path(&launch.executable)
                    .unwrap_or_else(|| launch.executable.clone().into())
                    .to_string_lossy(),
                "arguments": launch.arguments,
                "pid": task_wire.keeper.pid(),
                "error": format!("{error:#}"),
                "exit": exit,
                "stderr": stderr,
                "stderrReadError": stderr_read,
                "discardedStdout": task_wire.discarded.lock().unwrap().trim_end(),
            });
            match crate::local::chat::harness_log("acp").and_then(|mut file| {
                file.write_all(format!("{record}\n").as_bytes())
                    .map_err(Into::into)
            }) {
                Ok(()) => format!(
                    "{} {error}.{detail} See {} for details, then try again.",
                    launch.name,
                    crate::local::chat::harness_log_path("acp").display()
                ),
                Err(log_error) => {
                    eprintln!("orx up: ACP failure diagnostics: {record}");
                    format!(
                        "{} {error}.{detail} Could not save the diagnostics: {log_error}.",
                        launch.name
                    )
                }
            }
        } else {
            format!("{} was stopped.", launch.name)
        };
        drop(stderr);
        let _ = closed_sender.send(Some(message.clone()));
        if let Some(sender) = ready_sender.lock().unwrap().take() {
            let _ = sender.send(Err(message));
        }
    });
    let initialized =
        tokio::time::timeout(crate::config::paced(INITIALIZATION_BOUND), ready_receiver).await;
    match initialized {
        Ok(Ok(Ok((connection, initialized)))) => {
            wire.owner.lock().unwrap()["state"]["initialized"] = initialized.clone();
            wire.persist()?;
            return Ok(Arc::new(Client {
                alphaxiv_signed_in,
                skills,
                launch: definition.clone(),
                configuration_lock: tokio::sync::Mutex::new(()),
                connection,
                initialized,
                io,
                stop: Mutex::new(Some(stop_sender)),
                closed: closed_receiver,
                idle_since: Mutex::new(Some(Instant::now())),
                delegated: client_tools,
                wire,
            }));
        }
        Ok(Ok(Err(message))) => bail!("{message}"),
        Err(_) => {
            let _ = stop_sender.send(Stop::Failure(format!(
                "did not initialize within {} seconds",
                INITIALIZATION_BOUND.as_secs()
            )));
        }
        Ok(Err(_)) => drop(stop_sender),
    }
    bail!("{}", closed_reason(closed_receiver).await?)
}
