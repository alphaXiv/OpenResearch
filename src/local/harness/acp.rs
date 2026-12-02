use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use agent_client_protocol::schema::v1::{
    ContentBlock, EnvVariable, McpServer, McpServerStdio, NewSessionRequest, PromptRequest,
    TextContent,
};
use async_trait::async_trait;
use futures::future::BoxFuture;
use futures::stream::FuturesUnordered;
use futures::StreamExt;
use serde_json::{json, Value};

use super::options::OptionChoice;
use super::{
    next_steer, Harness, HarnessInfo, HarnessOptions, ResumeAction, SteerMessage, TurnFailure,
    TurnOutcome, TurnResult,
};
use crate::error::{anyhow, Result};
use crate::local::acp::{
    host::{Client, Event, Stop},
    Definition,
};
use crate::local::chat::{
    DeliveryState, NativePermissionChoice, PromptAnswer, ResumeCtx, TurnCtx, WirePart, WirePrompt,
};
use crate::store::{Store, TokenUsage};

mod auth;

pub(crate) const SESSION_SKILLS_DIR: &str = ".agents/skills";

static DISCOVERY_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

pub fn approval_options() -> HarnessOptions {
    HarnessOptions {
        permission_modes: vec![
            OptionChoice::described("ask", "Ask", "Ask before actions that need approval"),
            OptionChoice::described(
                "auto-approve",
                "Full access",
                "Approve each request without asking, except ones that can only be allowed permanently",
            ),
        ],
        default_permission_mode: Some("ask"),
        ..HarnessOptions::none()
    }
}

pub struct Acp(pub Definition);

impl Acp {
    fn detection(&self) -> HarnessInfo {
        let mut info = HarnessInfo::new(self.id(), self.name());
        info.bin_path = crate::local::acp::executable_path(&self.0.executable)
            .map(|path| path.to_string_lossy().into_owned());
        info.installed = info.bin_path.is_some();
        info.managed = info
            .bin_path
            .as_deref()
            .is_some_and(|bin| super::managed::version_of(std::path::Path::new(bin)).is_some());
        if let Some(preset) = crate::local::acp::presets().into_iter().find(|preset| {
            preset.launch.id == self.0.id
                || (std::path::Path::new(&self.0.executable)
                    .file_name()
                    .is_some_and(|name| name == preset.launch.executable.as_str())
                    && self.0.arguments == preset.launch.arguments)
        }) {
            info.setup_url = Some(preset.setup_url);
            info.needs_connection_adapter = preset.needs_connection_adapter;
            info.logo = Some(preset.launch.executable.clone());
            let native_installed = match preset.launch.executable.as_str() {
                "pi-acp" => crate::local::acp::executable_path("pi").is_some(),
                "zcode-acp-server" => {
                    crate::local::acp::executable_path("zcode").is_some()
                        || crate::config::home_dir()
                            .is_some_and(|home| home.join("Applications/ZCode.app").is_dir())
                        || std::path::Path::new("/Applications/ZCode.app").is_dir()
                        || crate::config::data_local_dir()
                            .is_some_and(|home| home.join("Programs/ZCode/ZCode.exe").is_file())
                }
                _ => false,
            };
            info.adapter_missing = !info.installed && native_installed;
            info.installed |= native_installed;
        }
        info
    }
}

#[async_trait]
impl Harness for Acp {
    fn id(&self) -> &str {
        &self.0.id
    }
    fn name(&self) -> &str {
        &self.0.name
    }
    fn supports_chat(&self) -> bool {
        true
    }

    fn options(&self) -> HarnessOptions {
        approval_options()
    }

    fn session_skills_dir(&self) -> Option<&'static str> {
        Some(SESSION_SKILLS_DIR)
    }

    async fn detect_snapshot(&self) -> Option<HarnessInfo> {
        Some(self.detection())
    }

    async fn detect(&self) -> Option<HarnessInfo> {
        super::managed::select(&self.0.id).await;
        let mut info = self.detection();
        if info.adapter_missing {
            auth::detect(&self.0, &mut info).await;
            return Some(info);
        }
        if !info.installed && info.setup_url.is_some() {
            return Some(info);
        }
        let _discovery = DISCOVERY_SLOTS.acquire().await.ok()?;
        match crate::local::acp::test_connection(&self.0).await {
            Ok(connection) => {
                info.installed = true;
                info.agent_ready = true;
                info.version = info
                    .bin_path
                    .as_deref()
                    .and_then(|bin| super::managed::version_of(std::path::Path::new(bin)))
                    .map(|version| version.to_string())
                    .or_else(|| {
                        connection["agentInfo"]["version"]
                            .as_str()
                            .map(str::to_owned)
                    });
                auth::detect(&self.0, &mut info).await;
                match crate::local::acp::discover_models(&self.0).await {
                    Ok(configuration) => {
                        info.configured_model = current_model(&configuration).map(str::to_owned);
                        let models = advertised_models(&configuration);
                        if !models.is_empty() {
                            info.models = models;
                        }
                    }
                    Err(error) => {
                        if info.agent_ready {
                            info.agent_note = Some(format!("Could not load agent models: {error}"));
                        }
                    }
                }
            }
            Err(error) => info.agent_note = Some(error.to_string()),
        }
        Some(info)
    }

    fn supports_resume(&self) -> bool {
        true
    }

    async fn adopt(
        &self,
        chat: &Arc<crate::local::chat::ChatHost>,
        adoption: super::Adoption,
    ) -> Result<()> {
        chat.acp.adopt(adoption).await
    }

    async fn run_turn(&self, ctx: &mut TurnCtx) -> TurnResult {
        match run_turn(ctx, &self.0).await {
            Ok(()) => Ok(TurnOutcome::Completed),
            Err(error) => {
                ctx.host.acp.stop(&ctx.session_id).await;
                Err(TurnFailure::adapter(error, ctx.delivery_state()))
            }
        }
    }

    async fn resume_from_prompt(
        &self,
        ctx: &ResumeCtx,
        prompt: &WirePrompt,
        answer: &PromptAnswer,
    ) -> Result<ResumeAction> {
        let id = prompt
            .native_id
            .as_deref()
            .ok_or_else(|| anyhow!("This approval is no longer pending"))?;
        let [selected] = answer.answers.as_slice() else {
            return Err(anyhow!("Select an agent permission option"));
        };
        ctx.host.acp.answer(&ctx.session_id, id, selected).await?;
        Ok(ResumeAction::Handled { plan_mode: None })
    }

    async fn run_one_shot(&self, request: super::OneShot<'_>) -> Result<String> {
        crate::local::acp::one_shot(&self.0, request).await
    }
}

pub(crate) fn current_model(configuration: &Value) -> Option<&str> {
    configuration["configOptions"]
        .as_array()
        .and_then(|options| options.iter().find(|o| o["category"] == "model"))
        .and_then(|o| o["currentValue"].as_str())
        .or_else(|| configuration["models"]["currentModelId"].as_str())
        .filter(|id| crate::local::harness::concrete_model(id))
}

pub(crate) fn advertised_models(configuration: &Value) -> Vec<super::ModelInfo> {
    fn choices(options: &Value, models: &mut Vec<super::ModelInfo>, current: Option<&str>) {
        for option in options.as_array().into_iter().flatten() {
            if option["options"].is_array() {
                choices(&option["options"], models, current);
            } else if let (Some(id), Some(name)) =
                (option["value"].as_str(), option["name"].as_str())
            {
                if !crate::local::harness::concrete_model(id) {
                    continue;
                }
                let normalized = |name: &str| {
                    name.chars()
                        .filter(|c| !c.is_whitespace() && *c != '-' && *c != '_')
                        .flat_map(char::to_lowercase)
                        .collect::<String>()
                };
                if let Some(model) = models.iter_mut().find(|model| {
                    normalized(model.display_name.as_deref().unwrap_or(&model.id))
                        == normalized(name)
                }) {
                    if Some(id) == current {
                        model.id = id.to_string();
                    }
                    continue;
                }
                models.push(
                    super::ModelInfo::new(id)
                        .with_label(Some(name), option["description"].as_str()),
                );
            }
        }
    }
    if let Some(options) = configuration["configOptions"].as_array() {
        let mut models = Vec::new();
        for option in options
            .iter()
            .filter(|option| option["category"] == "model" && option["type"] == "select")
        {
            choices(
                &option["options"],
                &mut models,
                current_model(configuration),
            );
        }
        return models;
    }
    configuration["models"]["availableModels"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|model| {
            let id = model["modelId"].as_str()?;
            if !crate::local::harness::concrete_model(id) {
                return None;
            }
            Some(
                super::ModelInfo::new(id)
                    .with_label(model["name"].as_str(), model["description"].as_str()),
            )
        })
        .collect()
}

struct ActiveTurn {
    client: Arc<Client>,
    host: Arc<crate::local::chat::ChatHost>,
    session_id: String,
}
impl Drop for ActiveTurn {
    fn drop(&mut self) {
        if crate::keep::handing_off() {
            return;
        }
        self.client.end_turn();
        let _ = self.host.resolve_stale_prompts(&self.session_id, true);
    }
}

/// orx's MCP server for this chat. Stdio is the one transport every ACP agent
/// must accept.
pub(crate) fn orx_mcp_servers(
    session_id: &str,
    up_port: Option<u16>,
) -> crate::error::Result<Vec<McpServer>> {
    let mut servers = crate::local::acp::alphaxiv_mcp_servers()?;
    let Some(server) =
        up_port.and_then(|port| crate::local::chat::delegation::mcp_server(session_id, port).ok())
    else {
        return Ok(servers);
    };
    let env = server
        .env
        .iter()
        .map(|(name, value)| EnvVariable::new(*name, value.clone()))
        .collect();
    let args = server
        .args
        .iter()
        .map(std::string::ToString::to_string)
        .collect();
    servers.push(McpServer::Stdio(
        McpServerStdio::new("orx", server.command)
            .args(args)
            .env(env),
    ));
    Ok(servers)
}

async fn run_turn(ctx: &mut TurnCtx, definition: &Definition) -> Result<()> {
    if ctx.resume.is_some() {
        let session = resumed_session(ctx).await?;
        prompt_session(ctx, &session).await?;
        return Ok(());
    }

    let apply_model = ctx.native_session_id.is_none() || {
        let store = Store::open()?;
        let session = store
            .get_chat_session(&ctx.session_id)?
            .ok_or_else(|| anyhow!("ACP session no longer exists"))?;

        crate::local::chat::handoff::position_for(&store, &session)?.switched
    };

    let project = ctx.project.clone();
    let session_id = ctx.session_id.clone();
    let (cwd, _) = tokio::task::spawn_blocking(move || {
        crate::local::opencode::ensure_playbook(&project, &session_id, Some(SESSION_SKILLS_DIR))
    })
    .await??;
    let session = open_session(ctx, definition, &cwd, true).await?;
    if let Some(model) = ctx
        .model
        .as_deref()
        .filter(|model| apply_model && crate::local::harness::concrete_model(model))
    {
        let configuration = Store::open()?
            .acp_session_state(&ctx.session_id)?
            .ok_or_else(|| anyhow!("ACP session no longer exists"))?
            .configuration;
        let option = configuration["configOptions"]
            .as_array()
            .and_then(|options| {
                options
                    .iter()
                    .find(|option| option["category"] == "model" && option["type"] == "select")
            });
        let (id, current) = match option {
            Some(option) => (option["id"].as_str(), option["currentValue"].as_str()),
            None if !configuration["configOptions"].is_array() => (
                Some("model"),
                configuration["models"]["currentModelId"].as_str(),
            ),
            None => (None, None),
        };
        let id =
            id.ok_or_else(|| anyhow!("The selected model is no longer advertised by this agent"))?;
        if current != Some(model) {
            session.client.configure(&ctx.session_id, id, model).await?;
            ctx.host
                .emit_session(Store::open()?.get_chat_session(&ctx.session_id)?)
                .await;
        }
    }
    prompt_session(ctx, &session).await?;
    Ok(())
}

/// The chat's agent with its native session open, and the prompt to send it.
pub(crate) struct OpenSession {
    pub client: Arc<Client>,
    pub native_id: String,
    pub prompt: String,
    /// Whether the native session existed before this turn.
    pub restored: bool,
}

pub(crate) async fn resumed_session(ctx: &TurnCtx) -> Result<OpenSession> {
    let resume = ctx.resume.as_ref().expect("resuming turn");
    let client = ctx.host.acp.connected(&ctx.session_id).await?;
    let native_id = client
        .native_id()
        .ok_or_else(|| anyhow!("Kept ACP agent has no native session"))?;
    Ok(OpenSession {
        client,
        native_id,
        prompt: String::new(),
        restored: serde_json::from_value(resume.state["restored"].clone())?,
    })
}

/// Starts or reuses the chat's agent in `cwd` and restores or creates its native
/// session. `persist_configuration` keeps the agent's advertised options with the
/// chat, which user-defined ACP harnesses expose in the composer.
pub(crate) async fn open_session(
    ctx: &mut TurnCtx,
    definition: &Definition,
    cwd: &std::path::Path,
    persist_configuration: bool,
) -> Result<OpenSession> {
    ctx.host.resolve_stale_prompts(&ctx.session_id, true)?;
    let host = ctx.host.acp.clone();
    let mut client = host.get(&ctx.session_id, definition, cwd).await?;
    if client.native_id().is_some() && client.native_id() != ctx.native_session_id {
        host.stop(&ctx.session_id).await;
        client = host.get(&ctx.session_id, definition, cwd).await?;
    }
    let mut prompt = ctx.text.clone();
    let mut restored = false;
    if client.native_id().is_none() {
        let saved_configuration = if persist_configuration {
            Store::open()?
                .acp_session_state(&ctx.session_id)?
                .map(|state| state.configuration)
        } else {
            None
        };
        let mut created = false;
        let mut configuration = None;
        if let Some(native_id) = ctx.native_session_id.clone() {
            let capabilities = &client.initialized["agentCapabilities"];
            let method = if capabilities["sessionCapabilities"]["resume"].is_object() {
                Some("session/resume")
            } else if capabilities["loadSession"].as_bool() == Some(true) {
                Some("session/load")
            } else {
                None
            };
            client.set_native_id(&native_id)?;
            if method.is_some() {
                match client
                    .restore(
                        &native_id,
                        cwd,
                        orx_mcp_servers(&ctx.session_id, ctx.host.up_port())?,
                    )
                    .await
                {
                    Ok(response) => configuration = Some(response),
                    Err(error)
                        if error
                            .downcast_ref::<agent_client_protocol::Error>()
                            .is_some_and(|error| {
                                error.code == agent_client_protocol::ErrorCode::ResourceNotFound
                            }) => {}
                    Err(error) => return Err(error),
                }
            }
            if configuration.is_none() {
                if let Some(recovery) =
                    super::native_recovery_context(ctx, definition.name.as_str())?
                {
                    prompt = format!("{recovery}\n\n{prompt}");
                }
                ctx.upsert_part(WirePart::annotation("acp-recovery", "The agent could not restore its native session. Continuing with the saved conversation transcript."));
                ctx.flush()?;
            }
        }
        if configuration.is_none() {
            created = true;
            let response = client
                .request(
                    "session/new",
                    NewSessionRequest::new(cwd)
                        .mcp_servers(orx_mcp_servers(&ctx.session_id, ctx.host.up_port())?),
                )
                .await?;
            let native_id = response["sessionId"]
                .as_str()
                .ok_or_else(|| anyhow!("ACP agent did not return a session ID"))?;
            client.set_native_id(native_id)?;
            ctx.persist_native_session_id(native_id)?;
            configuration = Some(response);
            prompt = format!(
                "Read and follow {}.\n\n{prompt}",
                crate::local::opencode::PLAYBOOK_REL
            );
        }
        restored = !created;
        if let Some(configuration) = configuration.filter(|_| persist_configuration) {
            Store::open()?.set_acp_configuration(&ctx.session_id, &configuration)?;
            if created {
                if let Some(saved) = saved_configuration {
                    client
                        .apply_saved_configuration(&ctx.session_id, &saved)
                        .await?;
                }
            }
            ctx.host
                .emit_session(Store::open()?.get_chat_session(&ctx.session_id)?)
                .await;
        }
    }
    let native_id = client
        .native_id()
        .ok_or_else(|| anyhow!("ACP session was not initialized"))?;
    ctx.persist_native_session_id(&native_id)?;
    Ok(OpenSession {
        client,
        native_id,
        prompt,
        restored,
    })
}

/// Sends the session's prompt (and any mid-turn steers on harnesses that support
/// steering via concurrent `session/prompt` requests, such as Antigravity) and
/// folds the agent's updates into the turn until the last prompt answers.
pub(crate) async fn prompt_session(ctx: &mut TurnCtx, session: &OpenSession) -> Result<Vec<Value>> {
    enum Waited {
        Prompt(u64, Result<Value>),
        Steer(SteerMessage),
        Watchdog,
        Event(Option<Event>),
    }

    let client = &session.client;
    client
        .wire
        .durable
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let mut events = client.begin_turn();
    let _active = ActiveTurn {
        client: client.clone(),
        host: ctx.host.clone(),
        session_id: ctx.session_id.clone(),
    };
    let resume = ctx.resume.take();
    let mut tools: ToolUpdates = resume
        .as_ref()
        .map(|resume| serde_json::from_value(resume.state["tools"].clone()))
        .transpose()?
        .unwrap_or_default();
    let mut steers: Vec<(u64, SteerMessage, usize)> = Vec::new();
    if let Some(resume) = &resume {
        let mut state: crate::local::acp::wire::State =
            serde_json::from_value(resume.state["rpc"].clone())?;
        let existing = client.wire.state.lock().unwrap().clone();
        state.answered.extend(existing.answered);
        state.steer_outcomes.extend(existing.steer_outcomes);
        if state.prompt_result.is_none() {
            state.prompt_result = existing.prompt_result;
        }
        if let Some(saved) = resume.state.get("steers").filter(|value| !value.is_null()) {
            let saved: Vec<SteerMessage> = serde_json::from_value(saved.clone())?;
            let saved_positions: Vec<usize> = resume
                .state
                .get("steerPositions")
                .and_then(|value| serde_json::from_value(value.clone()).ok())
                .unwrap_or_default();
            let default_pos = ctx.assistant.parts.len();
            let positions: HashMap<String, usize> = saved
                .iter()
                .enumerate()
                .map(|(i, steer)| {
                    (
                        steer.id.clone(),
                        saved_positions.get(i).copied().unwrap_or(default_pos),
                    )
                })
                .collect();
            match ctx.host.hold_steers(&ctx.session_id, saved) {
                Ok(held) => {
                    let held_ids: HashSet<&str> = held.iter().map(|s| s.id.as_str()).collect();
                    // Merge only keeper steer requests for held steers that do not yet have a
                    // settled outcome, so stale completed prompts are never resurrected.
                    for (req_id, steer_id) in existing.steer_requests {
                        if held_ids.contains(steer_id.as_str())
                            && !state.steer_outcomes.contains_key(&steer_id)
                        {
                            if let Some(method) = existing.outbound.get(&req_id) {
                                state
                                    .outbound
                                    .entry(req_id.clone())
                                    .or_insert_with(|| method.clone());
                            }
                            state.steer_requests.entry(req_id).or_insert(steer_id);
                        }
                    }
                    steers.extend(held.into_iter().map(|steer| {
                        let pos = positions.get(&steer.id).copied().unwrap_or(default_pos);
                        (0, steer, pos)
                    }));
                }
                Err(error) => eprintln!(
                    "orx up: could not hold the steers turn {} sent before the restart: {error:#}",
                    ctx.turn_id
                ),
            }
        }
        *client.wire.state.lock().unwrap() = state;
        client.wire.advance();
    } else {
        ctx.persist_delivery(DeliveryState::Unknown)?;
    }

    let mut prompts: FuturesUnordered<BoxFuture<'static, (u64, Result<Value>)>> =
        FuturesUnordered::new();
    let mut in_flight: BTreeSet<u64> = BTreeSet::new();
    let mut next_seq: u64 = 0;
    in_flight.insert(0);
    {
        let client = client.clone();
        let native_id = session.native_id.clone();
        let prompt = session.prompt.clone();
        let resuming = resume.is_some();
        prompts.push(Box::pin(async move {
            let result = if resuming {
                client.wire.resumed_response().await
            } else {
                client
                    .request(
                        "session/prompt",
                        PromptRequest::new(
                            native_id,
                            vec![ContentBlock::Text(TextContent::new(prompt))],
                        ),
                    )
                    .await
            };
            (0, result)
        }));
    }

    let mut approved_permissions = HashSet::new();
    let mut watchdog =
        tokio::time::interval(crate::config::paced(std::time::Duration::from_secs(5)));
    let mut deadline = tokio::time::Instant::now() + super::TURN_WATCHDOG;
    let mut results = Vec::new();
    let loop_result: Result<Vec<Value>> = async {
        loop {
            let waited = {
                let steering = &mut ctx.steering;
                tokio::select! {
                    // A completed turn cancels late permissions before any automatic decision.
                    biased;
                    Some((seq, result)) = prompts.next() => Waited::Prompt(seq, result),
                    steer = next_steer(steering) => Waited::Steer(steer),
                    _ = watchdog.tick() => Waited::Watchdog,
                    event = events.recv() => Waited::Event(event),
                }
            };
            match waited {
                Waited::Steer(steer) => {
                    if !ctx.host.steer_pending(&ctx.session_id, &steer.id) {
                        continue;
                    }
                    // Apply any already-buffered pre-steer agent updates before capturing the
                    // steer's insertion point so pre-steer chunks never land after the bubble.
                    while let Ok(event) = events.try_recv() {
                        if matches!(&event, Event::Permission { id, .. } if approved_permissions.remove(id))
                        {
                            continue;
                        }
                        if let Event::Checkpoint = event {
                            checkpoint(ctx, session, &tools, &steers)?;
                            client.wire.advance();
                        } else {
                            apply_event(ctx, event, &mut tools)?;
                        }
                    }
                    next_seq += 1;
                    let seq = next_seq;
                    tools.text_break = true;
                    let insert_at = ctx.assistant.parts.len();
                    steers.push((seq, steer.clone(), insert_at));
                    in_flight.insert(seq);
                    // Checkpointed before sending so a restart mid-steer still holds the steer.
                    checkpoint(ctx, session, &tools, &steers)?;
                    let client = client.clone();
                    let native_id = session.native_id.clone();
                    let text = steer.text.clone();
                    let steer_id = steer.id;
                    prompts.push(Box::pin(async move {
                        let mut meta = serde_json::Map::new();
                        meta.insert("_orxSteerId".into(), Value::String(steer_id));
                        let request = PromptRequest::new(
                            native_id,
                            vec![ContentBlock::Text(TextContent::new(text))],
                        )
                        .meta(meta);
                        let result = client.request("session/prompt", request).await;
                        (seq, result)
                    }));
                }
                Waited::Prompt(seq, result) => {
                    in_flight.remove(&seq);
                    while let Ok(event) = events.try_recv() {
                        if !matches!(&event, Event::Permission { id, .. } if approved_permissions.remove(id))
                        {
                            apply_event(ctx, event, &mut tools)?;
                        }
                    }
                    let result = match result {
                        Ok(result) => result,
                        Err(error) => {
                            // Only an explicit RPC rejection from a live agent proves the steer was
                            // not taken; transport loss leaves delivery uncertain and must fail loudly.
                            if is_explicit_rpc_rejection(client, &error) {
                                if let Some(pos) = steers.iter().position(|(s, _, _)| *s == seq) {
                                    if !in_flight.is_empty() || !results.is_empty() {
                                        let (_, steer, _) = steers.remove(pos);
                                        client.wire.take_steer_outcome(&steer.id);
                                        ctx.host.release_steer(&ctx.session_id, &steer.id);
                                        checkpoint(ctx, session, &tools, &steers)?;
                                        client.wire.advance();
                                        if !in_flight.is_empty() {
                                            continue;
                                        }
                                        return Ok(results);
                                    }
                                }
                            }
                            return Err(error);
                        }
                    };
                    ctx.persist_delivery(DeliveryState::Accepted)?;
                    // Confirm only the steer(s) belonging to this prompt's own response.
                    // Pre-restart steers (seq == 0) settle from their own recorded RPC outcome.
                    let mut idx = 0;
                    while idx < steers.len() {
                        if steers[idx].0 != seq {
                            idx += 1;
                            continue;
                        }
                        let (_, steer, insert_at) = steers.remove(idx);
                        let outcome = client.wire.take_steer_outcome(&steer.id);
                        let succeeded = if seq == 0 {
                            outcome == Some(true)
                        } else {
                            true
                        };
                        if succeeded {
                            ctx.record_steer_at(&steer, insert_at);
                            for (_, _, other_pos) in &mut steers {
                                if *other_pos >= insert_at {
                                    *other_pos += 1;
                                }
                            }
                        } else {
                            ctx.host.release_steer(&ctx.session_id, &steer.id);
                        }
                    }
                    if let (Some(execution), Some(samples)) = (
                        ctx.usage_execution_id(),
                        prompt_token_usage(
                            &client.initialized["agentInfo"],
                            &result,
                            session.restored,
                        ),
                    ) {
                        if let Err(error) = Store::open().and_then(|store| {
                            store.record_acp_prompt_usage(execution, &ctx.harness, &samples)
                        }) {
                            eprintln!("orx up: could not persist ACP token usage: {error}");
                        }
                    }
                    results.push(result);
                    if !in_flight.is_empty() {
                        tools.text_break = true;
                        checkpoint(ctx, session, &tools, &steers)?;
                        client.wire.advance();
                        continue;
                    }
                    return Ok(results);
                }
                Waited::Watchdog => {
                    approved_permissions.extend(approve_permissions(ctx, client)?);
                    // A command the agent runs reports nothing until it exits, however long it takes.
                    if client.awaiting_permission()
                        || client.running_a_command()
                        || tools.command_running()
                    {
                        deadline = tokio::time::Instant::now() + super::TURN_WATCHDOG;
                    } else if tokio::time::Instant::now() >= deadline {
                        let silence = format!(
                            "stopped responding for {} minutes",
                            super::TURN_WATCHDOG.as_secs() / 60
                        );
                        return Err(anyhow!(client.end(Stop::Failure(silence)).await));
                    }
                }
                Waited::Event(event) => {
                    let Some(event) = event else {
                        return Err(client.connection_error().await);
                    };
                    deadline = tokio::time::Instant::now() + super::TURN_WATCHDOG;
                    ctx.mark_delivery(DeliveryState::Accepted);
                    approved_permissions.extend(approve_permissions(ctx, client)?);
                    if matches!(&event, Event::Permission { id, .. } if approved_permissions.remove(id))
                    {
                        continue;
                    }
                    if let Event::Checkpoint = event {
                        checkpoint(ctx, session, &tools, &steers)?;
                        client.wire.advance();
                    } else {
                        apply_event(ctx, event, &mut tools)?;
                    }
                }
            }
        }
    }
    .await;
    drop(prompts);
    let results = match loop_result {
        Ok(results) => results,
        Err(error) => {
            if !crate::keep::handing_off() {
                settle_steers_on_error(ctx, client, &mut steers).await;
            }
            return Err(error);
        }
    };
    if let (Some(execution), Some(cost)) = (ctx.usage_execution_id(), &tools.session_cost) {
        if let Err(error) = Store::open().and_then(|store| {
            store.record_acp_cost(
                execution,
                &ctx.harness,
                &session.native_id,
                cost,
                session.restored,
            )
        }) {
            eprintln!("orx up: could not persist ACP cost: {error}");
        }
    }
    if results
        .last()
        .is_some_and(|result| result["stopReason"] == "cancelled")
    {
        return Err(anyhow!("Agent turn was cancelled"));
    }
    checkpoint(ctx, session, &tools, &steers)?;
    client
        .wire
        .durable
        .store(false, std::sync::atomic::Ordering::SeqCst);
    client.wire.advance();
    Ok(results)
}

/// Settles steers when the ACP prompt loop aborts on an error or disconnect:
/// fences outgoing steer writes, classifies each popped steer under one lock,
/// returns only proven-unsent or explicitly rejected steers to the queue, and
/// records (or durably blocks if flush fails) steers the agent may have applied.
async fn settle_steers_on_error(
    ctx: &mut TurnCtx,
    client: &crate::local::acp::host::Client,
    steers: &mut Vec<(u64, SteerMessage, usize)>,
) {
    client.wire.fence_steers().await;
    let mut touched = false;
    let mut uncertain_or_done: Vec<(String, String)> = Vec::new();
    while !steers.is_empty() {
        let (_, steer, insert_at) = steers.remove(0);
        let (outcome, sent) = client.wire.settle_steer_state(&steer.id);
        match (outcome, sent) {
            (Some(true), _) => {
                ctx.record_steer_at(&steer, insert_at);
                for (_, _, other_pos) in steers.iter_mut() {
                    if *other_pos >= insert_at {
                        *other_pos += 1;
                    }
                }
                uncertain_or_done.push((
                    steer.id.clone(),
                    format!(
                        "This steering message was already applied before the agent disconnected: \"{}\"",
                        steer.display
                    ),
                ));
                touched = true;
            }
            (Some(false), _) | (None, false) => {
                ctx.host.release_steer(&ctx.session_id, &steer.id);
            }
            (None, true) => {
                let reason = format!(
                    "The agent disconnected before confirming whether this steering message was applied: \"{}\"",
                    steer.display
                );
                ctx.record_steer_at(&steer, insert_at);
                for (_, _, other_pos) in steers.iter_mut() {
                    if *other_pos >= insert_at {
                        *other_pos += 1;
                    }
                }
                ctx.push_error(reason.clone());
                uncertain_or_done.push((steer.id, reason));
                touched = true;
            }
        }
    }
    let mut keep_held = HashSet::new();
    if touched {
        if let Err(error) = ctx.flush() {
            eprintln!(
                "orx up: could not save unsettled ACP steers in chat {}: {error}",
                ctx.session_id
            );
        }
        // Any steer that flush could not forget must be durably blocked (or kept held)
        // so bulk release never requeues work the agent may already have applied.
        for (id, reason) in uncertain_or_done {
            if ctx.host.steer_pending(&ctx.session_id, &id)
                && !ctx.host.block_stop_steer(&ctx.session_id, &id, &reason)
            {
                keep_held.insert(id);
            }
        }
    }
    // Release any remaining steers that were never popped by prompt_session (proven unsent).
    ctx.host.release_steers_except(&ctx.session_id, &keep_held);
}

fn is_explicit_rpc_rejection(
    client: &crate::local::acp::host::Client,
    error: &crate::error::Error,
) -> bool {
    if client.is_closed() {
        return false;
    }
    let Some(rpc) = error.downcast_ref::<agent_client_protocol::Error>() else {
        return false;
    };
    let transport_closed = rpc
        .data
        .as_ref()
        .and_then(|data| data.get("reason"))
        .and_then(Value::as_str)
        == Some(agent_client_protocol::INCOMING_TRANSPORT_CLOSED_REASON);
    !transport_closed
}

fn checkpoint(
    ctx: &mut TurnCtx,
    session: &OpenSession,
    tools: &ToolUpdates,
    steers: &[(u64, SteerMessage, usize)],
) -> Result<()> {
    let client = &session.client;
    let mut rpc = client.wire.state.lock().unwrap().clone();
    let pending: HashSet<_> = rpc
        .inbound
        .values()
        .map(|request| request["_orxOffset"].to_string())
        .collect();
    let answered: Vec<_> = rpc
        .answered
        .keys()
        .filter(|id| !pending.contains(*id))
        .cloned()
        .collect();
    for id in &answered {
        rpc.answered.remove(id);
    }
    let pending_steers: Vec<&SteerMessage> = steers.iter().map(|(_, steer, _)| steer).collect();
    let steer_positions: Vec<usize> = steers.iter().map(|(_, _, pos)| *pos).collect();
    let state = json!({
        "tools": tools,
        "rpc": rpc,
        "restored": session.restored,
        "steers": pending_steers,
        "steerPositions": steer_positions,
    });
    let offset = client.wire.offset.load(std::sync::atomic::Ordering::SeqCst);
    ctx.flush_at(&client.wire.keeper, offset, &state)?;
    {
        let mut rpc = client.wire.state.lock().unwrap();
        for id in &answered {
            rpc.answered.remove(id);
        }
    }
    client.wire.persist()
}

fn approve_permissions(ctx: &mut TurnCtx, client: &Client) -> Result<Vec<String>> {
    if !ctx.harness.starts_with("acp:") || !client.awaiting_permission() {
        return Ok(Vec::new());
    }
    let session = Store::open()?
        .get_chat_session(&ctx.session_id)?
        .ok_or_else(|| anyhow!("chat session not found"))?;
    if session.harness != ctx.harness || session.permission_mode.as_deref() != Some("auto-approve")
    {
        return Ok(Vec::new());
    }
    let approved = client.approve_pending()?;
    for part in &mut ctx.assistant.parts {
        if let Some(prompt) = part.prompt.as_mut() {
            if let Some((_, choice)) = approved
                .iter()
                .find(|(id, _)| prompt.native_id.as_ref() == Some(id))
            {
                prompt.resolved = true;
                prompt.approved = Some(true);
                prompt.answers = vec![choice.clone()];
            }
        }
    }
    Ok(approved.into_iter().map(|(id, _)| id).collect())
}

/// Native counters with input made inclusive of cache; `None` unless they add up to `totalTokens`.
fn native_counters(usage: &Value, cache_read: &str, reasoning: Option<u64>) -> Option<TokenUsage> {
    let cache_read = usage[cache_read].as_u64();
    let cache_write = usage["cachedWriteTokens"].as_u64();
    let tokens = TokenUsage {
        input_tokens: Some(
            usage["inputTokens"]
                .as_u64()?
                .checked_add(cache_read.unwrap_or(0))?
                .checked_add(cache_write.unwrap_or(0))?,
        ),
        output_tokens: Some(usage["outputTokens"].as_u64()?),
        cache_read_tokens: cache_read,
        cache_write_tokens: cache_write,
        reasoning_tokens: reasoning,
    };
    (tokens.total()? == usage["totalTokens"].as_u64()? && tokens.validate().is_ok())
        .then_some(tokens)
}

/// A prompt response's samples: the native model label, its counters, and whether they cover
/// every request the turn made.
fn prompt_token_usage(
    agent: &Value,
    result: &Value,
    restored: bool,
) -> Option<Vec<(Option<String>, TokenUsage, bool)>> {
    // ACP agents disagree about whether prompt counters describe a turn or the session.
    let claude = match (agent["name"].as_str()?, agent["version"].as_str()?) {
        ("@agentclientprotocol/codex-acp", "2.6.0") => false,
        ("@agentclientprotocol/claude-agent-acp", "0.101.0") => true,
        _ => return None,
    };
    let usage = &result["usage"];
    let main = native_counters(usage, "cachedReadTokens", usage["thoughtTokens"].as_u64())?;
    if !claude {
        return Some(vec![(None, main, true)]);
    }
    // Claude counts its main loop in `usage`; its per-model rows also count sub-agents and
    // compaction, so they replace it. Their reasoning counter is a constant zero, not a measure.
    let native = result["_meta"]["quota"]["model_usage"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let rows: Vec<_> = native
        .iter()
        .filter_map(|row| {
            let tokens = native_counters(&row["token_count"], "cachedInputTokens", None)?;
            Some((row["model"].as_str().map(str::to_owned), tokens))
        })
        .collect();
    let covers = |counter: fn(&TokenUsage) -> Option<u64>| {
        rows.iter()
            .try_fold(0u64, |sum, (_, row)| sum.checked_add(counter(row)?))
            >= counter(&main)
    };
    let cover_main = !rows.is_empty()
        && covers(|tokens| tokens.input_tokens)
        && covers(|tokens| tokens.output_tokens)
        && covers(|tokens| tokens.cache_read_tokens)
        && covers(|tokens| tokens.cache_write_tokens);
    if !cover_main {
        return Some(vec![(None, main, false)]);
    }
    // A restored session's first rows are its main loop alone.
    let complete = !restored && rows.len() == native.len();
    Some(
        rows.into_iter()
            .map(|(model, tokens)| (model, tokens, complete))
            .collect(),
    )
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct ToolUpdates {
    calls: HashMap<String, Value>,
    terminals: HashMap<String, String>,
    /// Tool activity since the last text, which the next text follows as a new part.
    text_break: bool,
    /// The session's running cost from the agent's latest `usage_update`.
    session_cost: Option<crate::store::Cost>,
}

impl ToolUpdates {
    fn command_running(&self) -> bool {
        // A call left `pending` never started; an approval it waits on holds the watchdog itself.
        self.calls
            .values()
            .any(|tool| tool["kind"] == "execute" && tool["status"] == "in_progress")
    }
}

fn apply_event(ctx: &mut TurnCtx, event: Event, tools: &mut ToolUpdates) -> Result<()> {
    match event {
        Event::Checkpoint => {}
        Event::TerminalOutput { id, output } => {
            tools.terminals.insert(id.clone(), output);
            for (tool_id, tool) in &tools.calls {
                if tool["content"].as_array().is_some_and(|content| {
                    content
                        .iter()
                        .any(|item| item["type"] == "terminal" && item["terminalId"] == id)
                }) {
                    render_tool(ctx, tool_id, tool, &tools.terminals);
                }
            }
        }
        Event::Permission { id, request } => {
            let choices = request["options"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|option| {
                    Some(NativePermissionChoice {
                        id: option["optionId"].as_str()?.into(),
                        label: option["name"].as_str()?.into(),
                        kind: option["kind"].as_str()?.into(),
                    })
                })
                .collect();
            ctx.upsert_part(WirePart::prompt(
                format!("acp-permission-{id}"),
                WirePrompt {
                    kind: "permission".into(),
                    native_id: Some(id),
                    native_choices: choices,
                    header: request["toolCall"]["title"].as_str().map(str::to_owned),
                    tool: request["toolCall"]["title"].as_str().map(str::to_owned),
                    tool_input: permission_input(&request["toolCall"]).or_else(|| {
                        request["toolCall"]["toolCallId"]
                            .as_str()
                            .and_then(|id| tools.calls.get(id))
                            .and_then(permission_input)
                    }),
                    ..Default::default()
                },
            ));
        }
        Event::Update(update) => match update["sessionUpdate"].as_str() {
            Some(kind @ ("agent_message_chunk" | "agent_thought_chunk")) => {
                if let Some(text) = update["content"]["text"].as_str() {
                    let part_kind = if kind == "agent_thought_chunk" {
                        "reasoning"
                    } else {
                        "text"
                    };
                    let id = ctx
                        .assistant
                        .parts
                        .last()
                        .filter(|part| {
                            !tools.text_break
                                && part.kind == part_kind
                                && part.id.starts_with("acp-chunk-")
                        })
                        .map(|part| part.id.clone());
                    tools.text_break = false;
                    let id = id.unwrap_or_else(|| format!("acp-chunk-{}", uuid::Uuid::new_v4()));
                    if !ctx.assistant.parts.iter().any(|part| part.id == id) {
                        ctx.upsert_part(if kind == "agent_thought_chunk" {
                            WirePart::reasoning(&id, "")
                        } else {
                            WirePart::text(&id, "")
                        });
                    }
                    ctx.append_part_text(&id, text);
                }
            }
            Some("tool_call" | "tool_call_update") => {
                tools.text_break = true;
                if let Some(id) = update["toolCallId"].as_str() {
                    let tool = tools
                        .calls
                        .entry(id.to_owned())
                        .or_insert_with(|| json!({}));
                    if let (Some(current), Some(next)) = (tool.as_object_mut(), update.as_object())
                    {
                        current.extend(next.clone());
                    }
                    render_tool(ctx, id, tool, &tools.terminals);
                }
            }
            Some("plan") => {
                let lines = update["entries"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|entry| entry["content"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n- ");
                ctx.upsert_part(WirePart::text("acp-plan", format!("- {lines}")));
            }
            Some("session_info_update") => {
                if let Some(title) = update["title"].as_str() {
                    ctx.set_title(title);
                }
            }
            Some("usage_update") => {
                if let Some(cost) = usage_cost(&update["cost"]) {
                    tools.session_cost = Some(cost);
                }
                if let Some(used_tokens) = update["used"].as_u64() {
                    ctx.report_usage(crate::local::chat::ContextUsage {
                        used_tokens,
                        context_window: update["size"].as_u64(),
                        ..Default::default()
                    });
                }
            }
            _ => {}
        },
    }
    Ok(())
}

/// ACP's `{amount, currency}`, the session's cumulative cost.
fn usage_cost(cost: &Value) -> Option<crate::store::Cost> {
    crate::store::Cost::of(cost["amount"].as_f64()?, cost["currency"].as_str()?)
}

fn permission_input(tool: &Value) -> Option<Value> {
    if let Some(input) = tool.get("rawInput").filter(|input| input.is_object()) {
        return Some(input.clone());
    }
    tool["content"].as_array()?.iter().find_map(|item| {
        let text = item["content"]["text"].as_str()?;
        serde_json::from_str::<Value>(text)
            .ok()
            .filter(Value::is_object)
    })
}

fn render_tool(ctx: &mut TurnCtx, id: &str, tool: &Value, terminals: &HashMap<String, String>) {
    let status = match tool["status"].as_str() {
        Some("completed") => "completed",
        Some("failed") => "error",
        _ => "running",
    };
    let raw_input = tool.get("rawInput");
    let antigravity = ctx.harness == "antigravity";
    let native = tool["name"].as_str().filter(|_| antigravity);
    let (name, input) = match (tool["title"].as_str(), native) {
        (Some("subagent" | "task" | "Agent" | "Task"), _) => ("task".into(), raw_input.cloned()),
        (Some("SubagentHandback"), _) => ("SubagentHandback".into(), raw_input.cloned()),
        // agy sends its own tool name and argument names, as in its transcripts.
        (_, Some(native)) => super::antigravity::normalize_tool(native, raw_input),
        _ => (
            match tool["kind"].as_str() {
                Some("execute") => "bash",
                Some(kind) => kind,
                None => "tool",
            }
            .into(),
            raw_input.cloned(),
        ),
    };
    let mut part = WirePart::tool(format!("acp-tool-{id}"), name, status, None);
    if let Some(state) = part.state.as_mut() {
        // agy titles an MCP call with no more than its tool's name.
        state.title = tool["title"]
            .as_str()
            .filter(|title| native.is_none_or(|native| !title.contains(native)))
            .map(str::to_owned);
        state.input = input;
        state.output = match tool_output(tool, terminals) {
            Some(output) if antigravity => Some(super::antigravity::without_hook_notice(&output)),
            output => output,
        };
    }
    ctx.upsert_part(part);
}

fn tool_output(tool: &Value, terminals: &HashMap<String, String>) -> Option<String> {
    if let Some(content) = tool["content"].as_array() {
        let rendered = content
            .iter()
            .filter_map(|item| match item["type"].as_str() {
                Some("content") => item["content"]["text"].as_str().map(str::to_owned),
                Some("terminal") => terminals.get(item["terminalId"].as_str()?).cloned(),
                Some("diff") => {
                    let path = item["path"].as_str()?;
                    let old = item["oldText"].as_str().unwrap_or("");
                    let new = item["newText"].as_str()?;
                    Some(format!(
                        "--- {path}\n+++ {path}\n{}{}",
                        old.lines()
                            .map(|line| format!("-{line}\n"))
                            .collect::<String>(),
                        new.lines()
                            .map(|line| format!("+{line}\n"))
                            .collect::<String>()
                    ))
                }
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        if !rendered.is_empty() {
            return Some(rendered);
        }
    }
    tool.get("rawOutput").map(|value| {
        value
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| value.to_string())
    })
}
