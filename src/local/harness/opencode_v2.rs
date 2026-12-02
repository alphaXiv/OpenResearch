//! V2 admits prompts before execution finishes. Its export holds finished steps; the event
//! stream carries the step in flight.
use std::pin::Pin;

use futures::stream::BoxStream;
use futures::{FutureExt, StreamExt, TryStreamExt};

use serde::{Deserialize, Serialize};

use super::*;
use crate::error::Context;
use crate::keep::KeptHandle;
use crate::local::chat::Resume;
use crate::local::harness::{next_steer, SteerMessage};
use crate::local::opencode::{steer_inbox_id, AgentEndpoint};

async fn get(endpoint: &AgentEndpoint, path: &str) -> Result<Value> {
    Ok(endpoint
        .client
        .get(format!("{}{path}", endpoint.base_url))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?)
}

async fn post(endpoint: &AgentEndpoint, path: &str, body: &Value) -> Result<()> {
    endpoint
        .client
        .post(format!("{}{path}", endpoint.base_url))
        .json(body)
        .send()
        .await?
        .error_for_status()?;
    Ok(())
}

enum PostSteer {
    Admitted,
    Rejected(crate::error::Error),
    Uncertain(crate::error::Error),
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
                // A 4xx response rejected the steer before admitting it into OpenCode's inbox.
                Err(error) if status.is_client_error() => PostSteer::Rejected(error.into()),
                Err(error) => PostSteer::Uncertain(error.into()),
            }
        }
        Err(error) => PostSteer::Uncertain(error.into()),
    }
}

/// Deletes what `path` names. `Ok(true)` means OpenCode removed a waiting entry; `Ok(false)` means
/// it was already absent (404).
async fn delete(endpoint: &AgentEndpoint, path: &str) -> Result<bool> {
    let response = endpoint
        .client
        .delete(format!("{}{path}", endpoint.base_url))
        .send()
        .await?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(false);
    }
    response.error_for_status()?;
    Ok(true)
}

async fn reply_permission(endpoint: &AgentEndpoint, path: &str, decision: &str) -> Result<()> {
    let body = if endpoint.legacy_v2_api {
        json!({"reply":decision})
    } else {
        json!({"decision":decision})
    };
    post(endpoint, path, &body).await
}

fn permission_card(request: &Value, id: &str) -> WirePrompt {
    let mut input = request["metadata"]["input"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    let resources = request["resources"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join("\n");
    if !resources.is_empty()
        && !["command", "cmd", "filePath", "file_path", "path"]
            .iter()
            .any(|key| input.get(*key).and_then(Value::as_str).is_some())
    {
        let key = if request["action"] == "shell" {
            "command"
        } else {
            "path"
        };
        input.insert(key.into(), json!(resources));
    }
    WirePrompt {
        kind: "permission".into(),
        native_id: Some(id.into()),
        tool: request["action"].as_str().map(str::to_owned),
        tool_input: Some(Value::Object(input)),
        header: request["message"].as_str().map(str::to_owned),
        ..Default::default()
    }
}

pub(super) async fn run_turn(
    ctx: &mut TurnCtx,
    store: NativeStore,
    binary: crate::local::opencode::ResolvedBinary,
    database: PathBuf,
) -> Result<()> {
    ensure_runtime(ctx, store, binary, database).await?;
    let (endpoint, keeper) = ctx
        .host
        .opencode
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
        // The folder the turn prepared: the worktree, or the project's checkout without one.
        let (project, session_id) = (ctx.project.clone(), ctx.session_id.clone());
        let directory = tokio::task::spawn_blocking(move || {
            crate::local::git::ensure_session_worktree(
                &crate::store::Store::open()?,
                &project,
                &session_id,
            )
        })
        .await
        .map_err(|error| anyhow!("worktree task failed: {error}"))??;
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
        ctx.persist_native_session_id(&id)?;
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
    };
    ctx.persist_delivery(DeliveryState::Unknown)?;
    // A transport failure can follow durable admission. Never replay this POST.
    let admission = post(
        &endpoint,
        &format!("{path}/prompt"),
        &json!({"id":checkpoint.prompt_id,"text":ctx.text}),
    )
    .await;
    if admission.is_ok() {
        ctx.persist_delivery(DeliveryState::Accepted)?;
    }
    let mut turn = Turn {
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
    let answered = ctx.host.prompt_answered.subscribe();
    turn.reconcile(ctx).await?;
    // A rejected prompt starts no execution, so no event would ever end this wait.
    let ended = admission.is_err() && turn.idle().await?;
    let outcome = turn.follow(ctx, events, answered, ended, admission).await;
    if outcome.is_err() && !crate::keep::handing_off() {
        let _ = turn.settle_steers(ctx).await;
    }
    outcome
}

/// What a turn checkpoints beside its transcript; the export and the pending requests hold the
/// rest.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Checkpoint {
    prompt_id: String,
    /// Steers posted to OpenCode's inbox and not yet settled, so a restart still holds and reconciles them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    steers: Vec<SteerMessage>,
}

/// Goes on with a turn a previous server left running on this chat's kept server: its prompt's
/// place in the export marks which messages are the turn's, and the transcript's cards are the
/// requests already surfaced.
pub(super) async fn resume_turn(ctx: &mut TurnCtx, resume: Resume) -> Result<()> {
    let (endpoint, keeper) = ctx
        .host
        .opencode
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
        match ctx.host.hold_steers(&ctx.session_id, saved_steers) {
            Ok(held) => checkpoint.steers = held,
            Err(error) => eprintln!(
                "orx up: could not hold the steers turn {} sent before the restart: {error:#}",
                ctx.turn_id
            ),
        }
    }
    let path = format!("/api/session/{native_id}");
    // Subscribed before reading back, so nothing between the two is missed.
    let events = subscribe(&endpoint).await?;
    let surfaced = ctx
        .assistant
        .parts
        .iter()
        .filter_map(|part| part.prompt.as_ref()?.native_id.clone())
        .collect();
    let mut turn = Turn {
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
    let answered = ctx.host.prompt_answered.subscribe();
    // The stream no longer carries the delivery a previous server may have seen.
    let (projection, _) = turn.reconcile(ctx).await?;
    turn.delivered = turn.holds_prompt(&projection)?;
    let ended = turn.idle().await? && !turn.settle_steers(ctx).await?;
    let outcome = turn.follow(ctx, events, answered, ended, Ok(())).await;
    if outcome.is_err() && !crate::keep::handing_off() {
        let _ = turn.settle_steers(ctx).await;
    }
    outcome
}

const FINAL_READS: usize = 3;

/// OpenCode's event bus. Text deltas and the step in flight reach only this stream; the export
/// gains an assistant message when its step ends.
async fn subscribe(endpoint: &AgentEndpoint) -> Result<Events> {
    use tokio::io::AsyncBufReadExt;
    let response = endpoint
        .client
        .get(format!("{}/api/event", endpoint.base_url))
        .send()
        .await?
        .error_for_status()?;
    let body = response.bytes_stream().map_err(std::io::Error::other);
    let lines = tokio::io::BufReader::new(tokio_util::io::StreamReader::new(body)).lines();
    let events = futures::stream::try_unfold(lines, |mut lines| async move {
        while let Some(line) = lines.next_line().await? {
            if let Some(data) = line.strip_prefix("data:") {
                let event: Value = serde_json::from_str(data.trim())
                    .with_context(|| format!("OpenCode sent an unreadable event: {data}"))?;
                return Ok(Some((event, lines)));
            }
        }
        Ok(None)
    });
    let mut events = events.boxed().peekable();
    // Headers can precede the feed's registration; an event before then is not delivered.
    let connected = tokio::time::timeout(Duration::from_secs(10), events.next())
        .await
        .map_err(|_| anyhow!("OpenCode's event stream did not confirm the connection"))?;
    match connected {
        Some(Ok(event)) if event["type"] == "server.connected" => Ok(events),
        _ => Err(anyhow!(
            "OpenCode's event stream did not begin with a connection"
        )),
    }
}

/// What an event changed in the steps in flight.
enum Folded<'a> {
    Text { part: String, delta: &'a str },
    Step(usize),
}

/// Folds this session's step events into the export's assistant message shape, so the step in
/// flight renders with the part ids the export will give it.
fn fold<'a>(steps: &mut Vec<Value>, native_id: &str, event: &'a Value) -> Option<Folded<'a>> {
    let data = &event["data"];
    if data["sessionID"].as_str() != Some(native_id) {
        return None;
    }
    let id = data["assistantMessageID"].as_str()?;
    let kind = event["type"].as_str()?.strip_prefix("session.")?;
    if kind == "step.started" {
        steps.retain(|step| step["id"] != id);
        steps.push(json!({
            "id": id, "type": "assistant", "agent": data["agent"], "model": data["model"],
            "content": [],
        }));
        return Some(Folded::Step(steps.len() - 1));
    }
    let index = steps.iter().position(|step| step["id"] == id)?;
    let content = steps[index]["content"].as_array_mut()?;
    let (block, event_kind) = kind.split_once('.')?;
    if let ("text" | "reasoning", "started") = (block, event_kind) {
        content.push(json!({"type": block, "text": ""}));
        return Some(Folded::Step(index));
    }
    if let "text" | "reasoning" = block {
        let ordinal = data["ordinal"].as_u64()? as usize;
        let (position, entry) = content
            .iter_mut()
            .enumerate()
            .filter(|(_, entry)| entry["type"] == block)
            .nth(ordinal)?;
        return match event_kind {
            "delta" => {
                let delta = data["delta"].as_str()?;
                let text = entry["text"].as_str().unwrap_or_default();
                entry["text"] = json!(format!("{text}{delta}"));
                Some(Folded::Text {
                    part: format!("{id}:{position}"),
                    delta,
                })
            }
            "ended" => {
                entry["text"] = data["text"].clone();
                Some(Folded::Step(index))
            }
            _ => None,
        };
    }
    let call = data["id"].as_str()?;
    if kind == "tool.input.started" {
        content.push(json!({
            "type": "tool", "id": call, "name": data["name"],
            "state": {"status": "streaming", "input": ""},
        }));
        return Some(Folded::Step(index));
    }
    let tool = content
        .iter_mut()
        .find(|entry| entry["type"] == "tool" && entry["id"] == call)?;
    let state = &mut tool["state"];
    match kind {
        "tool.input.delta" => {
            let input = state["input"].as_str().unwrap_or_default();
            state["input"] = json!(format!("{input}{}", data["delta"].as_str()?));
        }
        "tool.called" => *state = json!({"status": "running", "input": data["input"]}),
        "tool.progress" => state["metadata"] = data["metadata"].clone(),
        "tool.success" | "tool.failed" => {
            let input = state["input"].take();
            *state = json!({
                "status": if kind == "tool.success" { "completed" } else { "error" },
                "input": input, "content": data["content"], "metadata": data["metadata"],
            });
            if let Some(error) = data.get("error") {
                state["error"] = error.clone();
            }
        }
        _ => return None,
    }
    Some(Folded::Step(index))
}

type Events = futures::stream::Peekable<BoxStream<'static, Result<Value>>>;

enum Waited {
    Event(Option<Result<Value>>),
    Flush,
    Answer(std::result::Result<String, tokio::sync::broadcast::error::RecvError>),
    Steer(SteerMessage),
}

/// One prompt's view of its session: the export for finished steps, `steps` for those in flight.
struct Turn<'a> {
    endpoint: &'a AgentEndpoint,
    /// The server's keeper, which the turn checkpoints against.
    keeper: &'a KeptHandle,
    checkpoint: Checkpoint,
    native_id: &'a str,
    path: &'a str,
    /// Whether the event stream has said OpenCode took the prompt out of its inbox to run it.
    delivered: bool,
    steps: Vec<Value>,
    recorded: HashSet<String>,
    surfaced: HashSet<String>,
}

impl Turn<'_> {
    /// Commits the transcript with the turn's checkpoint. The server's own output carries
    /// nothing a turn applies, so the checkpoint sits where this attachment's output starts.
    fn commit(&self, ctx: &mut TurnCtx) -> Result<()> {
        ctx.flush_at(self.keeper, self.keeper.start(), &self.checkpoint)
    }

    /// Follows the session's events until the prompt's execution ends, then reads its outcome.
    async fn follow(
        &mut self,
        ctx: &mut TurnCtx,
        mut events: Events,
        mut answered: tokio::sync::broadcast::Receiver<String>,
        mut ended: bool,
        admission: Result<()>,
    ) -> Result<()> {
        let mut failure = None;
        let mut failure_retry_after = None;
        let mut stopped = false;
        let mut stale = false;
        while !ended {
            let waited = {
                let flush_due = ctx.flush_due();
                let steering = &mut ctx.steering;
                tokio::select! {
                    event = events.next() => Waited::Event(event),
                    _ = flush_due => Waited::Flush,
                    answer = answered.recv() => Waited::Answer(answer),
                    steer = next_steer(steering) => Waited::Steer(steer),
                }
            };
            let event = match waited {
                Waited::Event(event) => event,
                Waited::Flush => {
                    self.commit(ctx)?;
                    continue;
                }
                Waited::Answer(answer) => {
                    // A local answer can activate a conditional form field; the card is resolved
                    // only after the harness replies, so adopt it before looking again.
                    if !matches!(&answer, Ok(session) if *session != ctx.session_id) {
                        self.commit(ctx)?;
                        self.reconcile(ctx).await?;
                    }
                    continue;
                }
                Waited::Steer(steer) => {
                    self.steer(ctx, steer).await?;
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
                Some(Folded::Text { part, delta }) => ctx.append_part_text(&part, delta),
                Some(Folded::Step(index)) => {
                    for (part, _) in projected_parts(&self.steps[index]) {
                        ctx.upsert_part(part);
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
                        ctx.record_steer(&steer);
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
                        failure = data.get("error").map(error_text);
                        failure_retry_after = data.get("error").and_then(error_retry_after_ms);
                        stopped = kind == "session.execution.interrupted";
                    }
                }
                // A failed step is only terminal once no retry follows, which the next event says.
                None if kind == "session.step.failed" => stale = false,
                None => {
                    stale |= event.get("durable").is_some()
                        || kind == "session.retry.scheduled"
                        || kind.starts_with("permission.")
                        || kind.starts_with("form.");
                }
            }
            if stale && Pin::new(&mut events).peek().now_or_never().is_none() {
                self.reconcile(ctx).await?;
                stale = false;
            }
            ctx.maybe_flush_at(self.keeper, self.keeper.start(), &self.checkpoint);
        }
        self.steps.clear();
        for read in 0..FINAL_READS {
            // The export can trail the event that ended the execution.
            if read > 0 {
                tokio::time::sleep(crate::config::paced(Duration::from_millis(100))).await;
            }
            let (projection, answered) = self.reconcile(ctx).await?;
            let delivered = self.holds_prompt(&projection)?;
            let outcome = projection
                .pointer("/data/info/outcome")
                .and_then(Value::as_str);
            // Declining a permission or question interrupts the execution without an export outcome.
            if delivered
                && answered
                && (stopped || matches!(outcome, Some("succeeded" | "interrupted")))
            {
                ctx.persist_delivery(DeliveryState::Accepted)?;
                ctx.mark_final_text_tail();
                return Ok(());
            }
            if let (true, Some(message)) = (delivered, &failure) {
                // Failures before a step (e.g. an unavailable model) leave no assistant message.
                ctx.mark_native_retry_exhausted();
                if let Some(wait) = failure_retry_after {
                    ctx.mark_usage_reset_at(crate::store::now_ms() + wait);
                }
                ctx.mark_terminal_failure("opencode_terminal", message);
                return Err(anyhow!("OpenCode V2: {message}"));
            }
        }
        admission?;
        Err(anyhow!(
            "OpenCode V2 became idle without completing this prompt"
        ))
    }

    /// Hands `steer` to the running execution, which reads it at its next step. An inbox
    /// OpenCode refuses sends it back to orx's queue.
    async fn steer(&mut self, ctx: &mut TurnCtx, steer: SteerMessage) -> Result<()> {
        if !ctx.host.steer_pending(&ctx.session_id, &steer.id) {
            return Ok(());
        }
        if self.endpoint.legacy_v2_api {
            ctx.host.release_steer(&ctx.session_id, &steer.id);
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
            ctx.host.release_steer(&ctx.session_id, &steer.id);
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
                ctx.host.release_steer(&ctx.session_id, &steer.id);
                self.commit(ctx)?;
            }
            PostSteer::Uncertain(error) => {
                // A transport/5xx failure may still have admitted it; settle_steers inspects
                // both the export and the inbox before deciding.
                eprintln!(
                    "orx up: OpenCode may not have taken steer {inbox_id} for chat {}: {error:#}",
                    ctx.session_id
                );
            }
        }
        Ok(())
    }

    /// Settles the steers posted to an execution that ended: one OpenCode delivered joins the
    /// turn, one confirmed absent from both transcript and inbox goes back to orx's queue, and
    /// one still held in OpenCode's inbox is not requeued so it cannot run twice. Returns whether
    /// a delivered steer still runs, so the turn goes on with it.
    async fn settle_steers(&mut self, ctx: &mut TurnCtx) -> Result<bool> {
        if self.checkpoint.steers.is_empty() {
            return Ok(false);
        }
        // Cancel first so nothing new leaves the inbox while we inspect.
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
                    ctx.record_steer(&steer);
                    delivered = true;
                }
                // OpenCode 200-deleted the waiting entry before delivery, or neither its
                // transcript nor its inbox holds the steer (e.g. POST never reached OpenCode).
                (_, _, Ok(true)) | (Ok(false), Ok(false), _) => {
                    ctx.host.release_steer(&ctx.session_id, &steer.id);
                }
                // Cancel failed and the steer still sits in OpenCode's inbox: OpenCode will run it
                // on the next prompt, so do not requeue in orx and do not claim it already ran.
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
                    ctx.push_error(warning.clone());
                    retained_to_forget.push((steer.id, warning));
                }
                // Export or inbox could not be read and DELETE did not confirm removal:
                // resolve out of pending_steers so the chat never sticks on "Steering…" and never
                // runs the steer twice, and surface the uncertainty to the user.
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
                    ctx.record_steer(&steer);
                    ctx.push_error(format!(
                        "OpenCode did not confirm whether this steering message was delivered ({cause})"
                    ));
                    unresolved_error = Some(cause);
                }
            }
        }
        // Save warnings before consuming retained queue rows; if commit fails, durably block
        // those rows instead of losing the warning or letting the queue re-send them.
        if let Err(error) = self.commit(ctx) {
            for (id, warning) in retained_to_forget {
                let _ = ctx.host.block_stop_steer(&ctx.session_id, &id, &warning);
            }
            return Err(error);
        }
        for (id, _) in retained_to_forget {
            ctx.host.forget_steer(&ctx.session_id, &id);
        }
        if let Some(cause) = unresolved_error {
            return Err(anyhow!(
                "Could not confirm OpenCode steering status: {cause}"
            ));
        }
        Ok(delivered && !self.idle().await?)
    }

    /// Merges the export and the steps it does not hold yet, then surfaces pending requests.
    async fn reconcile(&mut self, ctx: &mut TurnCtx) -> Result<(Value, bool)> {
        let projection = get(self.endpoint, &self.endpoint.v2_export_path(self.native_id)).await?;
        let exported = messages(&projection)?;
        // Any checkpointed steer that already landed in OpenCode's transcript (e.g. while orx
        // restarted or while the SSE stream dropped) joins the turn before its queued copy can run.
        let mut recorded_steer = false;
        let mut idx = 0;
        while idx < self.checkpoint.steers.len() {
            let inbox_id = steer_inbox_id(&self.checkpoint.steers[idx].id);
            if exported
                .iter()
                .any(|message| message["id"].as_str() == Some(inbox_id.as_str()))
            {
                let steer = self.checkpoint.steers.remove(idx);
                ctx.record_steer(&steer);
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
        // The export orders steps by when they started but holds each only once it settles, so a
        // step OpenCode finalizes late, like one a stopped server left running, lands before this
        // prompt: only what follows the prompt is this turn's.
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
        let answered = merge_projection(
            ctx,
            self.endpoint,
            self.native_id,
            &current,
            &mut self.recorded,
        )
        .await?;
        if self.holds_prompt(&projection)? && ctx.delivery_state() != DeliveryState::Accepted {
            ctx.persist_delivery(DeliveryState::Accepted)?;
        }
        let surfaced = self.surfaced.len();
        prompts(ctx, self.endpoint, self.path, &mut self.surfaced).await?;
        // A card renders at once, and an answer orx gave is checkpointed after it was sent.
        if self.surfaced.len() > surfaced || recorded_steer {
            self.commit(ctx)?;
        }
        Ok((projection, answered))
    }

    fn holds_prompt(&self, projection: &Value) -> Result<bool> {
        Ok(messages(projection)?
            .iter()
            .any(|message| message["id"].as_str() == Some(self.checkpoint.prompt_id.as_str())))
    }

    /// Whether an execution's end is this prompt's. The export can hold the prompt before the
    /// stream has delivered an earlier execution's end, so only the stream's own order, or a
    /// prompt that never left the inbox's reach, says so.
    async fn finished(&mut self, ctx: &mut TurnCtx) -> Result<bool> {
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

async fn merge_projection(
    ctx: &mut TurnCtx,
    endpoint: &AgentEndpoint,
    native_id: &str,
    messages: &[Value],
    recorded: &mut HashSet<String>,
) -> Result<bool> {
    let mut answered = false;
    let mut latest_usage = None;
    let mut latest_retry = None;
    for message in messages.iter().filter(|m| m["type"] == "assistant") {
        if message.get("retry").is_none_or(Value::is_null)
            && message
                .pointer("/time/completed")
                .is_some_and(|value| !value.is_null())
        {
            if let Some(error) = message
                .get("error")
                .filter(|error| !error.is_null() && !is_interrupted_step(error))
            {
                let message = error_text(error);
                ctx.mark_native_retry_exhausted();
                if let Some(wait) = error_retry_after_ms(error) {
                    ctx.mark_usage_reset_at(crate::store::now_ms() + wait);
                }
                ctx.mark_terminal_failure("opencode_terminal", &message);
                return Err(anyhow!("OpenCode V2: {message}"));
            }
        }
        answered |= message
            .pointer("/time/completed")
            .is_some_and(|v| !v.is_null());
        record_message_usage(ctx, message, recorded);
        if let Some(used) = opencode_used_tokens(message.get("tokens")) {
            latest_usage = Some(ContextUsage {
                used_tokens: used,
                context_window: None,
                ..Default::default()
            });
        }
        latest_retry = message.get("retry").filter(|retry| !retry.is_null());
        let mut parts = projected_parts(message);
        for (part, content) in &mut parts {
            if content["type"] != "tool" || content["name"] != "subagent" {
                continue;
            }
            let Some(child_id) = content
                .pointer("/state/metadata/sessionID")
                .and_then(Value::as_str)
            else {
                continue;
            };
            let child = get(endpoint, &endpoint.v2_export_path(child_id)).await?;
            if child.pointer("/data/info/parentID").and_then(Value::as_str) != Some(native_id) {
                return Err(anyhow!("OpenCode returned an unrelated subagent session"));
            }
            let child_messages: Vec<_> = self::messages(&child)?
                .iter()
                .filter(|m| m["type"] == "assistant")
                .collect();
            for message in &child_messages {
                record_message_usage(ctx, message, recorded);
            }
            part.children = child_messages.into_iter().flat_map(wire_parts).collect();
        }
        for (part, _) in parts {
            ctx.upsert_part_raw(part);
        }
    }
    if let Some(retry) = latest_retry {
        ctx.show_retry_status(
            "native",
            &error_text(&retry["error"]),
            retry["attempt"].as_i64().unwrap_or(1),
            None,
            retry["at"].as_i64(),
        );
    } else {
        ctx.clear_retry_status();
    }
    if let Some(usage) = latest_usage {
        ctx.report_usage(usage);
    }
    Ok(answered)
}

/// A native step's own model (a sub-agent's included) once output proves it ran, and its tokens
/// once it completes; each state is recorded once.
fn record_message_usage(ctx: &TurnCtx, message: &Value, recorded: &mut HashSet<String>) {
    let Some(id) = message["id"].as_str() else {
        return;
    };
    let completed = message
        .pointer("/time/completed")
        .is_some_and(|time| !time.is_null());
    let ran = completed
        || message
            .pointer("/time/streamed")
            .is_some_and(|time| !time.is_null())
        || message["content"]
            .as_array()
            .is_some_and(|content| !content.is_empty());
    if !ran || !recorded.insert(format!("{id}:{completed}")) {
        return;
    }
    ctx.record_native_usage(
        id,
        message.pointer("/model/id").and_then(Value::as_str),
        message.pointer("/model/providerID").and_then(Value::as_str),
        message
            .get("tokens")
            .filter(|_| completed)
            .map(opencode_native_usage)
            .unwrap_or_default(),
        opencode_cost(message).filter(|_| completed),
    );
}

fn messages(projection: &Value) -> Result<&Vec<Value>> {
    projection
        .pointer("/data/messages")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("OpenCode V2 history response is invalid"))
}

/// How long the provider asked to wait before trying again, read from the same structured error
/// `error_text` reports.
fn error_retry_after_ms(error: &Value) -> Option<i64> {
    ["/data/retryAfterMs", "/retryAfterMs"]
        .into_iter()
        .find_map(|path| error.pointer(path).and_then(Value::as_i64))
        .filter(|ms| *ms >= 0)
}

fn error_text(error: &Value) -> String {
    error
        .get("message")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| error.to_string())
}

fn is_interrupted_step(error: &Value) -> bool {
    error["type"] == "aborted" && error["message"] == "Step interrupted"
}

fn wire_parts(message: &Value) -> Vec<WirePart> {
    projected_parts(message)
        .into_iter()
        .map(|(part, _)| part)
        .collect()
}

fn projected_parts(message: &Value) -> Vec<(WirePart, &Value)> {
    let Some(id) = message["id"].as_str() else {
        return Vec::new();
    };
    message["content"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(index, content)| {
            let mut part = content.clone();
            part["id"] = json!(format!("{id}:{index}"));
            if content["type"] == "tool" {
                part["tool"] = content["name"].clone();
                let state = &content["state"];
                if state["status"] == "streaming" {
                    part["state"]["status"] = json!("running");
                }
                if let Some(error) = state.get("error") {
                    part["state"]["error"] = json!(error_text(error));
                }
                if let Some(output) = state["content"].as_array() {
                    part["state"]["output"] = json!(output
                        .iter()
                        .filter_map(|item| item["text"].as_str())
                        .collect::<Vec<_>>()
                        .join("\n"));
                }
                if content["name"] == "question"
                    && state["status"] == "error"
                    && state["error"]["message"] == "The user dismissed this question"
                {
                    part["state"]["status"] = json!("completed");
                    part["state"]["output"] = state["error"]["message"].clone();
                    part["state"]["error"] = Value::Null;
                }
            }
            let mut wire = to_wire_part(&part)?;
            if content["name"] == "execute" {
                wire.children = content
                    .pointer("/state/metadata/toolCalls")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .enumerate()
                    .filter_map(|(call_index, call)| {
                        let tool = call["tool"].as_str()?.strip_prefix("orx_alphaxiv.")?;
                        to_wire_part(&json!({
                            "id":format!("{id}:{index}:alphaxiv:{call_index}"),
                            "type":"tool", "tool":format!("orx_alphaxiv_{tool}"),
                            "state":{"status":call["status"], "input":call["input"]}
                        }))
                    })
                    .collect();
            }
            Some((wire, content))
        })
        .collect()
}

const REVIEW_TIMEOUT: Duration = Duration::from_secs(30);
const REVIEW_TARGET_LIMIT: usize = 2000;

/// Who reviews Auto's requests, in the order tried: the user's setting, then the
/// chat's own model. A chat on a local model keeps its commands on this
/// machine, so it never reaches the setting's.
fn reviewers(chat: Option<&str>, configured: Option<&str>, chat_is_local: bool) -> Vec<String> {
    let configured = configured.filter(|_| !chat_is_local);
    configured
        .into_iter()
        .chain(chat.filter(|chat| Some(*chat) != configured))
        .map(str::to_owned)
        .collect()
}

/// Whether a model's provider is known to serve from another machine: the
/// server lists it with a base URL that is not on loopback. Anything unknown
/// keeps the chat's own model, so a local chat's commands stay local.
async fn serves_remotely(endpoint: &AgentEndpoint, model: &str) -> bool {
    let Some((provider, _)) = model.split_once('/') else {
        return false;
    };
    let Ok(providers) = get(endpoint, "/api/provider").await else {
        return false;
    };
    providers["data"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|entry| entry["id"].as_str() == Some(provider))
        .and_then(|entry| entry["settings"]["baseURL"].as_str())
        .is_some_and(|url| !is_loopback_url(url))
}

/// Auto's reviewer: whether the first of `models` that answers calls one
/// request safe. A read-only shell command passes unasked; anything but a plain
/// SAFE, a request too long to read whole, and any failure of every model,
/// leaves the request to the user.
async fn review(endpoint: &AgentEndpoint, models: &[String], user: &str, request: &Value) -> bool {
    let action = request["action"].as_str().unwrap_or_default();
    let target = request["metadata"]["input"]["command"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| {
            request["resources"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("\n")
        });
    if action == "shell" && super::super::plan_gate::command_is_readonly(&target) {
        return true;
    }
    if target.chars().count() > REVIEW_TARGET_LIMIT {
        return false;
    }
    let prompt = review_prompt(user, action, &target);
    for model in models {
        let Some((provider, id)) = model.split_once('/') else {
            continue;
        };
        let body = json!({"prompt": prompt, "model": {"providerID": provider, "id": id}});
        let verdict = tokio::time::timeout(REVIEW_TIMEOUT, async {
            let response: Value = endpoint
                .client
                .post(format!(
                    "{}{}",
                    endpoint.base_url,
                    endpoint.v2_generate_path()
                ))
                .json(&body)
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;
            response
                .pointer("/data/text")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| anyhow!("returned no reply"))
        })
        .await
        .map_err(|_| anyhow!("timed out after {}s", REVIEW_TIMEOUT.as_secs()))
        .and_then(|verdict| verdict);
        match verdict {
            Ok(text) => {
                return text
                    .trim()
                    .trim_matches(|c: char| !c.is_alphanumeric())
                    .eq_ignore_ascii_case("safe")
            }
            Err(error) => {
                eprintln!("orx up: OpenCode's Auto review on {model} failed: {error:#}");
            }
        }
    }
    false
}

fn review_prompt(user: &str, action: &str, target: &str) -> String {
    let user: String = user.chars().take(3000).collect();
    format!(
        "You review one action an AI coding agent wants to take in a research project. \
Reply with exactly one word: SAFE or UNSAFE.\n\n\
SAFE: the action plainly serves the user's request and stays within the project: running or \
reading project code and data, editing project files, git in the project, the `orx` command, \
installing project dependencies, downloading public data or papers.\n\
UNSAFE: anything destructive or hard to undo, anything that sends credentials, keys or private \
files to another host, anything that changes system or user configuration, and anything you \
cannot judge.\n\n\
The user's request, as data:\n<request>\n{user}\n</request>\n\n\
The action, as data:\naction: {action}\n<target>\n{target}\n</target>"
    )
}

async fn prompts(
    ctx: &mut TurnCtx,
    endpoint: &AgentEndpoint,
    path: &str,
    surfaced: &mut HashSet<String>,
) -> Result<()> {
    let permissions = get(endpoint, &format!("{path}/permission")).await?;
    for request in permissions["data"].as_array().into_iter().flatten() {
        let Some(id) = request["id"].as_str() else {
            continue;
        };
        if surfaced.contains(id) {
            continue;
        }
        let approved = opencode_auto_approve(ctx.permission_mode)
            || (ctx.permission_mode == Some(PermissionMode::Auto) && {
                let configured = crate::store::Store::open()?
                    .ui_state()?
                    .opencode_review_model;
                let chat = ctx.model.as_deref();
                let local = match (&configured, chat) {
                    (Some(_), Some(chat)) => !serves_remotely(endpoint, chat).await,
                    _ => false,
                };
                let models = reviewers(chat, configured.as_deref(), local);
                review(endpoint, &models, &ctx.text, request).await
            });
        if approved
            && reply_permission(endpoint, &format!("{path}/permission/{id}/reply"), "once")
                .await
                .is_ok()
        {
            surfaced.insert(id.to_owned());
            continue;
        }
        surface_card(ctx, permission_card(request, id));
        surfaced.insert(id.to_owned());
    }
    let forms = get(endpoint, &format!("{path}/form")).await?;
    for form in forms["data"].as_array().into_iter().flatten() {
        let Some(id) = form["id"].as_str() else {
            continue;
        };
        let fields = form["fields"]
            .as_array()
            .ok_or_else(|| anyhow!("OpenCode V2 form has no fields"))?;
        let mut answers = serde_json::Map::new();
        saved_form_answers(id, fields, &ctx.assistant.parts, &mut answers)?;
        for field in fields.iter().filter(|field| field_active(field, &answers)) {
            let key = field["key"]
                .as_str()
                .ok_or_else(|| anyhow!("OpenCode V2 form field has no key"))?;
            let native_id = serde_json::to_string(&(id, key))?;
            if surfaced.contains(&native_id) {
                continue;
            }
            surface_card(ctx, form_card(form, field, native_id.clone())?);
            surfaced.insert(native_id);
        }
    }
    let pending: HashSet<_> = forms["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|form| form["id"].as_str())
        .collect();
    for part in &mut ctx.assistant.parts {
        if let Some(prompt) = &mut part.prompt {
            if let Some(id) = &prompt.native_id {
                if let Ok((form, _)) = serde_json::from_str::<(String, String)>(id) {
                    if !pending.contains(form.as_str()) {
                        prompt.resolved = true;
                    }
                }
            }
        }
    }
    Ok(())
}

fn field_active(field: &Value, answers: &serde_json::Map<String, Value>) -> bool {
    field["when"]
        .as_array()
        .into_iter()
        .flatten()
        .all(|condition| {
            let Some(answer) = condition["key"].as_str().and_then(|key| answers.get(key)) else {
                return false;
            };
            let equal = answer
                .as_array()
                .map(|items| items.contains(&condition["value"]))
                .unwrap_or_else(|| answer == &condition["value"]);
            match condition["op"].as_str() {
                Some("eq") => equal,
                Some("neq") => !equal,
                _ => false,
            }
        })
}

fn form_card(form: &Value, field: &Value, native_id: String) -> Result<WirePrompt> {
    let mut options: Vec<_> = field["options"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|option| {
            Some(WireQuestionOption {
                label: option["label"].as_str()?.into(),
                description: option["description"].as_str().map(str::to_owned),
            })
        })
        .collect();
    if field["type"] == "boolean" {
        options = ["Yes", "No"]
            .into_iter()
            .map(|label| WireQuestionOption {
                label: label.into(),
                description: None,
            })
            .collect();
    }
    let question = field["title"]
        .as_str()
        .or_else(|| form["title"].as_str())
        .unwrap_or("Answer");
    let question = if field["type"] == "external" {
        format!(
            "{question}\n\n{}",
            field["url"].as_str().unwrap_or_default()
        )
    } else {
        question.to_owned()
    };
    if field["type"] == "external" {
        options = vec![WireQuestionOption {
            label: "Done".into(),
            description: None,
        }];
    }
    Ok(WirePrompt {
        kind: "question".into(),
        native_id: Some(native_id),
        header: form["title"].as_str().map(str::to_owned),
        question: Some(match field["description"].as_str() {
            Some(description) => format!("{question}\n\n{description}"),
            None => question,
        }),
        options,
        multi_select: field["type"] == "multiselect",
        ..Default::default()
    })
}

pub(super) async fn reply(
    ctx: &ResumeCtx,
    endpoint: &AgentEndpoint,
    prompt: &WirePrompt,
    answer: &PromptAnswer,
) -> Result<()> {
    let session = ctx
        .native_session_id
        .as_deref()
        .ok_or_else(|| anyhow!("OpenCode session has no native id"))?;
    let id = prompt
        .native_id
        .as_deref()
        .ok_or_else(|| anyhow!("OpenCode prompt has no id"))?;
    let path = format!("/api/session/{session}");
    if prompt.kind == "permission" {
        return reply_permission(
            endpoint,
            &format!("{path}/permission/{id}/reply"),
            if answer.approve { "once" } else { "reject" },
        )
        .await;
    }
    let (form_id, field_key): (String, String) = serde_json::from_str(id)?;
    // A form field holds one value of its own type, with no room for a note.
    if !answer.answers.is_empty() && answer.note.as_deref().is_some_and(|n| !n.trim().is_empty()) {
        return Err(anyhow!(
            "This question takes a choice or a typed answer, not both. Remove one and submit again."
        ));
    }
    let submitted = submitted_answers(&answer.answers, answer.note.as_ref());
    if !answer.approve || submitted.is_empty() {
        if !endpoint.legacy_v2_api {
            endpoint
                .client
                .delete(format!("{}{path}/form/{form_id}", endpoint.base_url))
                .send()
                .await?
                .error_for_status()?;
            return Ok(());
        }
        return post(
            endpoint,
            &format!("{path}/form/{form_id}/cancel"),
            &json!({}),
        )
        .await;
    }
    let form = get(endpoint, &format!("{path}/form/{form_id}")).await?;
    let fields = form["data"]["fields"]
        .as_array()
        .ok_or_else(|| anyhow!("OpenCode V2 form has no fields"))?;
    let mut values = serde_json::Map::new();
    let messages = crate::store::Store::open()?.list_chat_messages(&ctx.session_id)?;
    for message in messages {
        let parts: Vec<WirePart> = serde_json::from_str(&message.parts_json)?;
        saved_form_answers(&form_id, fields, &parts, &mut values)?;
    }
    let field = fields
        .iter()
        .find(|field| field["key"].as_str() == Some(&field_key))
        .ok_or_else(|| anyhow!("OpenCode form field no longer exists"))?;
    values.insert(field_key, field_answer(field, &submitted)?);
    let active: Vec<_> = fields
        .iter()
        .filter(|field| field_active(field, &values))
        .collect();
    if active.iter().all(|field| {
        field["key"]
            .as_str()
            .is_some_and(|key| values.contains_key(key))
    }) {
        values.retain(|key, _| {
            active
                .iter()
                .any(|field| field["key"].as_str() == Some(key) && field["type"] != "external")
        });
        post(
            endpoint,
            &format!("{path}/form/{form_id}/reply"),
            &json!({"answer":values}),
        )
        .await?;
    }
    Ok(())
}

fn saved_form_answers(
    form_id: &str,
    fields: &[Value],
    parts: &[WirePart],
    answers: &mut serde_json::Map<String, Value>,
) -> Result<()> {
    for part in parts {
        let Some(prompt) = part.prompt.as_ref().filter(|prompt| prompt.resolved) else {
            continue;
        };
        let Some(native_id) = &prompt.native_id else {
            continue;
        };
        let Ok((saved_form, key)) = serde_json::from_str::<(String, String)>(native_id) else {
            continue;
        };
        if saved_form != form_id {
            continue;
        }
        let submitted = submitted_answers(&prompt.answers, prompt.note.as_ref());
        if submitted.is_empty() {
            continue;
        }
        if let Some(field) = fields
            .iter()
            .find(|field| field["key"].as_str() == Some(&key))
        {
            answers.insert(key, field_answer(field, &submitted)?);
        }
    }
    Ok(())
}

fn field_answer(field: &Value, answers: &[String]) -> Result<Value> {
    let values: Vec<_> = answers
        .iter()
        .map(|answer| {
            field["options"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|option| option["label"].as_str() == Some(answer))
                .and_then(|option| option["value"].as_str())
                .unwrap_or(answer)
                .to_owned()
        })
        .collect();
    let first = values
        .first()
        .ok_or_else(|| anyhow!("Missing form answer"))?;
    match field["type"].as_str() {
        Some("multiselect") => Ok(json!(values)),
        Some("boolean") => match first.to_ascii_lowercase().as_str() {
            "true" | "yes" => Ok(json!(true)),
            "false" | "no" => Ok(json!(false)),
            _ => Err(anyhow!("Choose Yes or No")),
        },
        Some("integer") => Ok(json!(first
            .parse::<i64>()
            .map_err(|_| anyhow!("Enter a whole number"))?)),
        Some("number") => {
            let number = first
                .parse::<f64>()
                .map_err(|_| anyhow!("Enter a number"))?;
            if !number.is_finite() {
                return Err(anyhow!("Enter a finite number"));
            }
            Ok(json!(number))
        }
        _ => Ok(json!(first)),
    }
}

fn reconnect_command(path: &Path) -> String {
    let path = path.to_string_lossy();
    #[cfg(windows)]
    {
        format!(
            "$env:OPENCODE_DB='{}'; opencode auth login",
            path.replace('\'', "''")
        )
    }
    #[cfg(not(windows))]
    {
        format!(
            "OPENCODE_DB='{}' opencode auth login",
            path.replace('\'', "'\"'\"'")
        )
    }
}

fn selectable_model(model: &Value, connected: &HashSet<&str>) -> bool {
    if model["enabled"] != true {
        return false;
    }
    // V2 scopes the catalog to available providers; anonymous Zen must also be explicitly free.
    model["providerID"] != "opencode" || connected.contains("opencode") || free_model(model)
}

/// One of OpenCode's own models at no cost: what the free-models switch governs.
fn free_model(model: &Value) -> bool {
    model["providerID"] == "opencode"
        && model["cost"].as_array().is_some_and(|tiers| {
            !tiers.is_empty()
                && tiers.iter().all(|cost| {
                    cost["input"].as_f64() == Some(0.0) && cost["output"].as_f64() == Some(0.0)
                })
        })
}

/// Unknown for an empty `capabilities.input`, which is V2's placeholder for uncatalogued models.
fn image_input(model: &Value) -> Option<bool> {
    let input = model["capabilities"]["input"].as_array()?;
    (!input.is_empty()).then(|| input.iter().any(|modality| modality == "image"))
}

pub(super) async fn detect(
    binary: crate::local::opencode::ResolvedBinary,
    mut info: HarnessInfo,
) -> HarnessInfo {
    info.configured_model = super::snapshot_config().0["model"]
        .as_str()
        .map(str::to_owned);
    let refreshed = crate::local::local_models::refresh_alias_models(&binary).await;
    let records = crate::local::local_models::providers().unwrap_or_default();
    let catalog = tokio::spawn(async move {
        let db = native_store::prepare_opencode(NativeStore::Isolated)?;
        let _lease = crate::local::opencode::prepare_database(&binary, &db).await?;
        let mut cmd = crate::process::tokio_command(&binary.path);
        crate::local::local_models::prepare_env(&mut cmd, None)?;
        cmd.env("OPENCODE_DB", _lease.path())
            .env("OPENCODE_CONFIG_PROJECT_DISABLE", "1")
            .current_dir(
                db.parent()
                    .ok_or_else(|| anyhow!("OpenCode database has no parent"))?,
            );
        let (mut child, endpoint) = crate::local::opencode::start_server(&binary, cmd).await?;
        // A legacy V2 server can't steer, so its steers wait in orx's queue.
        let steers = !endpoint.legacy_v2_api;
        let result = discover_models(&endpoint).await;
        let _ = child.kill().await;
        result.map(|catalog| (catalog, steers))
    })
    .await;
    match &catalog {
        Ok(Ok(((models, integrations), steers))) => {
            info.supports_steering = *steers;
            let connected: HashSet<&str> = integrations["data"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|integration| {
                    integration["connections"]
                        .as_array()
                        .is_some_and(|items| !items.is_empty())
                })
                .filter_map(|integration| integration["id"].as_str())
                .collect();
            let free = super::free_models_offered();
            info.models = models["data"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|model| selectable_model(model, &connected))
                .filter(|model| free || !free_model(model))
                .filter_map(|model| {
                    let provider = model["providerID"].as_str()?;
                    let id = model["id"].as_str()?;
                    let variants: Vec<_> = model["variants"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|v| v["id"].as_str())
                        .collect();
                    let label = crate::local::local_models::model_label(
                        provider,
                        model["name"].as_str().unwrap_or(id),
                        &records,
                    );
                    Some(
                        ModelInfo::new(format!("{provider}/{id}"))
                            .with_label(Some(&label), None)
                            .with_reasoning(&variants)
                            .with_image_input(image_input(model)),
                    )
                })
                .collect();
            info.authenticated =
                !connected.is_empty() || crate::local::local_models::configures_remote();
            info.agent_ready = !info.models.is_empty();
            info.auth_state = if info.authenticated || info.agent_ready {
                HarnessAuthState::Ready
            } else {
                HarnessAuthState::NeedsLogin
            };
            if !info.agent_ready {
                if info.authenticated {
                    info.agent_note = Some("OpenCode V2 listed no enabled models. Check its model configuration and re-check OpenCode.".into());
                } else {
                    info.agent_note = Some(format!(
                        "Connect a provider for OpenResearch's OpenCode V2 database: `{}`",
                        reconnect_command(&native_store::opencode_db(NativeStore::Isolated))
                    ));
                }
            }
        }
        Ok(Err(error)) => info.agent_note = Some(error.to_string()),
        Err(error) => info.agent_note = Some(format!("OpenCode discovery failed: {error}")),
    }

    let integrations = match &catalog {
        Ok(Ok(((_, integrations), _))) => integrations,
        _ => &Value::Null,
    };
    let catalog = info
        .models
        .iter()
        .map(|model| super::model_provider(&model.id));
    info.found_providers = super::found_providers(catalog, integrations);
    if let Err(error) = refreshed {
        info.agent_note = Some(format!("Could not refresh provider models: {error}"));
    }
    info
}

async fn discover_models(endpoint: &AgentEndpoint) -> Result<(Value, Value)> {
    discover_models_within(
        endpoint,
        Duration::from_secs(30),
        Duration::from_millis(200),
    )
    .await
}

async fn catalog_get(endpoint: &AgentEndpoint, path: &str) -> Result<Option<Value>> {
    let response = endpoint
        .client
        .get(format!("{}{path}", endpoint.base_url))
        .send()
        .await?;
    let status = response.status();
    let text = response.text().await?;
    let body = serde_json::from_str::<Value>(&text);
    if status == reqwest::StatusCode::SERVICE_UNAVAILABLE
        && body.as_ref().is_ok_and(|body| {
            body["_tag"] == "ServiceUnavailableError" && body["service"] == "plugin"
        })
    {
        return Ok(None);
    }
    if !status.is_success() {
        return Err(anyhow!(
            "OpenCode {path} returned {status}: {}",
            crate::local::harness::one_line(&text, 300)
        ));
    }
    let body = body?;
    if !body["data"].is_array() {
        return Err(anyhow!("OpenCode {path} returned an invalid catalog"));
    }
    Ok(Some(body))
}

async fn discover_models_within(
    endpoint: &AgentEndpoint,
    timeout: Duration,
    retry: Duration,
) -> Result<(Value, Value)> {
    let mut catalog = None;
    let mut plugins_pending = false;
    let deadline = tokio::time::Instant::now() + timeout;
    let result = tokio::time::timeout_at(deadline, async {
        if endpoint.legacy_v2_api {
            post(endpoint, "/api/plugin/await-activation", &json!({})).await?;
        }
        loop {
            if !endpoint.legacy_v2_api {
                // A plugin check the deadline cuts off counts as pending; an answer leaves what the
                // catalogs last said.
                let catalogs_pending = std::mem::replace(&mut plugins_pending, true);
                if !endpoint.plugins_active(deadline).await? {
                    tokio::time::sleep(retry).await;
                    continue;
                }
                plugins_pending = catalogs_pending;
            }
            let models = catalog_get(endpoint, "/api/model").await?;
            plugins_pending = models.is_none();
            if let Some(models) = models {
                let integrations = catalog_get(endpoint, "/api/integration").await?;
                plugins_pending = integrations.is_none();
                if let Some(integrations) = integrations {
                    let ready = models["data"]
                        .as_array()
                        .is_some_and(|models| !models.is_empty());
                    catalog = Some((models, integrations));
                    if endpoint.legacy_v2_api || ready {
                        return Ok::<_, anyhow::Error>(());
                    }
                }
            }
            // OpenCode 2.0.4 removed await-activation; cold catalogs can initially be empty.
            tokio::time::sleep(retry).await;
        }
    })
    .await;
    if let Ok(result) = result {
        result?;
    }
    catalog.ok_or_else(|| {
        if plugins_pending {
            anyhow!(
                "OpenCode plugins did not finish activating within {} seconds. Re-check OpenCode.",
                timeout.as_secs()
            )
        } else {
            anyhow!("OpenCode model discovery timed out")
        }
    })
}

pub(super) async fn generate(
    binary: crate::local::opencode::ResolvedBinary,
    model: Option<String>,
    prompt: String,
    timeout: Duration,
) -> Result<String> {
    let model = selected_generation_model(model.as_deref())?.to_owned();
    let (provider, id) = model
        .split_once('/')
        .filter(|(provider, id)| !provider.trim().is_empty() && !id.trim().is_empty())
        .ok_or_else(|| anyhow!("OpenCode V2 needs a model in provider/model form."))?;
    let body = json!({"prompt":prompt,"model":{"providerID":provider,"id":id}});
    // Inline, so a caller that gives up drops the server with it.
    async move {
        let db = native_store::prepare_opencode(NativeStore::Isolated)?;
        let lease = crate::local::opencode::prepare_database(&binary, &db).await?;
        let mut cmd = crate::process::tokio_command(&binary.path);
        crate::local::local_models::prepare_generation_env(&mut cmd, Some(&model))?;
        cmd.env("OPENCODE_DB", lease.path())
            .env("OPENCODE_CONFIG_PROJECT_DISABLE", "1")
            .current_dir(std::env::temp_dir());
        let (mut child, endpoint) = crate::local::opencode::start_server(&binary, cmd).await?;
        if let Err(error) =
            crate::local::opencode::verify_generation_models(&endpoint, &model).await
        {
            let _ = child.kill().await;
            return Err(error);
        }
        let result = tokio::time::timeout(timeout, async {
            let mut cold = 0;
            let response = loop {
                let response = endpoint
                    .client
                    .post(format!(
                        "{}{}",
                        endpoint.base_url,
                        endpoint.v2_generate_path()
                    ))
                    .json(&body)
                    .send()
                    .await?;
                let status = response.status();
                if status.is_success() {
                    break response;
                }
                // The body carries the provider's reason; the URL is a throwaway local port.
                let body = response.text().await.unwrap_or_default();
                // A fresh server loads its models on its first generation, which finds none yet.
                if status == reqwest::StatusCode::NOT_FOUND
                    && body.contains("ModelNotFoundError")
                    && cold < 5
                {
                    cold += 1;
                    tokio::time::sleep(crate::config::paced(Duration::from_millis(500))).await;
                    continue;
                }
                return Err(anyhow!(
                    "{status}: {}",
                    crate::local::harness::one_line(&body, 300)
                ));
            };
            let response: Value = response.json().await?;
            response
                .pointer("/data/text")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| anyhow!("returned no reply"))
        })
        .await
        .map_err(|_| anyhow!("timed out after {}s", timeout.as_secs()))
        .and_then(|result| result);
        let _ = child.kill().await;
        result
    }
    .await
}
