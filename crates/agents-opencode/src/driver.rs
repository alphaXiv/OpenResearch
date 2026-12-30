use agents_contract::Report;
use agents_contract::{commit_due, Commit, PendingSteer, Record, SteerFate, Write};
use std::collections::HashSet;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use futures::{FutureExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

mod cards;
mod events;
mod review;
mod usage;

use crate::process::{
    delete, get, host, post, resolve_binary, steer_inbox_id, AgentEndpoint, AgentStatus, Launch,
    ResolvedBinary, ResolvedRuntime,
};
use agents_contract::options::REASONING_DEFAULT_ID;
use agents_contract::transcript::SteerMessage;
use agents_contract::transcript::WirePart;
use agents_contract::{
    next_steer, CompactInput, DeliveryState, InterruptOutcome, PromptAnswers, Resume, SessionHost,
    TurnHost, TurnInput,
};
use agents_contract::{CompactOutcome, TurnResult};
use agents_shared::agent_home::AgentHome;
use agents_shared::Turn;
pub(super) use cards::answer;
use cards::prompts;
pub use events::to_wire_part;
use events::{
    error_retry_after_ms, error_text, failure_kind, fold, merge_projection, messages,
    projected_parts, subscribe, Events, Folded,
};
use keeper_client::KeptHandle;
use system::error::{anyhow, Result};

enum PostSteer {
    Admitted,
    Rejected(system::error::Error),
    Uncertain(system::error::Error),
}

async fn post_steer(endpoint: &AgentEndpoint, path: &str, body: &Value) -> PostSteer {
    match endpoint
        .client
        .post(format!("{}{path}", endpoint.base_url))
        .json(body)
        .send()
        .await
    {
        Ok(response) => {
            let status = response.status();
            match response.error_for_status() {
                Ok(_) => PostSteer::Admitted,
                Err(error) if status.is_client_error() => PostSteer::Rejected(error.into()),
                Err(error) => PostSteer::Uncertain(error.into()),
            }
        }
        Err(error) => PostSteer::Uncertain(error.into()),
    }
}

fn opencode_variant(level: Option<&str>) -> Option<&str> {
    level.filter(|l| *l != REASONING_DEFAULT_ID)
}

fn opencode_agent(plan_mode: bool) -> &'static str {
    if plan_mode {
        "plan"
    } else {
        "build"
    }
}

async fn ensure_runtime(
    ctx: &mut Turn<'_>,
    agent_home: AgentHome,
    binary: ResolvedBinary,
    database: PathBuf,
) -> Result<AgentStatus> {
    let launch = launch(ctx);
    let session = ctx.session_id.clone();
    let model = ctx.model.clone();
    let (sender, mut progress) = tokio::sync::watch::channel("Preparing OpenCode".to_string());
    let setup = host().ensure(
        &launch,
        &session,
        model.as_deref(),
        ResolvedRuntime {
            binary,
            database,
            agent_home,
        },
        sender,
    );
    tokio::pin!(setup);
    let mut progress_open = true;
    let result = loop {
        tokio::select! {
            result = &mut setup => break result,
            changed = progress.changed(), if progress_open => {
                if changed.is_err() { progress_open = false; continue; }
                let mut part = WirePart::tool("opencode-setup", "OpenCode", "running", None);
                if let Some(state) = &mut part.state { state.title = Some(progress.borrow().clone()); }
                ctx.sink.upsert(part);
                ctx.sink.commit(Commit::Message)?;
            }
        }
    };
    if let Some(state) = ctx
        .sink
        .parts()
        .iter_mut()
        .find(|part| part.id == "opencode-setup")
        .and_then(|part| part.state.as_mut())
    {
        state.status = if result.is_ok() { "completed" } else { "error" }.into();
        state.error = result.as_ref().err().map(ToString::to_string);
    }
    ctx.sink.commit(Commit::Message)?;
    result
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Checkpoint {
    prompt_id: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    steers: Vec<SteerMessage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    retry: Option<Value>,
}

async fn resume_turn(ctx: &mut Turn<'_>, resume: Resume) -> Result<()> {
    let (endpoint, keeper) = host()
        .server_for(&ctx.session_id)
        .await
        .filter(|(_, keeper)| keeper.id() == resume.keep_id)
        .ok_or_else(|| {
            anyhow!("The OpenCode server this turn ran on stopped while orx restarted")
        })?;
    let native_id = ctx
        .native_session_id
        .clone()
        .ok_or_else(|| anyhow!("This OpenCode turn has no session to resume"))?;
    let mut checkpoint: Checkpoint = serde_json::from_value(resume.state)
        .map_err(|error| anyhow!("This OpenCode turn has an unreadable checkpoint: {error}"))?;
    let saved_steers = std::mem::take(&mut checkpoint.steers);
    if !saved_steers.is_empty() {
        match ctx.sink.hold_steers(saved_steers) {
            Ok(held) => checkpoint.steers = held,
            Err(error) => eprintln!(
                "orx up: could not hold the steers turn {} sent before the restart: {error:#}",
                ctx.turn_id
            ),
        }
    }
    let path = format!("/api/session/{native_id}");
    let events = subscribe(&endpoint).await?;
    let surfaced = ctx
        .sink
        .parts()
        .iter()
        .filter_map(|part| part.prompt.as_ref()?.native_id.clone())
        .collect();
    let mut turn = Attempt {
        endpoint: &endpoint,
        keeper: &keeper,
        checkpoint,
        native_id: &native_id,
        path: &path,
        delivered: false,
        steps: Vec::new(),
        recorded: HashSet::new(),
        surfaced,
    };
    let answered = ctx.sink.answers();
    let (projection, _) = turn.reconcile(ctx).await?;
    turn.delivered = turn.holds_prompt(&projection)?;
    let ended = turn.idle().await? && !turn.settle_steers(ctx).await?;
    let outcome = turn.follow(ctx, events, answered, ended, Ok(())).await;
    if outcome.is_err() && !keeper_client::handing_off() {
        let _ = turn.settle_steers(ctx).await;
    }
    outcome
}

const FINAL_READS: usize = 3;

enum Waited {
    Event(Option<Result<Value>>),
    Flush,
    Answer,
    Steer(Box<SteerMessage>),
}

struct Attempt<'a> {
    endpoint: &'a AgentEndpoint,
    keeper: &'a KeptHandle,
    checkpoint: Checkpoint,
    native_id: &'a str,
    path: &'a str,
    delivered: bool,
    steps: Vec<Value>,
    recorded: HashSet<String>,
    surfaced: HashSet<String>,
}

impl Attempt<'_> {
    fn commit(&self, ctx: &mut Turn<'_>) -> Result<()> {
        ctx.save(self.keeper, self.keeper.start(), &self.checkpoint)
    }

    async fn follow(
        &mut self,
        ctx: &mut Turn<'_>,
        mut events: Events,
        mut answered: PromptAnswers,
        mut ended: bool,
        admission: Result<()>,
    ) -> Result<()> {
        let mut failure = None;
        let mut failure_retry_after = None;
        let mut stopped = false;
        let mut stale = false;
        while !ended {
            let waited = {
                let flush_due = commit_due(ctx.sink.view().commit_due);
                let steering = &mut ctx.steering;
                tokio::select! {
                    event = events.next() => Waited::Event(event),
                    _ = flush_due => Waited::Flush,
                    _ = answered.next() => Waited::Answer,
                    steer = next_steer(steering) => Waited::Steer(Box::new(steer)),
                }
            };
            let event = match waited {
                Waited::Event(event) => event,
                Waited::Flush => {
                    self.commit(ctx)?;
                    continue;
                }
                Waited::Answer => {
                    self.commit(ctx)?;
                    self.reconcile(ctx).await?;
                    continue;
                }
                Waited::Steer(steer) => {
                    self.steer(ctx, *steer).await?;
                    continue;
                }
            };
            let Some(Ok(event)) = event else {
                events = subscribe(self.endpoint).await.map_err(|error| {
                    anyhow!("OpenCode stopped streaming this chat's events: {error}")
                })?;
                let (projection, _) = self.reconcile(ctx).await?;
                self.delivered |= self.holds_prompt(&projection)?;
                ended = self.idle().await? && !self.settle_steers(ctx).await?;
                continue;
            };
            let kind = event["type"].as_str().unwrap_or_default();
            let data = &event["data"];
            match fold(&mut self.steps, self.native_id, &event) {
                Some(Folded::Text { part, delta }) => ctx.sink.write(Write::Text {
                    part_id: &part,
                    delta,
                }),
                Some(Folded::Step(index)) => {
                    if kind == "session.step.started" && self.checkpoint.retry.take().is_some() {
                        self.commit(ctx)?;
                        ctx.sink.report(Report::RetryCleared);
                    }
                    for (part, _) in projected_parts(&self.steps[index]) {
                        ctx.sink.upsert(part);
                    }
                }
                None if kind == "session.inbox.delivered" => {
                    let inbox = data["inboxID"].as_str();
                    if inbox == Some(self.checkpoint.prompt_id.as_str()) {
                        self.delivered = true;
                        stale = true;
                    } else if let Some(index) = self
                        .checkpoint
                        .steers
                        .iter()
                        .position(|steer| inbox == Some(steer_inbox_id(&steer.id).as_str()))
                    {
                        let steer = self.checkpoint.steers.remove(index);
                        ctx.sink.steer(SteerFate::Delivered(&steer));
                        self.commit(ctx)?;
                        stale = true;
                    }
                }
                None if data["sessionID"].as_str() == Some(self.native_id)
                    && matches!(
                        kind,
                        "session.execution.succeeded"
                            | "session.execution.failed"
                            | "session.execution.interrupted"
                    ) =>
                {
                    ended = self.finished(ctx).await? && !self.settle_steers(ctx).await?;
                    if ended {
                        failure = data.get("error").map(|error| {
                            let kind = failure_kind(self.native_id, ctx.model.as_deref(), error);
                            (kind, error_text(error))
                        });
                        failure_retry_after = data.get("error").and_then(error_retry_after_ms);
                        stopped = kind == "session.execution.interrupted";
                    }
                }
                None if kind == "session.step.failed" => stale = false,
                None if kind == "session.retry.scheduled"
                    && data["sessionID"].as_str() == Some(self.native_id) =>
                {
                    self.checkpoint.retry = Some(data.clone());
                    self.commit(ctx)?;
                    stale = true;
                }
                None => {
                    stale |= event.get("durable").is_some()
                        || kind.starts_with("permission.")
                        || kind.starts_with("form.");
                }
            }
            if stale && Pin::new(&mut events).peek().now_or_never().is_none() {
                self.reconcile(ctx).await?;
                stale = false;
            }
            ctx.maybe_save(self.keeper, self.keeper.start(), &self.checkpoint);
        }
        self.steps.clear();
        self.checkpoint.retry = None;
        for read in 0..FINAL_READS {
            if read > 0 {
                tokio::time::sleep(system::clock::paced(Duration::from_millis(100))).await;
            }
            let (projection, answered) = self.reconcile(ctx).await?;
            let delivered = self.holds_prompt(&projection)?;
            let outcome = projection
                .pointer("/data/info/outcome")
                .and_then(Value::as_str);
            if delivered
                && answered
                && (stopped || matches!(outcome, Some("succeeded" | "interrupted")))
            {
                ctx.sink.record(Record::Delivery(DeliveryState::Accepted))?;
                ctx.sink.report(Report::FinalTextTail);
                return Ok(());
            }
            if let (true, Some((kind, message))) = (delivered, &failure) {
                ctx.sink.report(Report::NativeRetryExhausted);
                if let Some(wait) = failure_retry_after {
                    let mut resets = ctx.sink.view().usage_resets.clone();
                    resets.model = Some(system::now_ms().saturating_add(wait));
                    ctx.sink.report(Report::UsageResets(resets));
                }
                ctx.sink.report(Report::Failed {
                    kind,
                    message: message.clone(),
                });
                return Err(anyhow!("OpenCode V2: {message}"));
            }
        }
        admission?;
        Err(anyhow!(
            "OpenCode V2 became idle without completing this prompt"
        ))
    }

    async fn steer(&mut self, ctx: &mut Turn<'_>, steer: SteerMessage) -> Result<()> {
        if ctx
            .sink
            .pending_steer(PendingSteer::Id(&steer.id))
            .is_none()
        {
            return Ok(());
        }
        if self.endpoint.legacy_v2_api {
            ctx.sink.steer(SteerFate::Released(&steer.id));
            return Ok(());
        }
        let inbox_id = steer_inbox_id(&steer.id);
        let body = json!({"id":inbox_id,"text":steer.text});
        // Checkpoint must succeed before posting so a restart mid-POST still holds and reconciles
        // the steer instead of letting the queue send it a second time.
        self.checkpoint.steers.push(steer.clone());
        if let Err(error) = self.commit(ctx) {
            self.checkpoint
                .steers
                .retain(|candidate| candidate.id != steer.id);
            ctx.sink.steer(SteerFate::Released(&steer.id));
            return Err(error);
        }
        match post_steer(self.endpoint, &format!("{}/prompt", self.path), &body).await {
            PostSteer::Admitted => {}
            PostSteer::Rejected(error) => {
                eprintln!(
                    "orx up: OpenCode rejected steer {inbox_id} for chat {}: {error:#}",
                    ctx.session_id
                );
                self.checkpoint
                    .steers
                    .retain(|candidate| candidate.id != steer.id);
                ctx.sink.steer(SteerFate::Released(&steer.id));
                self.commit(ctx)?;
            }
            PostSteer::Uncertain(error) => {
                eprintln!(
                    "orx up: OpenCode may not have taken steer {inbox_id} for chat {}: {error:#}",
                    ctx.session_id
                );
            }
        }
        Ok(())
    }

    async fn settle_steers(&mut self, ctx: &mut Turn<'_>) -> Result<bool> {
        if self.checkpoint.steers.is_empty() {
            return Ok(false);
        }
        let mut deleted = Vec::with_capacity(self.checkpoint.steers.len());
        for steer in &self.checkpoint.steers {
            let path = format!("{}/inbox/{}", self.path, steer_inbox_id(&steer.id));
            deleted.push(delete(self.endpoint, &path).await);
        }
        let inbox_ids: Result<HashSet<String>> = async {
            let inbox = get(self.endpoint, &format!("{}/inbox", self.path)).await?;
            Ok(inbox["data"]
                .as_array()
                .ok_or_else(|| anyhow!("OpenCode V2 inbox response is invalid"))?
                .iter()
                .filter_map(|item| item["id"].as_str().map(str::to_owned))
                .collect())
        }
        .await;
        let exported_ids: Result<HashSet<String>> = async {
            let projection =
                get(self.endpoint, &self.endpoint.v2_export_path(self.native_id)).await?;
            Ok(messages(&projection)?
                .iter()
                .filter_map(|message| message["id"].as_str().map(str::to_owned))
                .collect())
        }
        .await;

        let mut delivered = false;
        let mut unresolved_error = None;
        let mut retained_to_forget: Vec<(String, String)> = Vec::new();
        for (steer, cancelled) in std::mem::take(&mut self.checkpoint.steers)
            .into_iter()
            .zip(deleted)
        {
            let inbox_id = steer_inbox_id(&steer.id);
            let in_export = exported_ids.as_ref().map(|ids| ids.contains(&inbox_id));
            let in_inbox = inbox_ids.as_ref().map(|ids| ids.contains(&inbox_id));
            match (in_export, in_inbox, cancelled) {
                (Ok(true), _, _) => {
                    ctx.sink.steer(SteerFate::Delivered(&steer));
                    delivered = true;
                }
                (_, _, Ok(true)) | (Ok(false), Ok(false), _) => {
                    ctx.sink.steer(SteerFate::Released(&steer.id));
                }
                (Ok(false), Ok(true), cancel_result) => {
                    if let Err(error) = cancel_result {
                        eprintln!(
                            "orx up: OpenCode kept steer {inbox_id} in its inbox for chat {}: {error:#}",
                            ctx.session_id
                        );
                    }
                    let warning = format!(
                        "OpenCode kept a steered message in its inbox and could not cancel it; it will run on the next turn: \"{}\"",
                        steer.display
                    );
                    ctx.sink.write(Write::Error(warning.clone()));
                    retained_to_forget.push((steer.id, warning));
                }
                (export_res, inbox_res, cancel_res) => {
                    let cause = export_res
                        .err()
                        .or_else(|| inbox_res.err())
                        .or_else(|| cancel_res.as_ref().err())
                        .map(|error| format!("{error:#}"))
                        .unwrap_or_else(|| "unknown error".into());
                    eprintln!(
                        "orx up: could not confirm OpenCode steer {inbox_id} for chat {}: {cause}",
                        ctx.session_id
                    );
                    ctx.sink.steer(SteerFate::Delivered(&steer));
                    ctx.sink.write(Write::Error(format!(
                        "OpenCode did not confirm whether this steering message was delivered ({cause})"
                    )));
                    unresolved_error = Some(cause);
                }
            }
        }
        if let Err(error) = self.commit(ctx) {
            for (id, warning) in retained_to_forget {
                let _ = ctx.sink.block_steer(&id, &warning);
            }
            return Err(error);
        }
        for (id, _) in retained_to_forget {
            ctx.sink.steer(SteerFate::Forgotten(&id));
        }
        if let Some(cause) = unresolved_error {
            return Err(anyhow!(
                "Could not confirm OpenCode steering status: {cause}"
            ));
        }
        Ok(delivered && !self.idle().await?)
    }

    async fn reconcile(&mut self, ctx: &mut Turn<'_>) -> Result<(Value, bool)> {
        let projection = get(self.endpoint, &self.endpoint.v2_export_path(self.native_id)).await?;
        let exported = messages(&projection)?;
        let mut recorded_steer = false;
        let mut idx = 0;
        while idx < self.checkpoint.steers.len() {
            let inbox_id = steer_inbox_id(&self.checkpoint.steers[idx].id);
            if exported
                .iter()
                .any(|message| message["id"].as_str() == Some(inbox_id.as_str()))
            {
                let steer = self.checkpoint.steers.remove(idx);
                ctx.sink.steer(SteerFate::Delivered(&steer));
                recorded_steer = true;
            } else {
                idx += 1;
            }
        }
        self.steps.retain(|step| {
            !exported.iter().any(|message| {
                message["id"] == step["id"]
                    && message
                        .pointer("/time/completed")
                        .is_some_and(|time| !time.is_null())
            })
        });
        let mut current: Vec<Value> = exported
            .iter()
            .skip_while(|message| message["id"].as_str() != Some(&self.checkpoint.prompt_id))
            .skip(1)
            .cloned()
            .collect();
        for step in &self.steps {
            match current
                .iter_mut()
                .find(|message| message["id"] == step["id"])
            {
                Some(message) => *message = step.clone(),
                None => current.push(step.clone()),
            }
        }
        let retry_ended = self.checkpoint.retry.as_ref().is_some_and(|retry| {
            exported.iter().any(|message| {
                message["id"] == retry["assistantMessageID"]
                    && message.get("retry").is_none_or(Value::is_null)
            })
        });
        if retry_ended {
            self.checkpoint.retry = None;
        }
        if let Some(retry) = &self.checkpoint.retry {
            match current
                .iter_mut()
                .find(|message| message["id"] == retry["assistantMessageID"])
            {
                Some(message) => message["retry"] = retry.clone(),
                None => current.push(json!({
                    "id": retry["assistantMessageID"], "type": "assistant", "retry": retry,
                })),
            }
        }
        let answered = merge_projection(
            ctx,
            self.endpoint,
            self.native_id,
            &current,
            &mut self.recorded,
        )
        .await?;
        if self.holds_prompt(&projection)? && ctx.sink.view().delivery != DeliveryState::Accepted {
            ctx.sink.record(Record::Delivery(DeliveryState::Accepted))?;
        }
        let surfaced = self.surfaced.len();
        prompts(ctx, self.endpoint, self.path, &mut self.surfaced).await?;
        if self.surfaced.len() > surfaced || recorded_steer || retry_ended {
            self.commit(ctx)?;
        }
        Ok((projection, answered))
    }

    fn holds_prompt(&self, projection: &Value) -> Result<bool> {
        Ok(messages(projection)?
            .iter()
            .any(|message| message["id"].as_str() == Some(self.checkpoint.prompt_id.as_str())))
    }

    async fn finished(&mut self, ctx: &mut Turn<'_>) -> Result<bool> {
        if self.delivered {
            return Ok(true);
        }
        if self.queued().await? {
            return Ok(false);
        }
        let (projection, _) = self.reconcile(ctx).await?;
        Ok(!self.holds_prompt(&projection)?)
    }

    async fn queued(&self) -> Result<bool> {
        let inbox = get(self.endpoint, &format!("{}/inbox", self.path)).await?;
        Ok(inbox["data"]
            .as_array()
            .ok_or_else(|| anyhow!("OpenCode V2 inbox response is invalid"))?
            .iter()
            .any(|item| item["id"].as_str() == Some(self.checkpoint.prompt_id.as_str())))
    }

    async fn idle(&self) -> Result<bool> {
        let active = get(self.endpoint, "/api/session/active").await?;
        let running = active["data"]
            .as_object()
            .ok_or_else(|| anyhow!("OpenCode V2 active response is invalid"))?
            .contains_key(self.native_id);
        Ok(!running && !self.queued().await?)
    }
}

fn launch(ctx: &Turn<'_>) -> Launch {
    Launch {
        project_id: ctx.input.project_id.clone(),
        events: ctx.input.events.clone(),
        skills_fingerprint: ctx.input.skills_fingerprint,
        tools: ctx.input.tools.clone(),
        permission_mode: ctx.input.permission_mode,
    }
}

fn persist_native_session_id(ctx: &mut Turn<'_>, id: &str) -> Result<()> {
    ctx.sink.record(Record::NativeSession(Some(id)))?;
    ctx.input.native_session_id = Some(id.to_string());
    Ok(())
}

pub(super) async fn run(input: TurnInput, sink: &mut dyn TurnHost) -> TurnResult {
    let mut ctx = Turn::begin(&crate::process::native::SPEC, input, sink, ());
    let result = run_turn(&mut ctx).await;
    ctx.finish(result)
}

pub(super) async fn interrupt(
    session_id: &str,
    native_session_id: Option<&str>,
    steers: &[String],
) -> InterruptOutcome {
    match native_session_id {
        Some(native_id) => host().interrupt(session_id, native_id, steers).await,
        None => InterruptOutcome::default(),
    }
}

async fn run_turn(ctx: &mut Turn<'_>) -> Result<()> {
    let _in_use = crate::process::IN_USE.read().await;
    host().release_resume(&ctx.session_id).await;
    if let Some(resume) = ctx.resume.take() {
        return resume_turn(ctx, resume).await;
    }
    ctx.sink.record(Record::StalePrompts)?;

    let native_session = match ctx.native_session_id.clone() {
        Some(id) => tokio::task::spawn_blocking(move || super::process::opencode_session(&id))
            .await
            .map_err(|error| anyhow!("OpenCode session lookup failed: {error}"))??,
        None => None,
    };
    let agent_home = native_session
        .as_ref()
        .map(|session| session.agent_home)
        .unwrap_or(AgentHome::Isolated);
    if ctx.native_session_id.is_some() && native_session.is_none() {
        if let Some(recovery) = ctx.sink.replay("OpenCode")? {
            ctx.text = format!("{recovery}\n\n{}", ctx.text);
        }
        ctx.native_session_id = None;
    }

    let binary = resolve_binary().await?;
    let database = match native_session {
        Some(session) => session.path,
        None => super::process::prepare_opencode(agent_home)?,
    };
    ensure_runtime(ctx, agent_home, binary, database).await?;
    let (endpoint, keeper) = host()
        .server_for(&ctx.session_id)
        .await
        .ok_or_else(|| anyhow!("OpenCode stopped during setup"))?;
    let mut model = ctx
        .model
        .as_deref()
        .and_then(|id| id.split_once('/'))
        .map(|(provider, id)| json!({"providerID":provider,"id":id}));
    if let (Some(model), Some(variant)) = (
        model.as_mut(),
        opencode_variant(ctx.reasoning_level.as_deref()),
    ) {
        model["variant"] = json!(variant);
    }
    let native_id = if let Some(id) = &ctx.native_session_id {
        get(&endpoint, &format!("/api/session/{id}")).await?;
        id.clone()
    } else {
        let directory = ctx.events.workdir()?;
        let mut body =
            json!({"agent":opencode_agent(ctx.plan_mode),"location":{"directory":directory}});
        if let Some(model) = &model {
            body["model"] = model.clone();
        }
        let session: Value = endpoint
            .client
            .post(format!("{}/api/session", endpoint.base_url))
            .json(&body)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let id = session
            .pointer("/data/id")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("OpenCode V2 session response has no id"))?
            .to_owned();
        persist_native_session_id(ctx, &id)?;
        id
    };
    let path = format!("/api/session/{native_id}");
    post(
        &endpoint,
        &format!("{path}/agent"),
        &json!({"agent":opencode_agent(ctx.plan_mode)}),
    )
    .await?;
    if let Some(model) = model {
        post(&endpoint, &format!("{path}/model"), &json!({"model":model})).await?;
    }
    let events = subscribe(&endpoint).await?;
    let checkpoint = Checkpoint {
        prompt_id: format!("msg_{}", uuid::Uuid::new_v4().simple()),
        steers: Vec::new(),
        retry: None,
    };
    ctx.sink.record(Record::Delivery(DeliveryState::Unknown))?;
    // A transport failure can follow durable admission. Never replay this POST.
    let admission = post(
        &endpoint,
        &format!("{path}/prompt"),
        &json!({"id":checkpoint.prompt_id,"text":ctx.text}),
    )
    .await;
    if admission.is_ok() {
        ctx.sink.record(Record::Delivery(DeliveryState::Accepted))?;
    }
    let mut turn = Attempt {
        endpoint: &endpoint,
        keeper: &keeper,
        checkpoint,
        native_id: &native_id,
        path: &path,
        delivered: false,
        steps: Vec::new(),
        recorded: HashSet::new(),
        surfaced: HashSet::new(),
    };
    turn.commit(ctx)?;
    let answered = ctx.sink.answers();
    turn.reconcile(ctx).await?;
    let ended = admission.is_err() && turn.idle().await?;
    let outcome = turn.follow(ctx, events, answered, ended, admission).await;
    if outcome.is_err() && !keeper_client::handing_off() {
        let _ = turn.settle_steers(ctx).await;
    }
    outcome
}

pub(super) async fn compact(
    input: CompactInput,
    events: Arc<dyn SessionHost>,
) -> Result<CompactOutcome> {
    let Some(native_id) = input.native_session_id.as_deref() else {
        return Ok(CompactOutcome::Fallback);
    };
    let launch = Launch {
        project_id: input.project_id.clone(),
        events,
        skills_fingerprint: input.skills_fingerprint,
        tools: input.tools.clone(),
        permission_mode: input.permission_mode,
    };
    host()
        .compact(
            &launch,
            &input.session_id,
            native_id,
            input.model.as_deref(),
        )
        .await?;
    Ok(CompactOutcome::Native)
}

pub(super) async fn compact_ready(
    session_id: &str,
    model: Option<&str>,
    native_session_id: Option<&str>,
) -> Result<()> {
    if model.is_none_or(|model| model.trim().is_empty())
        && (native_session_id.is_none() || host().resident_model(session_id).await.is_none())
    {
        return Err(anyhow!(
            "Select an OpenCode model before compacting this chat"
        ));
    }
    Ok(())
}
