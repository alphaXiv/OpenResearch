use serde::Serialize;

use super::client::{select_has_value, Client};
use super::launch::spawn_here;
use super::session::{advertised_models, current_model, Event};
use crate::process::native::Definition;
use agents_shared::accounts::installs::Copies;
use system::error::{bail, Result};

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum TestStatus {
    Connected,
}

pub enum AgentInfo {}

impl schemars::JsonSchema for AgentInfo {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "AcpAgentInfo".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "object",
            "properties": {
                "name": { "type": "string" },
                "title": { "type": ["string", "null"] },
                "version": { "type": "string" },
            },
        })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TestResult {
    pub status: TestStatus,
    #[schemars(with = "Option<AgentInfo>")]
    pub agent_info: serde_json::Value,
    #[schemars(with = "Option<serde_json::Map<String, serde_json::Value>>")]
    pub capabilities: serde_json::Value,
    #[schemars(with = "Option<String>", regex(pattern = "^acp:"))]
    pub harness_id: Option<String>,
}

pub async fn test_connection(definition: &Definition, copies: Copies) -> Result<TestResult> {
    definition.validate()?;
    let cwd = std::env::current_dir().map_err(|error| {
        system::error::anyhow!(
            "Could not read the working directory for {}: {error}",
            definition.name
        )
    })?;
    let client = spawn_here(definition, &cwd, &definition.id, copies).await?;
    let result = TestResult {
        status: TestStatus::Connected,
        agent_info: client.initialized["agentInfo"].clone(),
        capabilities: client.initialized["agentCapabilities"].clone(),
        harness_id: None,
    };
    client.shutdown().await;
    Ok(result)
}

struct Directory(std::path::PathBuf);

impl Directory {
    fn create(id: &str) -> Result<Self> {
        let cwd = std::env::temp_dir().join(id);
        #[cfg(unix)]
        let created = {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new().mode(0o700).create(&cwd)
        };
        #[cfg(not(unix))]
        let created = std::fs::create_dir(&cwd);
        created.map_err(|error| {
            system::error::anyhow!(
                "Could not create a working directory at {}: {error}",
                cwd.display()
            )
        })?;
        Ok(Self(cwd))
    }

    /// Removes the directory once its child has exited. Windows can hold the
    /// child's working directory for a moment after the exit, so this retries for
    /// about three seconds.
    async fn remove(self) {
        let mut delay = std::time::Duration::from_millis(100);
        for _ in 0..5 {
            if std::fs::remove_dir_all(&self.0).is_ok() || !self.0.exists() {
                return;
            }
            tokio::time::sleep(delay).await;
            delay *= 2;
        }
        if let Err(error) = std::fs::remove_dir_all(&self.0) {
            if self.0.exists() {
                eprintln!(
                    "orx up: could not remove the agent's directory {}: {error}",
                    self.0.display()
                );
            }
        }
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub async fn discover_models(definition: &Definition, copies: Copies) -> Result<serde_json::Value> {
    let id = format!("acp-catalog-{}", uuid::Uuid::new_v4());
    let directory = Directory::create(&id)?;
    let models = async {
        let cwd = &directory.0;
        let client = spawn_here(definition, cwd, &id, copies).await?;
        let response = tokio::time::timeout(
            std::time::Duration::from_secs(20),
            client.request(
                "session/new",
                agent_client_protocol::schema::v1::NewSessionRequest::new(cwd),
            ),
        )
        .await;
        client.shutdown().await;
        response.map_err(|_| system::error::anyhow!("Loading the agent's models timed out"))?
    }
    .await;
    directory.remove().await;
    models
}

type RunningOneShot = (std::sync::Weak<Client>, tokio::sync::oneshot::Receiver<()>);

static RUNNING_ONE_SHOTS: std::sync::Mutex<Vec<RunningOneShot>> = std::sync::Mutex::new(Vec::new());

fn running_one_shots<R>(update: impl FnOnce(&mut Vec<RunningOneShot>) -> R) -> R {
    {
        update(&mut RUNNING_ONE_SHOTS.lock().unwrap())
    }
}

pub async fn stop_one_shots() {
    for (client, finished) in running_one_shots(std::mem::take) {
        if let Some(client) = client.upgrade() {
            client.shutdown().await;
        }
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), finished).await;
    }
}

pub async fn one_shot(
    definition: &Definition,
    request: agents_contract::OneShot<'_>,
    tools: bool,
    copies: Copies,
) -> Result<agents_contract::OneShotReply> {
    if !tools {
        bail!("{} cannot run a request without tools", definition.name);
    }
    let (answer, _cleanup) = spawn_one_shot(definition, request, copies);
    let text = answer.await.unwrap_or_else(|_| {
        Err(system::error::anyhow!(
            "{} stopped before answering",
            definition.name
        ))
    })?;
    Ok(agents_contract::OneShotReply { text, usage: None })
}

fn spawn_one_shot(
    definition: &Definition,
    request: agents_contract::OneShot<'_>,
    copies: Copies,
) -> (
    tokio::sync::oneshot::Receiver<Result<String>>,
    tokio::task::JoinHandle<()>,
) {
    use system::error::anyhow;
    let definition = definition.clone();
    let text = format!("{}\n\n{}", request.system, request.prompt);
    let model = request.model.map(str::to_owned);
    let timeout = request.timeout;
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let cleanup = tokio::spawn(async move {
        let (_cleaning, finished) = tokio::sync::oneshot::channel::<()>();
        let name = &definition.name;
        let timed_out = || anyhow!("{name} did not answer within {}s", timeout.as_secs());
        let deadline = tokio::time::Instant::now() + timeout;
        let id = format!("acp-oneshot-{}", uuid::Uuid::new_v4());
        let directory = match Directory::create(&id) {
            Ok(directory) => directory,
            Err(error) => {
                let _ = sender.send(Err(error));
                return;
            }
        };
        let mut reply = Some(sender);
        let spawned = {
            let spawn = spawn_here(&definition, &directory.0, &id, copies);
            tokio::pin!(spawn);
            tokio::select! {
                spawned = &mut spawn => spawned,
                _ = tokio::time::sleep_until(deadline) => {
                    if let Some(sender) = reply.take() {
                        let _ = sender.send(Err(timed_out()));
                    }
                    spawn.await
                }
            }
        };
        match spawned {
            Err(error) => {
                if let Some(sender) = reply.take() {
                    let _ = sender.send(Err(anyhow!("{name} could not start: {error}")));
                }
            }
            Ok(client) => {
                running_one_shots(|running| {
                    running.retain(|(client, _)| client.strong_count() > 0);
                    running.push((std::sync::Arc::downgrade(&client), finished));
                });
                if let Some(mut sender) = reply.take() {
                    client.mark_one_shot();
                    let answer = tokio::select! {
                        answer = tokio::time::timeout_at(
                            deadline,
                            prompt_once(&client, &directory.0, name, text, model.as_deref()),
                        ) => answer.ok(),
                        _ = sender.closed() => None,
                    };
                    if answer.is_none() {
                        client.cancel();
                    }
                    let _ = sender.send(answer.unwrap_or_else(|| Err(timed_out())));
                }
                if let Some(session_id) = client.native_id().filter(|_| {
                    client.initialized["agentCapabilities"]["sessionCapabilities"]["delete"]
                        .is_object()
                }) {
                    if let Err(error) = client
                        .request(
                            "session/delete",
                            serde_json::json!({"sessionId": session_id}),
                        )
                        .await
                    {
                        eprintln!("orx up: {name} kept one-shot session {session_id}; session/delete failed: {error}");
                    }
                }
                client.shutdown().await;
            }
        }
        directory.remove().await;
    });
    (receiver, cleanup)
}

async fn prompt_once(
    client: &Client,
    cwd: &std::path::Path,
    name: &str,
    text: String,
    model: Option<&str>,
) -> Result<String> {
    use agent_client_protocol::schema::v1::{
        ContentBlock, NewSessionRequest, PromptRequest, TextContent,
    };
    use system::error::anyhow;
    let session = client
        .request("session/new", NewSessionRequest::new(cwd))
        .await
        .map_err(|error| anyhow!("{name} could not start a session: {error}"))?;
    let native_id = session["sessionId"]
        .as_str()
        .ok_or_else(|| anyhow!("{name} did not return a session ID"))?;
    client.set_native_id(native_id)?;
    let has_model_selection = session["models"].is_object()
        || session["configOptions"]
            .as_array()
            .is_some_and(|options| options.iter().any(|option| option["category"] == "model"));
    let model = model
        .filter(|model| agents_shared::models::selection::concrete_model(model))
        .map(str::to_owned)
        .or_else(|| {
            agents_shared::models::selection::resolve_models(
                &agents_contract::AgentCaps::default(),
                &mut advertised_models(&session),
                current_model(&session),
            )
        });
    if has_model_selection {
        let model = model
            .ok_or_else(|| anyhow!("{name} advertised model selection without a usable model"))?;
        select_model(client, &session, native_id, name, &model).await?;
    }
    let mut startup = session["_meta"]["piAcp"]["startupInfo"].as_str();
    let mut events = client.begin_turn();
    let response = client.request(
        "session/prompt",
        PromptRequest::new(
            native_id.to_owned(),
            vec![ContentBlock::Text(TextContent::new(text))],
        ),
    );
    tokio::pin!(response);
    let mut answer = String::new();
    let result = loop {
        tokio::select! {
            biased;
            result = &mut response => break result.map_err(|error| {
                let exited = error
                    .downcast_ref::<agent_client_protocol::Error>()
                    .is_some_and(agent_client_protocol::is_incoming_transport_closed);
                if exited {
                    error
                } else {
                    anyhow!("{name} could not answer: {error}")
                }
            })?,
            event = events.recv() => {
                let Some(event) = event else {
                    return Err(client.connection_error().await);
                };
                one_shot_event(client, event, &mut startup, &mut answer);
            }
        }
    };
    while let Ok(event) = events.try_recv() {
        one_shot_event(client, event, &mut startup, &mut answer);
    }
    match result["stopReason"].as_str() {
        Some("end_turn") => {}
        reason => bail!(
            "{name} stopped without answering ({})",
            reason.unwrap_or("no stop reason")
        ),
    }
    if answer.trim().is_empty() {
        bail!("{name} returned no reply");
    }
    Ok(answer)
}

async fn select_model(
    client: &Client,
    session: &serde_json::Value,
    native_id: &str,
    name: &str,
    model: &str,
) -> Result<()> {
    use serde_json::json;
    let (method, params) = if let Some(options) = session["configOptions"].as_array() {
        let Some(option) = options
            .iter()
            .find(|option| option["category"] == "model" && select_has_value(option, model))
        else {
            bail!("{name} does not offer model {model}. Re-check it in Settings → Agents.");
        };
        if option["currentValue"].as_str() == Some(model) {
            return Ok(());
        }
        (
            "session/set_config_option",
            json!({"sessionId": native_id, "configId": option["id"], "value": model}),
        )
    } else {
        let models = &session["models"];
        let advertised = models["availableModels"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|option| option["modelId"].as_str() == Some(model));
        if models["currentModelId"].as_str() == Some(model) {
            return Ok(());
        }
        if !advertised {
            bail!("{name} does not offer model {model}. Re-check it in Settings → Agents.");
        }
        (
            "session/set_model",
            json!({"sessionId": native_id, "modelId": model}),
        )
    };
    client.request(method, params).await.map_err(|error| {
        system::error::anyhow!("{name} could not select model {model}: {error}")
    })?;
    Ok(())
}

fn one_shot_event(client: &Client, event: Event, startup: &mut Option<&str>, answer: &mut String) {
    match event {
        Event::Update(update) => {
            if update["sessionUpdate"] == "agent_message_chunk"
                && update["content"]["type"] == "text"
            {
                if let Some(text) = update["content"]["text"].as_str() {
                    if startup.take() != Some(text) {
                        answer.push_str(text);
                    }
                }
            }
        }
        Event::Permission { id, request } => {
            let reject = request["options"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|option| {
                    option["kind"]
                        .as_str()
                        .is_some_and(|kind| kind.starts_with("reject"))
                })
                .and_then(|option| option["optionId"].as_str());
            if reject.is_none_or(|option| client.answer(&id, option).is_err()) {
                client.cancel_permissions();
            }
        }
        Event::TerminalOutput { .. } | Event::Checkpoint => {}
    }
}
