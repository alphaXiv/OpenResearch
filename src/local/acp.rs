use serde::{Deserialize, Serialize};

use crate::error::{bail, Result};

mod delegated;
pub mod host;
pub(crate) mod wire;

fn initialization() -> agent_client_protocol::schema::v1::InitializeRequest {
    use agent_client_protocol::schema::{
        v1::{ClientCapabilities, FileSystemCapabilities, InitializeRequest},
        ProtocolVersion,
    };
    InitializeRequest::new(ProtocolVersion::V1).client_capabilities(
        ClientCapabilities::new()
            .fs(FileSystemCapabilities::new()
                .read_text_file(true)
                .write_text_file(true))
            .terminal(true),
    )
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Definition {
    pub id: String,
    pub name: String,
    pub executable: String,
    #[serde(default)]
    pub arguments: Vec<String>,
    /// Fields from a newer orx, kept across this version's saves.
    #[serde(flatten)]
    pub unknown: serde_json::Map<String, serde_json::Value>,
}

impl Definition {
    pub fn validate(&self) -> Result<()> {
        let Some(id) = self.id.strip_prefix("acp:") else {
            bail!("ACP agent IDs must start with acp:");
        };
        uuid::Uuid::parse_str(id)?;
        self.validate_launch()
    }

    /// The launch alone, which built-in harnesses running over ACP share with
    /// user definitions while keeping their own harness IDs.
    pub fn validate_launch(&self) -> Result<()> {
        if self.name.trim().is_empty() || self.name.contains('\0') {
            bail!("Enter a name for the ACP agent");
        }
        if self.executable.trim().is_empty() || self.executable.contains('\0') {
            bail!("Enter an executable command or absolute path");
        }
        let path = std::path::Path::new(&self.executable);
        if !path.is_absolute() && path.components().count() != 1 {
            bail!("Use an executable on PATH or an absolute path");
        }
        if self
            .arguments
            .iter()
            .any(|argument| argument.contains('\0'))
        {
            bail!("Arguments cannot contain null characters");
        }
        Ok(())
    }
}

pub fn definitions() -> Vec<Definition> {
    crate::telemetry::load_settings()
        .map(|settings| settings.acp_harnesses)
        .unwrap_or_default()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preset {
    #[serde(flatten)]
    pub launch: Definition,
    pub setup_url: &'static str,
    pub needs_connection_adapter: bool,
}

struct Builtin {
    /// Stored with every session that uses the agent, so it never changes.
    id: &'static str,
    /// The label telemetry sends in place of `id`; analytics rows group by it, so it never changes.
    telemetry: &'static str,
    name: &'static str,
    executable: &'static str,
    arguments: &'static [&'static str],
    setup_url: &'static str,
}

/// Each entry needs its logo in `ACP_PRESET_LOGOS` in `ui/src/components/HarnessLogo.tsx`.
const BUILTINS: &[Builtin] = &[
    Builtin {
        id: "acp:dee4a440-fd64-4217-a4a7-1d4c148c0dd1",
        telemetry: "acp:deepseek-harness",
        name: "DeepSeek Harness",
        executable: "dsh",
        arguments: &["--profile", "acp"],
        setup_url: "https://github.com/deepseek-ai/deepseek-harness",
    },
    Builtin {
        id: "acp:a8b48911-e95c-42cb-bc35-bab3aa83e5e2",
        telemetry: "acp:kimi",
        name: "Kimi Code",
        executable: "kimi",
        arguments: &["acp"],
        setup_url: "https://www.kimi.com/code/docs/en/kimi-code-cli/",
    },
    Builtin {
        id: "acp:1dba9897-707b-4cd8-b595-c8c26115f563",
        telemetry: "acp:minimax",
        name: "MiniMax Code",
        executable: "mcode",
        arguments: &["acp"],
        setup_url: "https://github.com/MiniMax-AI/minimax-code",
    },
    Builtin {
        id: "acp:2f1639e0-3f0f-4594-bb5b-a4078c36d5a4",
        telemetry: "acp:zcode",
        name: "ZCode",
        executable: "zcode-acp-server",
        arguments: &[],
        setup_url: "https://github.com/william0wang/zcode-acp#install",
    },
    Builtin {
        id: "acp:467b1900-c3c3-47c1-8b87-09389e1c44b5",
        telemetry: "acp:pi",
        name: "Pi",
        executable: "pi-acp",
        arguments: &[],
        setup_url: "https://github.com/svkozak/pi-acp#install",
    },
    Builtin {
        id: "acp:3d392186-692e-4b90-93b4-bb398f40007a",
        telemetry: "acp:oh-my-pi",
        name: "oh-my-pi",
        executable: "omp",
        arguments: &["acp"],
        setup_url: "https://github.com/can1357/oh-my-pi#install",
    },
    Builtin {
        id: "acp:565e351e-62c7-488f-a58a-914d30cc5776",
        telemetry: "acp:devin",
        name: "Devin CLI",
        executable: "devin",
        arguments: &["acp"],
        setup_url: "https://docs.devin.ai/cli",
    },
    Builtin {
        id: "acp:ac7f713b-b520-40d2-9b56-75deca1574c7",
        telemetry: "acp:grok",
        name: "Grok Build",
        executable: "grok",
        arguments: &["agent", "stdio"],
        setup_url: "https://github.com/xai-org/grok-build",
    },
    Builtin {
        id: "acp:c33b22bc-6d2e-44c6-a5d6-117dd6722f7f",
        telemetry: "acp:fx",
        name: "fx",
        executable: "fx",
        arguments: &["acp"],
        setup_url: "https://fx.sh/docs/using-fx/acp",
    },
];

pub(crate) fn telemetry_id(id: &str) -> Option<&'static str> {
    BUILTINS
        .iter()
        .find(|builtin| id == builtin.id || id == builtin.telemetry)
        .map(|builtin| builtin.telemetry)
}

pub fn presets() -> Vec<Preset> {
    BUILTINS
        .iter()
        // fx ships for macOS and Linux only, so Windows has no installer to offer.
        .filter(|builtin| !(cfg!(windows) && builtin.executable == "fx"))
        .map(|builtin| Preset {
            needs_connection_adapter: matches!(builtin.executable, "pi-acp" | "zcode-acp-server"),
            launch: Definition {
                id: builtin.id.into(),
                name: builtin.name.into(),
                executable: builtin.executable.into(),
                arguments: builtin
                    .arguments
                    .iter()
                    .map(|argument| (*argument).into())
                    .collect(),
                unknown: Default::default(),
            },
            setup_url: builtin.setup_url,
        })
        .collect()
}

/// Registration stays independent of executable discovery so chat dispatch never walks PATH.
pub fn registered_definitions() -> Vec<Definition> {
    let mut saved = definitions();
    saved.extend(presets().into_iter().map(|preset| preset.launch));
    saved
}

/// The registered launches minus presets a saved agent already launches.
pub(super) fn catalog_definitions() -> Vec<Definition> {
    let mut saved = definitions();
    let presets: Vec<Definition> = presets()
        .into_iter()
        .map(|preset| preset.launch)
        .filter(|launch| !saved.iter().any(|saved| same_launch(saved, launch)))
        .collect();
    saved.extend(presets);
    saved
}

pub fn same_launch(a: &Definition, b: &Definition) -> bool {
    let executable = |definition: &Definition| {
        executable_path(&definition.executable)
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_else(|| definition.executable.clone())
    };
    a.arguments == b.arguments && executable(a) == executable(b)
}

pub fn executable_path(executable: &str) -> Option<std::path::PathBuf> {
    let own = user_executable_path(executable);
    if std::path::Path::new(executable).is_absolute() {
        return own;
    }
    crate::local::harness::managed::preferred(executable, own)
}

pub(crate) fn user_executable_path(executable: &str) -> Option<std::path::PathBuf> {
    let path = std::path::Path::new(executable);
    if path.is_absolute() {
        return path.is_file().then(|| path.to_path_buf());
    }
    let own = crate::config::home_dir().into_iter().flat_map(|home| {
        [
            ".grok/bin",
            ".devin/bin",
            ".minimax-code/bin",
            ".zcode/runtime/bin",
        ]
        .map(|directory| home.join(directory))
    });
    crate::local::shell_env::installs(executable, own)
        .into_iter()
        .next()
}

pub fn save(definition: Definition, create: bool) -> Result<()> {
    definition.validate()?;
    if presets()
        .iter()
        .any(|preset| preset.launch.id == definition.id)
    {
        bail!("Built-in coding agents cannot be edited; add a custom configuration instead");
    }
    let mut found = false;
    crate::telemetry::mutate_settings(|settings| {
        if let Some(saved) = settings
            .acp_harnesses
            .iter_mut()
            .find(|saved| saved.id == definition.id)
        {
            found = true;
            if !create {
                let unknown = std::mem::take(&mut saved.unknown);
                *saved = Definition {
                    unknown,
                    ..definition.clone()
                };
            }
        } else if create {
            settings.acp_harnesses.push(definition);
        }
    })?;
    if create && found {
        bail!("An ACP agent with this ID already exists");
    }
    if !create && !found {
        bail!("This ACP agent no longer exists");
    }
    Ok(())
}

pub fn remove(id: &str) -> Result<()> {
    crate::telemetry::mutate_settings(|settings| {
        settings.acp_harnesses.retain(|saved| saved.id != id)
    })?;
    Ok(())
}

pub async fn test_connection(definition: &Definition) -> Result<serde_json::Value> {
    definition.validate()?;
    let cwd = std::env::current_dir().map_err(|error| {
        crate::error::anyhow!(
            "Could not read the working directory for {}: {error}",
            definition.name
        )
    })?;
    let client = host::spawn_here(definition, &cwd, &definition.id).await?;
    let result = serde_json::json!({
        "status": "connected",
        "agentInfo": client.initialized["agentInfo"],
        "capabilities": client.initialized["agentCapabilities"],
    });
    client.shutdown().await;
    Ok(result)
}

/// A private temporary working directory, removed on drop.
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
            crate::error::anyhow!(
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

pub async fn discover_models(definition: &Definition) -> Result<serde_json::Value> {
    let id = format!("acp-catalog-{}", uuid::Uuid::new_v4());
    let directory = Directory::create(&id)?;
    let models = async {
        let cwd = &directory.0;
        let client = host::spawn_here(definition, cwd, &id).await?;
        let response = tokio::time::timeout(
            std::time::Duration::from_secs(20),
            client.request(
                "session/new",
                agent_client_protocol::schema::v1::NewSessionRequest::new(cwd),
            ),
        )
        .await;
        // Discovery never sets session ownership, so delegated tools and approvals are rejected.
        client.shutdown().await;
        response.map_err(|_| crate::error::anyhow!("Loading the agent's models timed out"))?
    }
    .await;
    directory.remove().await;
    models
}

/// A one-shot's client, and a receiver that closes when its task has cleaned up.
type RunningOneShot = (
    std::sync::Weak<host::Client>,
    tokio::sync::oneshot::Receiver<()>,
);

static RUNNING_ONE_SHOTS: std::sync::Mutex<Vec<RunningOneShot>> = std::sync::Mutex::new(Vec::new());

// Parallel tests each run their own runtime on their own thread and call `Host::shutdown`;
// a registry per thread keeps one test from stopping another test's one-shots.

fn running_one_shots<R>(update: impl FnOnce(&mut Vec<RunningOneShot>) -> R) -> R {
    {
        update(&mut RUNNING_ONE_SHOTS.lock().unwrap())
    }
}

/// Stops the one-shots still answering or cleaning up, and waits for their cleanup, so
/// that their children and directories do not outlive `orx up`.
pub(crate) async fn stop_one_shots() {
    for (client, finished) in running_one_shots(std::mem::take) {
        if let Some(client) = client.upgrade() {
            client.shutdown().await;
        }
        // Once the child is gone the cleanup only removes the directory; `Directory`'s
        // drop makes the last attempt if this bound passes.
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), finished).await;
    }
}

/// [`crate::local::harness::Harness::one_shot`] on a throwaway child in a private
/// directory, with no MCP servers, delegated tools or approvals.
pub async fn one_shot(
    definition: &Definition,
    request: crate::local::harness::OneShot<'_>,
) -> Result<String> {
    let (answer, _cleanup) = spawn_one_shot(definition, request);
    answer.await.unwrap_or_else(|_| {
        Err(crate::error::anyhow!(
            "{} stopped before answering",
            definition.name
        ))
    })
}

/// Runs [`one_shot`] in a task that answers as soon as it can, then cleans up: deletes
/// the session, stops the child and removes its directory. The task ends after cleanup.
fn spawn_one_shot(
    definition: &Definition,
    request: crate::local::harness::OneShot<'_>,
) -> (
    tokio::sync::oneshot::Receiver<Result<String>>,
    tokio::task::JoinHandle<()>,
) {
    use crate::error::anyhow;
    let definition = definition.clone();
    // ACP has no system prompt field, so the system text leads the message.
    let text = format!("{}\n\n{}", request.system, request.prompt);
    let model = request.model.map(str::to_owned);
    let timeout = request.timeout;
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let cleanup = tokio::spawn(async move {
        // Dropped when the task ends, which tells `stop_one_shots` the cleanup is over.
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
            let spawn = host::spawn_here(&definition, &directory.0, &id);
            tokio::pin!(spawn);
            tokio::select! {
                spawned = &mut spawn => spawned,
                _ = tokio::time::sleep_until(deadline) => {
                    if let Some(sender) = reply.take() {
                        let _ = sender.send(Err(timed_out()));
                    }
                    // A failed spawn returns after its child has exited.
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
                        // The caller gave up, so nobody reads the answer.
                        _ = sender.closed() => None,
                    };
                    if answer.is_none() {
                        // The agent may still be working on the abandoned prompt.
                        client.cancel();
                    }
                    let _ = sender.send(answer.unwrap_or_else(|| Err(timed_out())));
                }
                if let Some(session_id) = client.native_id().filter(|_| {
                    client.initialized["agentCapabilities"]["sessionCapabilities"]["delete"]
                        .is_object()
                }) {
                    // Best effort, bounded by `Client::request`: a failure only leaves the
                    // session in the agent's own history.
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
    client: &host::Client,
    cwd: &std::path::Path,
    name: &str,
    text: String,
    model: Option<&str>,
) -> Result<String> {
    use crate::error::anyhow;
    use agent_client_protocol::schema::v1::{
        ContentBlock, NewSessionRequest, PromptRequest, TextContent,
    };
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
        .filter(|model| crate::local::harness::concrete_model(model))
        .map(str::to_owned)
        .or_else(|| {
            crate::local::harness::resolve_models(
                "",
                &mut crate::local::harness::acp::advertised_models(&session),
                crate::local::harness::acp::current_model(&session),
            )
        });
    if has_model_selection {
        let model = model
            .ok_or_else(|| anyhow!("{name} advertised model selection without a usable model"))?;
        select_model(client, &session, native_id, name, &model).await?;
    }
    // pi-acp announces its startup banner in this `_meta` and also sends it as a message
    // chunk right after `session/new`, which can arrive once the turn has begun.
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
    client: &host::Client,
    session: &serde_json::Value,
    native_id: &str,
    name: &str,
    model: &str,
) -> Result<()> {
    use serde_json::json;
    let (method, params) = if let Some(options) = session["configOptions"].as_array() {
        let Some(option) = options
            .iter()
            .find(|option| option["category"] == "model" && host::select_has_value(option, model))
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
    client
        .request(method, params)
        .await
        .map_err(|error| crate::error::anyhow!("{name} could not select model {model}: {error}"))?;
    Ok(())
}

/// Adds a message chunk to `answer`, except a first chunk that equals the announced `startup` text.
fn one_shot_event(
    client: &host::Client,
    event: host::Event,
    startup: &mut Option<&str>,
    answer: &mut String,
) {
    match event {
        host::Event::Update(update) => {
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
        host::Event::Permission { id, request } => {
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
        host::Event::TerminalOutput { .. } | host::Event::Checkpoint => {}
    }
}

pub(crate) fn alphaxiv_mcp_servers(
) -> crate::error::Result<Vec<agent_client_protocol::schema::v1::McpServer>> {
    use agent_client_protocol::schema::v1::{McpServer, McpServerStdio};
    Ok(vec![McpServer::Stdio(
        McpServerStdio::new("alphaxiv", crate::paths::spawnable_exe()?)
            .args(vec!["alphaxiv-mcp".to_owned()]),
    )])
}
