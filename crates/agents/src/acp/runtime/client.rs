use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use agent_client_protocol::{Agent, ConnectionTo, Responder, UntypedMessage};
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot};

use super::Definition;
use crate::api::{NativeConfiguration, SessionEvents};
use system::error::{anyhow, bail, Result};

pub enum Event {
    Checkpoint,
    Update(Value),
    TerminalOutput { id: String, output: String },
    Permission { id: String, request: Value },
}

pub(super) struct Permission {
    pub(super) responder: Responder,
    pub(super) options: Vec<String>,
    pub(super) auto_option: Option<String>,
}

#[derive(Default)]
pub(super) struct SessionIo {
    pub(super) native_id: Mutex<Option<String>>,
    pub(super) events: Mutex<Option<mpsc::UnboundedSender<Event>>>,
    pub(super) replay: Mutex<Option<Vec<Event>>>,
    pub(super) permissions: Mutex<HashMap<String, Permission>>,
    pub(super) one_shot: std::sync::atomic::AtomicBool,
}

impl SessionIo {
    pub(super) fn owns(&self, params: &Value) -> bool {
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

    pub(super) fn cancel_permissions(&self) {
        for (_, pending) in self.permissions.lock().unwrap().drain() {
            let _ = pending
                .responder
                .respond(json!({"outcome": {"outcome": "cancelled"}}));
        }
    }
}

pub struct Client {
    pub(super) alphaxiv_signed_in: bool,
    pub(super) skills: Option<u64>,
    pub(super) launch: Definition,
    pub(super) configuration_lock: tokio::sync::Mutex<()>,
    pub connection: ConnectionTo<Agent>,
    pub initialized: Value,
    pub(super) io: Arc<SessionIo>,
    pub(super) stop: Mutex<Option<oneshot::Sender<Stop>>>,
    pub(super) closed: tokio::sync::watch::Receiver<Option<String>>,
    pub(super) idle_since: Mutex<Option<Instant>>,
    pub(super) delegated: Arc<super::delegated::Delegated>,
    pub wire: Arc<super::wire::Wire>,
}

fn exited(method: &str) -> agent_client_protocol::Error {
    let mut error = agent_client_protocol::Error::internal_error();
    error.message = format!("ACP agent exited while handling {method}");
    error.data(json!({"reason": agent_client_protocol::INCOMING_TRANSPORT_CLOSED_REASON, "method": method}))
}

pub enum Stop {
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

    pub async fn configure(
        &self,
        events: &dyn SessionEvents,
        option_id: &str,
        value: &str,
    ) -> Result<()> {
        let _lock = self.configuration_lock.lock().await;
        let _activity = ConfigurationActivity {
            client: self,
            was_idle: self.idle_since.lock().unwrap().take().is_some(),
        };
        let configuration = events
            .native_configuration()?
            .ok_or_else(|| anyhow!("ACP session no longer exists"))?;
        let native_id = self
            .native_id()
            .ok_or_else(|| anyhow!("Start the conversation before changing agent options"))?;
        if let Some(options) = configuration["configOptions"].as_array() {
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
            events.configure_natively(
                NativeConfiguration::Update(
                    &json!({"sessionUpdate": "config_option_update", "configOptions": response["configOptions"]}),
                ),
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
            if !configuration[section][available]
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
            events.configure_natively(NativeConfiguration::Set {
                path: &format!("$.{section}.{current}"),
                value: &json!(value),
            })?;
        }
        Ok(())
    }

    pub async fn apply_saved_configuration(
        &self,
        events: &dyn SessionEvents,
        saved: &Value,
    ) -> Result<()> {
        if let Some(options) = saved["configOptions"].as_array() {
            for option in options {
                let (Some(id), Some(value)) =
                    (option["id"].as_str(), option["currentValue"].as_str())
                else {
                    continue;
                };
                let current = events.native_configuration()?.unwrap_or_default();
                let available = current["configOptions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|option| option["id"].as_str() == Some(id));
                if let Some(option) = available {
                    if option["currentValue"].as_str() != Some(value)
                        && select_has_value(option, value)
                    {
                        self.configure(events, id, value).await?;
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
                let configuration = events.native_configuration()?.unwrap_or_default();
                if !configuration["configOptions"].is_array()
                    && configuration[section][current].as_str() != Some(value)
                    && configuration[section][available]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|option| option[key].as_str() == Some(value))
                {
                    self.configure(events, id, value).await?;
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
    pub fn running_a_command(&self) -> bool {
        self.delegated.running_a_terminal()
            || system::process::runs_a_detached_command(self.wire.keeper.pid())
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
        if remote::keep::handing_off() {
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

    pub async fn connection_error(&self) -> system::error::Error {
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

    pub async fn end(&self, stop: Stop) -> String {
        if remote::keep::handing_off() {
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

pub(super) async fn closed_reason(
    mut closed: tokio::sync::watch::Receiver<Option<String>>,
) -> Result<String> {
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
        if !remote::keep::handing_off() {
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
