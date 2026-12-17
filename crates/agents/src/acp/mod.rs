use std::borrow::Cow;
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
    CompactOutcome, Harness, HarnessAuthState, HarnessInfo, HarnessOptions, OneShot, OneShotReply,
    ResumeAction, SteerMessage, TurnFailure, TurnOutcome, TurnResult,
};
use crate::acp::runtime::{
    host::{host, Client, Event, Stop},
    Definition,
};
use crate::api::{
    next_steer, Agent, AgentCaps, AgentSpec, CompactInput, DeliveryState, DetectInput, EndReason,
    InterruptOutcome, NativeConfiguration, NativeOptions, NativePermissionChoice, NativeUsage,
    OrxTools, PromptAnswer, SessionEvents, SessionRef, Steering, TurnInput, TurnSink, WirePart,
    WirePrompt,
};
use system::error::{anyhow, Result};
use system::usage::TokenUsage;

pub(crate) mod auth;
pub mod runtime;

pub const SESSION_SKILLS_DIR: &str = ".agents/skills";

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
        default_permission_mode: Some("ask".into()),
        ..HarnessOptions::none()
    }
}

pub struct Acp {
    launch: Definition,
    spec: AgentSpec,
}

impl Acp {
    pub fn new(launch: Definition) -> Self {
        let spec = AgentSpec {
            id: Cow::Owned(launch.id.clone()),
            name: Cow::Owned(launch.name.clone()),
            caps: AgentCaps {
                steering: false,
                resume: true,
                compaction: false,
                one_shot_without_tools: false,
                requires_model: false,
                forks_at_message: false,
                fresh_branches: true,
            },
        };
        Self { launch, spec }
    }

    fn detection(&self) -> HarnessInfo {
        let mut info = HarnessInfo::new(self.id(), self.name());
        info.bin_path = crate::acp::runtime::executable_path(&self.launch.executable)
            .map(|path| path.to_string_lossy().into_owned());
        info.installed = info.bin_path.is_some();
        info.managed = info
            .bin_path
            .as_deref()
            .is_some_and(|bin| super::managed::version_of(std::path::Path::new(bin)).is_some());
        if let Some(preset) = crate::acp::runtime::presets().into_iter().find(|preset| {
            preset.launch.id == self.launch.id
                || (std::path::Path::new(&self.launch.executable)
                    .file_name()
                    .is_some_and(|name| name == preset.launch.executable.as_str())
                    && self.launch.arguments == preset.launch.arguments)
        }) {
            info.setup_url = Some(preset.setup_url);
            info.needs_connection_adapter = preset.needs_connection_adapter;
            info.logo = Some(preset.launch.executable.clone());
            let native_installed = match preset.launch.executable.as_str() {
                "pi-acp" => crate::acp::runtime::executable_path("pi").is_some(),
                "zcode-acp-server" => {
                    crate::acp::runtime::executable_path("zcode").is_some()
                        || system::config::home_dir()
                            .is_some_and(|home| home.join("Applications/ZCode.app").is_dir())
                        || std::path::Path::new("/Applications/ZCode.app").is_dir()
                        || system::config::data_local_dir()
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
impl Agent for Acp {
    fn spec(&self) -> &AgentSpec {
        &self.spec
    }

    async fn detect(&self, input: &DetectInput) -> Option<HarnessInfo> {
        if input.snapshot {
            return Some(self.detection());
        }
        super::managed::select(&self.launch.id).await;
        let mut info = self.detection();
        if info.adapter_missing {
            auth::detect(&self.launch, &mut info).await;
            return Some(info);
        }
        if !info.installed && info.setup_url.is_some() {
            return Some(info);
        }
        let _discovery = DISCOVERY_SLOTS.acquire().await.ok()?;
        match crate::acp::runtime::test_connection(&self.launch).await {
            Ok(connection) => {
                info.installed = true;
                info.agent_ready = true;
                info.version = info
                    .bin_path
                    .as_deref()
                    .and_then(|bin| super::managed::version_of(std::path::Path::new(bin)))
                    .map(|version| version.to_string())
                    .or_else(|| connection.agent_info["version"].as_str().map(str::to_owned));
                let kiro = info.logo.as_deref() == Some("kiro-cli");
                if !kiro {
                    auth::detect(&self.launch, &mut info).await;
                }
                match crate::acp::runtime::discover_models(&self.launch).await {
                    Ok(configuration) => {
                        info.configured_model = current_model(&configuration).map(str::to_owned);
                        let models = advertised_models(&configuration);
                        if !models.is_empty() {
                            info.models = models;
                        }
                    }
                    Err(error) if is_acp_auth_required(&error) => {
                        info.agent_ready = false;
                        info.auth_state = HarnessAuthState::NeedsLogin;
                        info.agent_note = Some(error.to_string());
                    }
                    Err(error) if kiro => {
                        info.agent_ready = false;
                        info.auth_check_failed = true;
                        info.agent_note = Some(error.to_string());
                    }
                    Err(error) => {
                        info.models_failed = true;
                        if info.agent_ready {
                            info.agent_note = Some(format!("Could not load agent models: {error}"));
                        }
                    }
                }
            }
            Err(error) => {
                if is_acp_auth_required(&error) {
                    info.auth_state = HarnessAuthState::NeedsLogin;
                } else if conclusive_launch_failure(&error) {
                    info.install_broken = true;
                }
                info.agent_note = Some(error.to_string());
            }
        }
        Some(info)
    }

    async fn run_turn(&self, input: TurnInput, sink: &mut dyn TurnSink) -> TurnResult {
        let session_id = input.session_id.clone();
        let steering = sink.take_steering();
        let mut turn = Turn {
            input,
            sink,
            steering,
            antigravity: false,
        };
        match run_turn(&mut turn, &self.launch).await {
            Ok(()) => Ok(TurnOutcome::Completed),
            Err(error) => {
                host().stop(&session_id).await;
                Err(TurnFailure::adapter(error, turn.sink.delivery()))
            }
        }
    }

    async fn answer(
        &self,
        session: &SessionRef,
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
        host().answer(&session.session_id, id, selected).await?;
        Ok(ResumeAction::Handled { plan_mode: None })
    }

    async fn interrupt(
        &self,
        session_id: &str,
        _native_session_id: Option<&str>,
        steers: &[String],
    ) -> InterruptOutcome {
        host().stop_and_settle_steers(session_id, steers).await
    }

    async fn adopt(&self, adoption: super::Adoption, events: Arc<dyn SessionEvents>) -> Result<()> {
        host().adopt(adoption, events).await
    }

    async fn compact(
        &self,
        _input: CompactInput,
        _events: Arc<dyn SessionEvents>,
    ) -> Result<CompactOutcome> {
        Ok(CompactOutcome::Fallback)
    }

    async fn one_shot(&self, request: OneShot<'_>, tools: bool) -> Result<OneShotReply> {
        if !tools {
            return Err(anyhow!(
                "{} cannot run a request without tools",
                self.launch.name
            ));
        }
        Ok(OneShotReply {
            text: crate::acp::runtime::one_shot(&self.launch, request).await?,
            usage: None,
        })
    }

    async fn end_session(&self, session_id: &str, _why: EndReason) {
        host().stop(session_id).await;
    }

    async fn shutdown(&self) {
        host().shutdown().await;
    }

    async fn stop_idle(&self, session_id: &str) -> Result<()> {
        host().stop(session_id).await;
        Ok(())
    }

    fn native_options(&self, configuration: &Value) -> Option<NativeOptions> {
        Some(NativeOptions {
            model: current_model(configuration).map(str::to_owned),
            models: advertised_models(configuration),
        })
    }

    fn missing_prompt(&self) -> Result<()> {
        Err(anyhow!(
            "This agent permission request is no longer pending"
        ))
    }

    async fn configure(
        &self,
        session: &SessionRef,
        tools: OrxTools,
        option_id: &str,
        value: &str,
    ) -> Result<()> {
        configure(&self.launch, session, tools, option_id, value).await
    }
}

#[async_trait]
impl Harness for Acp {
    fn id(&self) -> &str {
        &self.launch.id
    }
    fn name(&self) -> &str {
        &self.launch.name
    }
    fn supports_chat(&self) -> bool {
        true
    }

    fn agent(&self) -> Option<&dyn Agent> {
        Some(self)
    }

    fn options(&self) -> HarnessOptions {
        approval_options()
    }

    fn session_skills_dir(&self) -> Option<&'static str> {
        Some(SESSION_SKILLS_DIR)
    }

    fn supports_resume(&self) -> bool {
        self.spec.caps.resume
    }

    async fn run_one_shot(&self, request: OneShot<'_>) -> Result<String> {
        Ok(Agent::one_shot(self, request, true).await?.text)
    }
}

async fn configure(
    launch: &Definition,
    session: &SessionRef,
    tools: OrxTools,
    option_id: &str,
    value: &str,
) -> Result<()> {
    let events = &session.events;
    let session_id = &session.session_id;
    events
        .native_configuration()?
        .ok_or_else(|| anyhow!("This chat is not an ACP session"))?;
    let _reservation;
    let client = match host().connected(session_id).await {
        Ok(client) => {
            _reservation = None;
            client
        }
        Err(_) => {
            _reservation = Some(events.reserve().await?);
            let native_id = session
                .native_session_id
                .as_deref()
                .ok_or_else(|| anyhow!("Start the conversation before changing agent options"))?;
            let (cwd, _) = events.playbook(Some(SESSION_SKILLS_DIR)).await?;
            let client = host().get(session_id, launch, &cwd, events).await?;
            match client
                .restore(native_id, &cwd, orx_mcp_servers(&tools)?)
                .await
            {
                Ok(configuration) => {
                    events.configure_natively(NativeConfiguration::Replace(&configuration))?
                }
                Err(error) => {
                    host().stop(session_id).await;
                    return Err(error);
                }
            }
            client.end_turn();
            client
        }
    };
    client.configure(events.as_ref(), option_id, value).await
}

pub fn is_acp_auth_required(error: &system::error::Error) -> bool {
    error.chain().any(|cause| {
        cause
            .downcast_ref::<agent_client_protocol::Error>()
            .is_some_and(|error| error.code == agent_client_protocol::ErrorCode::AuthRequired)
    })
}

fn conclusive_launch_failure(error: &system::error::Error) -> bool {
    let Some(launch) = error.downcast_ref::<crate::acp::runtime::host::LaunchError>() else {
        return false;
    };
    launch.source_error().chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(super::detect::is_broken_spawn_io)
    })
}

fn current_model(configuration: &Value) -> Option<&str> {
    configuration["configOptions"]
        .as_array()
        .and_then(|options| options.iter().find(|o| o["category"] == "model"))
        .and_then(|o| o["currentValue"].as_str())
        .or_else(|| configuration["models"]["currentModelId"].as_str())
        .filter(|id| crate::concrete_model(id))
}

pub fn advertised_models(configuration: &Value) -> Vec<super::ModelInfo> {
    fn choices(options: &Value, models: &mut Vec<super::ModelInfo>, current: Option<&str>) {
        for option in options.as_array().into_iter().flatten() {
            if option["options"].is_array() {
                choices(&option["options"], models, current);
            } else if let (Some(id), Some(name)) =
                (option["value"].as_str(), option["name"].as_str())
            {
                if !crate::concrete_model(id) {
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
            if !crate::concrete_model(id) {
                return None;
            }
            Some(
                super::ModelInfo::new(id)
                    .with_label(model["name"].as_str(), model["description"].as_str()),
            )
        })
        .collect()
}

pub struct Turn<'a> {
    pub input: TurnInput,
    pub sink: &'a mut dyn TurnSink,
    pub steering: Option<Steering>,
    pub antigravity: bool,
}

impl std::ops::Deref for Turn<'_> {
    type Target = TurnInput;

    fn deref(&self) -> &TurnInput {
        &self.input
    }
}

struct ActiveTurn {
    client: Arc<Client>,
    events: Arc<dyn SessionEvents>,
}
impl Drop for ActiveTurn {
    fn drop(&mut self) {
        if remote::keep::handing_off() {
            return;
        }
        self.client.end_turn();
        let _ = self.events.resolve_stale_prompts();
    }
}

pub fn orx_mcp_servers(tools: &OrxTools) -> system::error::Result<Vec<McpServer>> {
    let mut servers = crate::acp::runtime::alphaxiv_mcp_servers()?;
    let Some(server) = &tools.mcp else {
        return Ok(servers);
    };
    let env = server
        .env
        .iter()
        .map(|(name, value)| EnvVariable::new(name.as_str(), value.clone()))
        .collect();
    servers.push(McpServer::Stdio(
        McpServerStdio::new("orx", &server.command)
            .args(server.args.clone())
            .env(env),
    ));
    Ok(servers)
}

async fn run_turn(ctx: &mut Turn<'_>, definition: &Definition) -> Result<()> {
    if ctx.resume.is_some() {
        let session = resumed_session(ctx).await?;
        prompt_session(ctx, &session).await?;
        return Ok(());
    }

    let apply_model = ctx.native_session_id.is_none() || ctx.events.handed_off()?;

    let (cwd, _) = ctx.events.playbook(Some(SESSION_SKILLS_DIR)).await?;
    let session = open_session(ctx, definition, &cwd, true).await?;
    if let Some(model) = ctx
        .model
        .as_deref()
        .filter(|model| apply_model && crate::concrete_model(model))
    {
        let configuration = ctx
            .events
            .native_configuration()?
            .ok_or_else(|| anyhow!("ACP session no longer exists"))?;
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
            session
                .client
                .configure(ctx.events.as_ref(), id, model)
                .await?;
            ctx.events.session_changed(true);
        }
    }
    prompt_session(ctx, &session).await?;
    Ok(())
}

pub struct OpenSession {
    pub client: Arc<Client>,
    pub native_id: String,
    pub prompt: String,
    pub restored: bool,
}

pub async fn resumed_session(ctx: &mut Turn<'_>) -> Result<OpenSession> {
    let resume = ctx.resume.as_ref().expect("resuming turn");
    let client = host().connected(&ctx.session_id).await?;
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

pub async fn open_session(
    ctx: &mut Turn<'_>,
    definition: &Definition,
    cwd: &std::path::Path,
    persist_configuration: bool,
) -> Result<OpenSession> {
    ctx.sink.resolve_stale_prompts()?;
    let host = host();
    let mut client = host
        .get(&ctx.session_id, definition, cwd, &ctx.events)
        .await?;
    if client.native_id().is_some() && client.native_id() != ctx.native_session_id {
        host.stop(&ctx.session_id).await;
        client = host
            .get(&ctx.session_id, definition, cwd, &ctx.events)
            .await?;
    }
    let mut prompt = ctx.text.clone();
    let mut restored = false;
    if client.native_id().is_none() {
        let saved_configuration = if persist_configuration {
            ctx.events.native_configuration()?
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
                    .restore(&native_id, cwd, orx_mcp_servers(&ctx.tools)?)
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
                if let Some(recovery) = ctx.sink.recovery_context(definition.name.as_str())? {
                    prompt = format!("{recovery}\n\n{prompt}");
                }
                ctx.sink.upsert(WirePart::annotation("acp-recovery", "The agent could not restore its native session. Continuing with the saved conversation transcript."));
                ctx.sink.save()?;
            }
        }
        if configuration.is_none() {
            created = true;
            let response = client
                .request(
                    "session/new",
                    NewSessionRequest::new(cwd).mcp_servers(orx_mcp_servers(&ctx.tools)?),
                )
                .await?;
            let native_id = response["sessionId"]
                .as_str()
                .ok_or_else(|| anyhow!("ACP agent did not return a session ID"))?;
            client.set_native_id(native_id)?;
            ctx.sink.persist_native_session(native_id)?;
            configuration = Some(response);
            prompt = format!(
                "Read and follow {}.\n\n{prompt}",
                crate::opencode::host::PLAYBOOK_REL
            );
        }
        restored = !created;
        if let Some(configuration) = configuration.filter(|_| persist_configuration) {
            ctx.events
                .configure_natively(NativeConfiguration::Replace(&configuration))?;
            if created {
                if let Some(saved) = saved_configuration {
                    client
                        .apply_saved_configuration(ctx.events.as_ref(), &saved)
                        .await?;
                }
            }
            ctx.events.session_changed(true);
        }
    }
    let native_id = client
        .native_id()
        .ok_or_else(|| anyhow!("ACP session was not initialized"))?;
    ctx.sink.persist_native_session(&native_id)?;
    Ok(OpenSession {
        client,
        native_id,
        prompt,
        restored,
    })
}

pub async fn prompt_session(ctx: &mut Turn<'_>, session: &OpenSession) -> Result<Vec<Value>> {
    enum Waited {
        Prompt(u64, Result<Value>),
        Steer(Box<SteerMessage>),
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
        events: ctx.events.clone(),
    };
    let resume = ctx.input.resume.take();
    let mut tools: ToolUpdates = resume
        .as_ref()
        .map(|resume| serde_json::from_value(resume.state["tools"].clone()))
        .transpose()?
        .unwrap_or_default();
    let mut steers: Vec<(u64, SteerMessage, usize)> = Vec::new();
    if let Some(resume) = &resume {
        let mut state: crate::acp::runtime::wire::State =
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
            let default_pos = ctx.sink.parts().len();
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
            match ctx.sink.hold_steers(saved) {
                Ok(held) => {
                    let held_ids: HashSet<&str> = held.iter().map(|s| s.id.as_str()).collect();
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
        ctx.sink.persist_delivery(DeliveryState::Unknown)?;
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
        tokio::time::interval(system::config::paced(std::time::Duration::from_secs(5)));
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
                    steer = next_steer(steering) => Waited::Steer(Box::new(steer)),
                    _ = watchdog.tick() => Waited::Watchdog,
                    event = events.recv() => Waited::Event(event),
                }
            };
            match waited {
                Waited::Steer(steer) => {
                    let steer = *steer;
                    if !ctx.sink.steer_pending(&steer.id) {
                        continue;
                    }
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
                    let insert_at = ctx.sink.parts().len();
                    steers.push((seq, steer.clone(), insert_at));
                    in_flight.insert(seq);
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
                            if is_explicit_rpc_rejection(client, &error) {
                                if let Some(pos) = steers.iter().position(|(s, _, _)| *s == seq) {
                                    if !in_flight.is_empty() || !results.is_empty() {
                                        let (_, steer, _) = steers.remove(pos);
                                        client.wire.take_steer_outcome(&steer.id);
                                        ctx.sink.release_steer(&steer.id);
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
                    ctx.sink.persist_delivery(DeliveryState::Accepted)?;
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
                            ctx.sink.record_steer_at(&steer, insert_at);
                            for (_, _, other_pos) in &mut steers {
                                if *other_pos >= insert_at {
                                    *other_pos += 1;
                                }
                            }
                        } else {
                            ctx.sink.release_steer(&steer.id);
                        }
                    }
                    if let Some(samples) = prompt_token_usage(
                        &client.initialized["agentInfo"],
                        &result,
                        session.restored,
                    ) {
                        ctx.sink.native_usage(NativeUsage::Prompts(samples));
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
                    ctx.sink.mark_delivery(DeliveryState::Accepted);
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
            if !remote::keep::handing_off() {
                settle_steers_on_error(ctx, client, &mut steers).await;
            }
            return Err(error);
        }
    };
    if let Some(cost) = tools.session_cost.clone() {
        ctx.sink.native_usage(NativeUsage::SessionCost {
            native_session: session.native_id.clone(),
            cost,
            restored: session.restored,
        });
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

async fn settle_steers_on_error(
    ctx: &mut Turn<'_>,
    client: &crate::acp::runtime::host::Client,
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
                ctx.sink.record_steer_at(&steer, insert_at);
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
                ctx.sink.release_steer(&steer.id);
            }
            (None, true) => {
                let reason = format!(
                    "The agent disconnected before confirming whether this steering message was applied: \"{}\"",
                    steer.display
                );
                ctx.sink.record_steer_at(&steer, insert_at);
                for (_, _, other_pos) in steers.iter_mut() {
                    if *other_pos >= insert_at {
                        *other_pos += 1;
                    }
                }
                ctx.sink.push_error(reason.clone());
                uncertain_or_done.push((steer.id, reason));
                touched = true;
            }
        }
    }
    let mut keep_held = HashSet::new();
    if touched {
        if let Err(error) = ctx.sink.save() {
            eprintln!(
                "orx up: could not save unsettled ACP steers in chat {}: {error}",
                ctx.session_id
            );
        }
        for (id, reason) in uncertain_or_done {
            if ctx.sink.steer_pending(&id) && !ctx.sink.block_stop_steer(&id, &reason) {
                keep_held.insert(id);
            }
        }
    }
    ctx.sink.release_steers_except(&keep_held);
}

fn is_explicit_rpc_rejection(
    client: &crate::acp::runtime::host::Client,
    error: &system::error::Error,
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
    ctx: &mut Turn<'_>,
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
    ctx.sink.checkpoint(&client.wire.keeper, offset, &state)?;
    {
        let mut rpc = client.wire.state.lock().unwrap();
        for id in &answered {
            rpc.answered.remove(id);
        }
    }
    client.wire.persist()
}

fn approve_permissions(ctx: &mut Turn<'_>, client: &Client) -> Result<Vec<String>> {
    if ctx.antigravity || !client.awaiting_permission() {
        return Ok(Vec::new());
    }
    if ctx.events.permission_id()?.as_deref() != Some("auto-approve") {
        return Ok(Vec::new());
    }
    let approved = client.approve_pending()?;
    for part in ctx.sink.parts().iter_mut() {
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

fn prompt_token_usage(
    agent: &Value,
    result: &Value,
    restored: bool,
) -> Option<Vec<(Option<String>, TokenUsage, bool)>> {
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
    text_break: bool,
    session_cost: Option<system::usage::Cost>,
}

impl ToolUpdates {
    fn command_running(&self) -> bool {
        self.calls
            .values()
            .any(|tool| tool["kind"] == "execute" && tool["status"] == "in_progress")
    }
}

fn apply_event(ctx: &mut Turn<'_>, event: Event, tools: &mut ToolUpdates) -> Result<()> {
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
            ctx.sink.upsert(WirePart::prompt(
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
                        .sink
                        .parts()
                        .last()
                        .filter(|part| {
                            !tools.text_break
                                && part.kind == part_kind
                                && part.id.starts_with("acp-chunk-")
                        })
                        .map(|part| part.id.clone());
                    tools.text_break = false;
                    let id = id.unwrap_or_else(|| format!("acp-chunk-{}", uuid::Uuid::new_v4()));
                    if !ctx.sink.parts().iter().any(|part| part.id == id) {
                        ctx.sink.upsert(if kind == "agent_thought_chunk" {
                            WirePart::reasoning(&id, "")
                        } else {
                            WirePart::text(&id, "")
                        });
                    }
                    ctx.sink.append(&id, text);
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
                ctx.sink
                    .upsert(WirePart::text("acp-plan", format!("- {lines}")));
            }
            Some("session_info_update") => {
                if let Some(title) = update["title"].as_str() {
                    ctx.events.title(title, true);
                }
            }
            Some("usage_update") => {
                if let Some(cost) = usage_cost(&update["cost"]) {
                    tools.session_cost = Some(cost);
                }
                if let Some(used_tokens) = update["used"].as_u64() {
                    ctx.sink.context_usage(crate::api::ContextUsage {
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

fn usage_cost(cost: &Value) -> Option<system::usage::Cost> {
    system::usage::Cost::of(cost["amount"].as_f64()?, cost["currency"].as_str()?)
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

fn render_tool(ctx: &mut Turn<'_>, id: &str, tool: &Value, terminals: &HashMap<String, String>) {
    let status = match tool["status"].as_str() {
        Some("completed") => "completed",
        Some("failed") => "error",
        _ => "running",
    };
    let raw_input = tool.get("rawInput");
    let antigravity = ctx.antigravity;
    let native = tool["name"].as_str().filter(|_| antigravity);
    let (name, input) = match (tool["title"].as_str(), native) {
        (Some("subagent" | "task" | "Agent" | "Task"), _) => ("task".into(), raw_input.cloned()),
        (Some("SubagentHandback"), _) => ("SubagentHandback".into(), raw_input.cloned()),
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
    let part_id = format!("acp-tool-{id}");
    let questions = match native {
        Some("ask_question") if super::antigravity::question_shown_before(ctx, &part_id) => return,
        Some("ask_question") => {
            super::antigravity::question_parts(id, input.as_ref(), ctx.sink.parts())
        }
        _ => Vec::new(),
    };
    let mut part = WirePart::tool(part_id, name, status, None);
    if let Some(state) = part.state.as_mut() {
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
    ctx.sink.upsert(part);
    for question in questions {
        ctx.sink.upsert(question);
    }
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
