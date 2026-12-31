use agents_contract::Report;
use agents_contract::SessionNote;
use agents_contract::{Commit, PendingSteer, Record, SteerFate, Write};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use agent_client_protocol::schema::v1::{
    ContentBlock, EnvVariable, McpServer, McpServerStdio, NewSessionRequest, PromptRequest,
    TextContent,
};
use futures::future::BoxFuture;
use futures::stream::FuturesUnordered;
use futures::StreamExt;
use serde_json::{json, Value};

use crate::process::host::{host, Client, Event, Stop};
use crate::process::native::Definition;
use agents_contract::transcript::SteerMessage;
use agents_contract::transcript::WirePart;
use agents_contract::AgentSpec;
use agents_contract::TurnResult;
use agents_contract::{
    next_steer, DeliveryState, NativeUsage, OrxTools, SessionHost, SessionRef, TurnHost, TurnInput,
};
use agents_shared::accounts::installs::Copies;
use system::error::{anyhow, Result};

mod cards;
mod events;
mod state;
mod usage;

pub(super) use cards::answer;
use cards::approve_permissions;
use events::{apply_event, ToolUpdates};
pub use state::{Flavor, NativeTools, Turn};
use usage::prompt_token_usage;

pub(super) async fn configure(
    launch: &Definition,
    copies: Copies,
    session: &SessionRef,
    tools: OrxTools,
    option_id: &str,
    value: &str,
) -> Result<()> {
    let events = &session.events;
    let session_id = &session.session_id;
    crate::state::configuration(events.as_ref())?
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
            let (cwd, _) = events
                .playbook(Some(crate::SPEC.session_skills_dir))
                .await?;
            let client = host().get(session, launch, &cwd, None, copies).await?;
            match client
                .restore(native_id, &cwd, orx_mcp_servers(&tools)?)
                .await
            {
                Ok(configuration) => crate::state::configure(events.as_ref(), "", &configuration)?,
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

struct ActiveTurn {
    client: Arc<Client>,
    events: Arc<dyn SessionHost>,
}
impl Drop for ActiveTurn {
    fn drop(&mut self) {
        if keeper_client::handing_off() {
            return;
        }
        self.client.end_turn();
        let _ = self.events.resolve_stale_prompts();
    }
}

fn alphaxiv_mcp_servers() -> system::error::Result<Vec<McpServer>> {
    Ok(vec![McpServer::Stdio(
        McpServerStdio::new("alphaxiv", system::paths::spawnable_exe()?)
            .args(vec!["alphaxiv-mcp".to_owned()]),
    )])
}

pub fn orx_mcp_servers(tools: &OrxTools) -> system::error::Result<Vec<McpServer>> {
    let mut servers = alphaxiv_mcp_servers()?;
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

pub(super) async fn run(
    input: TurnInput,
    sink: &mut dyn TurnHost,
    spec: &AgentSpec,
    definition: &Definition,
    copies: Copies,
) -> TurnResult {
    let session_id = input.session_id.clone();
    let mut turn = Turn::begin(spec, input, sink, Flavor::plain(copies));
    let result = run_turn(&mut turn, definition).await;
    if result.is_err() {
        host().stop(&session_id).await;
    }
    turn.finish(result)
}

async fn run_turn(ctx: &mut Turn<'_>, definition: &Definition) -> Result<()> {
    if ctx.resume.is_some() {
        let session = resumed_session(ctx).await?;
        prompt_session(ctx, &session).await?;
        return Ok(());
    }

    let (cwd, _) = ctx
        .events
        .playbook(Some(crate::SPEC.session_skills_dir))
        .await?;
    let session = open_session(ctx, definition, &cwd, true, None, None).await?;
    prompt_session(ctx, &session).await?;
    Ok(())
}

async fn apply_selection(ctx: &mut Turn<'_>, client: &Client) -> Result<()> {
    if let Some(model) = ctx
        .model
        .as_deref()
        .filter(|model| agents_shared::models::selection::concrete_model(model))
    {
        let configuration = crate::state::configuration(ctx.events.as_ref())?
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
            client.configure(ctx.events.as_ref(), id, model).await?;
        }
    }
    let Some(effort) = ctx.reasoning_level.as_deref() else {
        return Ok(());
    };
    let configuration = crate::state::configuration(ctx.events.as_ref())?
        .ok_or_else(|| anyhow!("ACP session no longer exists"))?;
    let level = crate::process::thought_level(&configuration);
    let Some(level) = level.filter(|level| level.offers(effort)) else {
        if effort == agents_contract::options::REASONING_DEFAULT_ID {
            return Ok(());
        }
        return Err(anyhow!(
            "This agent no longer offers the selected effort '{effort}'. Change the selection or retry when it is available."
        ));
    };
    if level.current != effort {
        client
            .configure(ctx.events.as_ref(), level.id, effort)
            .await?;
    }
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

pub struct SessionMeta {
    pub capability: &'static str,
    pub meta: serde_json::Map<String, Value>,
}

pub async fn open_session(
    ctx: &mut Turn<'_>,
    definition: &Definition,
    cwd: &std::path::Path,
    persist_configuration: bool,
    log: Option<&std::path::Path>,
    session_meta: Option<SessionMeta>,
) -> Result<OpenSession> {
    ctx.sink.record(Record::StalePrompts)?;
    let host = host();
    let session = SessionRef {
        session_id: ctx.session_id.clone(),
        native_session_id: ctx.native_session_id.clone(),
        skills_fingerprint: ctx.skills_fingerprint,
        events: ctx.events.clone(),
    };
    let mut client = host
        .get(&session, definition, cwd, log, ctx.harness.copies)
        .await?;
    if client.native_id().is_some() && client.native_id() != ctx.native_session_id {
        host.stop(&ctx.session_id).await;
        client = host
            .get(&session, definition, cwd, log, ctx.harness.copies)
            .await?;
    }
    let mut prompt = ctx.text.clone();
    let mut restored = false;
    let opening = client.native_id().is_none();
    if opening {
        let saved_configuration = if persist_configuration {
            crate::state::configuration(ctx.events.as_ref())?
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
                if let Some(recovery) = ctx.sink.replay(definition.name.as_str())? {
                    prompt = format!("{recovery}\n\n{prompt}");
                }
                ctx.sink.upsert(WirePart::annotation("acp-recovery", "The agent could not restore its native session. Continuing with the saved conversation transcript."));
                ctx.sink.commit(Commit::Message)?;
            }
        }
        if configuration.is_none() {
            created = true;
            let meta = session_meta
                .filter(|meta| {
                    client.initialized.pointer(meta.capability) == Some(&Value::Bool(true))
                })
                .map(|meta| meta.meta);
            let instructed = meta.is_some();
            let response = client
                .request(
                    "session/new",
                    NewSessionRequest::new(cwd)
                        .mcp_servers(orx_mcp_servers(&ctx.tools)?)
                        .meta(meta),
                )
                .await?;
            let native_id = response["sessionId"]
                .as_str()
                .ok_or_else(|| anyhow!("ACP agent did not return a session ID"))?;
            client.set_native_id(native_id)?;
            configuration = Some(response);
            if !instructed {
                prompt = format!(
                    "Read and follow {}.\n\n{prompt}",
                    agents_contract::playbook::PLAYBOOK_REL
                );
            }
        }
        restored = !created;
        if let Some(configuration) = configuration.filter(|_| persist_configuration) {
            crate::state::configure(ctx.events.as_ref(), "", &configuration)?;
            if created {
                if let Some(saved) = saved_configuration {
                    client
                        .apply_saved_configuration(ctx.events.as_ref(), &saved)
                        .await?;
                }
            }
        }
    }
    let native_id = client
        .native_id()
        .ok_or_else(|| anyhow!("ACP session was not initialized"))?;
    let selecting =
        persist_configuration && (ctx.native_session_id.is_none() || ctx.events.handed_off()?);
    if selecting {
        apply_selection(ctx, &client).await?;
    }
    ctx.sink.record(Record::NativeSession(Some(&native_id)))?;
    if persist_configuration && (opening || selecting) {
        ctx.events
            .notify(SessionNote::SessionChanged { busy: true });
    }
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
        let mut state: crate::process::wire::State =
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
                            && !state.steer_replies_left.contains_key(&steer_id)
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
        ctx.sink.record(Record::Delivery(DeliveryState::Unknown))?;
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
        tokio::time::interval(system::clock::paced(std::time::Duration::from_secs(5)));
    let mut deadline = tokio::time::Instant::now() + agents_shared::TURN_WATCHDOG;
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
                    if ctx.sink.pending_steer(PendingSteer::Id(&steer.id)).is_none() {
                        continue;
                    }
                    while let Ok(event) = events.try_recv() {
                        if matches!(&event, Event::Permission { id, .. } if approved_permissions.remove(id))
                        {
                            continue;
                        }
                        if let Event::Checkpoint = event {
                            checkpoint(ctx, session, &tools, &mut steers)?;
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
                    checkpoint(ctx, session, &tools, &mut steers)?;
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
                                let outcome = |id: &str| client.wire.steer_outcome(id);
                                let rejected = steers.iter().position(|(s, steer, _)| {
                                    *s == seq && (seq != 0 || outcome(&steer.id) == Some(false))
                                });
                                if let Some(pos) = rejected {
                                    if !in_flight.is_empty() || !results.is_empty() {
                                        let (_, steer, _) = steers.remove(pos);
                                        client.wire.take_steer_outcome(&steer.id);
                                        ctx.sink.steer(SteerFate::Released(&steer.id));
                                        checkpoint(ctx, session, &tools, &mut steers)?;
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
                    ctx.sink.record(Record::Delivery(DeliveryState::Accepted))?;
                    if let Some(samples) = prompt_token_usage(
                        &client.initialized["agentInfo"],
                        &result,
                        session.restored,
                    ) {
                        ctx.sink.report(Report::Native(NativeUsage::Prompts(samples)));
                    }
                    results.push(result);
                    if !in_flight.is_empty() {
                        tools.text_break = true;
                        checkpoint(ctx, session, &tools, &mut steers)?;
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
                        deadline = tokio::time::Instant::now() + agents_shared::TURN_WATCHDOG;
                    } else if tokio::time::Instant::now() >= deadline {
                        let silence = format!(
                            "stopped responding for {} minutes",
                            agents_shared::TURN_WATCHDOG.as_secs() / 60
                        );
                        return Err(anyhow!(client.end(Stop::Failure(silence)).await));
                    }
                }
                Waited::Event(event) => {
                    let Some(event) = event else {
                        return Err(client.connection_error().await);
                    };
                    deadline = tokio::time::Instant::now() + agents_shared::TURN_WATCHDOG;
                    ctx.mark_delivery(DeliveryState::Accepted);
                    approved_permissions.extend(approve_permissions(ctx, client)?);
                    if matches!(&event, Event::Permission { id, .. } if approved_permissions.remove(id))
                    {
                        continue;
                    }
                    if let Event::Checkpoint = event {
                        checkpoint(ctx, session, &tools, &mut steers)?;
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
            if !keeper_client::handing_off() {
                settle_steers_on_error(ctx, client, &mut steers).await;
            }
            return Err(error);
        }
    };
    if let Some(cost) = tools.session_cost.clone() {
        ctx.sink.report(Report::Native(NativeUsage::SessionCost {
            native_session: session.native_id.clone(),
            cost,
            restored: session.restored,
        }));
    }
    if results
        .iter()
        .any(|result| result["stopReason"] == "cancelled")
    {
        settle_steers_on_error(ctx, client, &mut steers).await;
        return Err(anyhow!("Agent turn was cancelled"));
    }

    client.wire.finish_steers();
    deliver_read_steers(ctx, client, &mut steers);
    for (_, steer, _) in steers.drain(..) {
        client.wire.take_steer_outcome(&steer.id);
        ctx.sink.steer(SteerFate::Released(&steer.id));
    }
    checkpoint(ctx, session, &tools, &mut steers)?;
    client
        .wire
        .durable
        .store(false, std::sync::atomic::Ordering::SeqCst);
    client.wire.advance();
    Ok(results)
}

fn deliver_read_steers(
    ctx: &mut Turn<'_>,
    client: &Client,
    steers: &mut Vec<(u64, SteerMessage, usize)>,
) {
    while let Some(index) = steers
        .iter()
        .position(|(_, steer, _)| client.wire.steer_outcome(&steer.id) == Some(true))
    {
        let (_, steer, insert_at) = steers.remove(index);
        client.wire.take_steer_outcome(&steer.id);
        ctx.sink.steer(SteerFate::DeliveredAt(&steer, insert_at));

        for (_, _, other_pos) in steers.iter_mut() {
            if *other_pos >= insert_at {
                *other_pos += 1;
            }
        }
    }
}

async fn settle_steers_on_error(
    ctx: &mut Turn<'_>,
    client: &Client,
    steers: &mut Vec<(u64, SteerMessage, usize)>,
) {
    client.wire.fence_steers().await;
    let mut uncertain_or_done: Vec<(String, String)> = Vec::new();
    while !steers.is_empty() {
        let (_, steer, insert_at) = steers.remove(0);
        let (outcome, sent) = client.wire.settle_steer_state(&steer.id);
        match (outcome, sent) {
            (Some(true), _) => {
                ctx.sink.steer(SteerFate::DeliveredAt(&steer, insert_at));
                for (_, _, other_pos) in steers.iter_mut() {
                    if *other_pos >= insert_at {
                        *other_pos += 1;
                    }
                }
                uncertain_or_done.push((
                    steer.id.clone(),
                    format!(
                        "This steering message was already applied before the turn ended: \"{}\"",
                        steer.display
                    ),
                ));
            }
            (Some(false), _) | (None, false) => {
                ctx.sink.steer(SteerFate::Released(&steer.id));
            }
            (None, true) => {
                let reason = format!(
                    "The turn ended before the agent confirmed whether this steering message was applied: \"{}\"",
                    steer.display
                );
                ctx.sink.steer(SteerFate::DeliveredAt(&steer, insert_at));
                for (_, _, other_pos) in steers.iter_mut() {
                    if *other_pos >= insert_at {
                        *other_pos += 1;
                    }
                }
                ctx.sink.write(Write::Error(reason.clone()));
                uncertain_or_done.push((steer.id, reason));
            }
        }
    }

    let saved = ctx.sink.commit(Commit::Message);
    let mut keep_held = HashSet::new();
    for (id, reason) in uncertain_or_done {
        if ctx.sink.pending_steer(PendingSteer::Id(&id)).is_some()
            && !ctx.sink.block_steer(&id, &reason)
        {
            keep_held.insert(id);
        }
    }
    if let Err(error) = saved {
        eprintln!(
            "orx up: could not save unsettled ACP steers in chat {}: {error}",
            ctx.session_id
        );
        return;
    }
    ctx.sink.steer(SteerFate::ReleasedExcept(&keep_held));
}

fn is_explicit_rpc_rejection(client: &Client, error: &system::error::Error) -> bool {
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
    steers: &mut Vec<(u64, SteerMessage, usize)>,
) -> Result<()> {
    let client = &session.client;
    deliver_read_steers(ctx, client, steers);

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
    ctx.save(&client.wire.keeper, offset, &state)?;
    {
        let mut rpc = client.wire.state.lock().unwrap();
        for id in &answered {
            rpc.answered.remove(id);
        }
    }
    client.wire.persist()
}
