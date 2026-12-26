pub(super) mod cards;
mod events;
mod shells;
mod state;
mod subagents;
mod usage;

use agents_contract::Record;
use agents_contract::SessionNote;
use agents_contract::{commit_due, Commit, PendingSteer, Report, SteerFate, Write};
use state::usage_prefix;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::process::auth::login_eligible_state;
use super::process::host::{
    host, started_command, starts_segment, ClaudeClient, SpawnConfig, SpawnSpec, TurnEvent,
};
use crate::process::native::{
    claude_effort, find_claude, uses_permission_bridge, RootBypassUnconfirmed, SPEC,
};
use agents_contract::options::PermissionMode;
use agents_contract::transcript::SteerMessage;
use agents_contract::HarnessAuthState;
use agents_contract::{next_steer, CompactInput, DeliveryState, SessionHost, TurnHost, TurnInput};
use agents_contract::{CompactOutcome, SkillsFingerprint, TurnResult};
use agents_shared::agent_home::AgentHome;
use agents_shared::{within_budget, Turn};
use events::apply_event;
use state::TurnState;
use system::error::{anyhow, Result};

fn commit_attempt_session(ctx: &mut Turn<'_>, state: &TurnState) {
    if !state.auth_failed || state.had_activity {
        if let Some(sid) = state.native_session_id.as_deref() {
            ctx.set_native_session_id(sid);
            ctx.native_fork_at = None;
        }
        if state.native_message_id.is_some() {
            if let Some(id) = state.native_message_id.as_deref() {
                ctx.sink.report(Report::NativeMessage(id));
            }
        }
    }
}

async fn adopt_settings(ctx: &mut Turn<'_>, client: &ClaudeClient, steer: &SteerMessage) {
    let running = client.config();

    if let Some(model) = steer.model.as_deref() {
        if running.model.as_deref() != Some(model) {
            match client.switch_model(model).await {
                Ok(()) => {
                    ctx.model = Some(model.to_string());
                    ctx.sink.report(Report::ModelSwitched(model));
                }
                Err(error) => ctx.sink.write(Write::Error(format!(
                    "Claude Code didn't confirm the new model, so this turn may still use the old one. ({error:#})"
                ))),
            }
        }
    }

    if let Some(level) = steer.reasoning_level.as_deref() {
        let effort = claude_effort(Some(level)).map(str::to_string);
        if running.effort != effort {
            if let Err(error) = client.switch_effort(effort).await {
                ctx.sink.write(Write::Error(format!(
                    "Claude Code didn't confirm the new effort, so this turn may still use the old one. ({error:#})"
                )));
            }
        }
    }
}

fn spawn_config(ctx: &mut Turn<'_>, agent_home: AgentHome) -> SpawnConfig {
    SpawnConfig {
        permission_mode: ctx.permission_mode,
        effort: claude_effort(ctx.reasoning_level.as_deref()).map(str::to_string),
        model: ctx.model.clone(),
        agent_home,
        profile: ctx.profile.clone(),
        alphaxiv_signed_in: account::alphaxiv::signed_in(),
        bridge_active: uses_permission_bridge(ctx.permission_mode)
            && ctx.events.provisions().up_port.is_some(),
        bin: find_claude(),
    }
}

const FIRST_EVENT_TIMEOUT: Duration = Duration::from_secs(120);

const BACKGROUND_RESUME_GRACE: Duration = Duration::from_secs(3);

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Progress {
    turn: TurnState,
    #[serde(rename = "sawUserEcho")]
    accepted: bool,
    saw_event: bool,
    #[serde(rename = "foldsBeforeEcho")]
    folds_before_start: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt_uuid: Option<String>,
    finishing: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    steers: Vec<SteerMessage>,
}

enum AttemptWait {
    Event(Result<Option<TurnEvent>, tokio::time::error::Elapsed>),
    Steer(Box<SteerMessage>),
    Flush,
    Background(Option<(String, bool)>),
}

fn checkpoint(ctx: &mut Turn<'_>, keeper: &keep::KeptHandle, applied: u64, progress: &Progress) {
    if let Err(error) = ctx.save(keeper, applied, progress) {
        eprintln!("orx up: could not save turn {}: {error:#}", ctx.turn_id);
    }
}

async fn run_attempt(ctx: &mut Turn<'_>, spec: SpawnSpec) -> Result<(TurnState, u64)> {
    let resume = ctx.input.resume.take();
    let resumed_alone = ctx.continuation;
    let forking = spec.fork_at.is_some();
    let (route, mut rx, progress) = match resume {
        Some(resume) => {
            let mut progress: Progress = serde_json::from_value(resume.state).map_err(|error| {
                anyhow!("Claude Code's checkpoint for this turn is unreadable: {error}")
            })?;
            progress.accepted |= progress.prompt_uuid.is_none();
            progress.turn.last_text = ctx
                .sink
                .parts()
                .iter()
                .rev()
                .filter(|part| part.kind == "text")
                .find_map(|part| part.text.clone().filter(|text| !text.trim().is_empty()))
                .unwrap_or_default();
            let (route, rx) = host()
                .resume_turn(&ctx.session_id, &resume.keep_id)
                .await
                .ok_or_else(|| anyhow!("Claude Code stopped before this turn could resume"))?;
            let sent = std::mem::take(&mut progress.steers);
            match ctx.sink.hold_steers(sent) {
                Ok(held) => progress.steers = held,
                Err(error) => eprintln!(
                    "orx up: could not hold the steers turn {} sent before the restart: {error:#}",
                    ctx.turn_id
                ),
            }
            route.client().hold_steers(&progress.steers);
            (route, rx, Some(progress))
        }
        None if resumed_alone => {
            let (route, rx) = host()
                .take_continuation(&ctx.session_id)
                .await
                .ok_or_else(|| {
                    anyhow!("Claude Code stopped before what it wrote on its own could be recorded")
                })?;
            (route, rx, None)
        }
        None => loop {
            let settling = std::time::Instant::now();
            host().settle_auth(&spec).await;
            ctx.sink.report(Report::RetryPaused(settling.elapsed()));
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            let acquire = host().acquire_turn(spec.clone(), tx);
            let result = within_budget(
                ctx.sink.view().retry_remaining,
                "Claude Code setup",
                acquire,
            )
            .await?;
            match result {
                Ok(route) => {
                    ctx.sink.report(Report::RetryCleared);
                    break (route, rx, None);
                }
                Err(error) => {
                    let signed_out = error.downcast_ref::<agents_shared::SignedOut>().is_some();
                    if signed_out {
                        ctx.events.notify(SessionNote::AuthChanged {
                            profile: None,
                            state: HarnessAuthState::NeedsLogin,
                        });
                    } else {
                        host().kill_session(&ctx.session_id).await;
                    }
                    let refused = error.downcast_ref::<RootBypassUnconfirmed>().is_some();
                    let retried = !signed_out
                        && !refused
                        && ctx.back_off("Restarting Claude Code", None).await;
                    if !retried {
                        let kind = if signed_out {
                            "claude_signed_out"
                        } else {
                            "claude_setup"
                        };
                        ctx.sink.report(Report::SetupFailed {
                            kind,
                            error: &error,
                        });
                        return Err(error);
                    }
                    eprintln!(
                        "orx up: Claude Code setup for turn {} failed, retrying: {error:#}",
                        ctx.turn_id
                    );
                }
            }
        },
    };
    let client = route.client();
    let keeper = client.keeper();
    let mut applied = route.start();
    let resumed = progress.is_some();
    let generation = host().auth_snapshot().generation;
    let auth_generation = if resumed || resumed_alone {
        client.auth_generation().max(generation)
    } else {
        generation
    };
    let mut progress = progress.unwrap_or_else(|| Progress {
        turn: TurnState {
            bridge_active: client.config().bridge_active,
            ..Default::default()
        },
        accepted: resumed_alone,
        folds_before_start: route.served() && !resumed_alone,
        prompt_uuid: (!resumed_alone).then(|| uuid::Uuid::new_v4().to_string()),
        ..Default::default()
    });
    if !resumed {
        let prefix = usage_prefix(ctx);
        ctx.sink.record(Record::UsageAttempt(&prefix))?;
    }
    if let Some(prompt_uuid) = progress.prompt_uuid.as_deref().filter(|_| !resumed) {
        ctx.sink.record(Record::Delivery(DeliveryState::Unknown))?;
        if let Err(e) = client.send_user_message(&ctx.text, prompt_uuid).await {
            host().kill_session(&ctx.session_id).await;
            let log = system::paths::data_dir().join("agent-claude.log");
            if forking {
                return Err(abandon_fork(ctx, &spec, &log));
            }
            return Err(anyhow!(
                "claude stdin write failed: {e}; see {}",
                log.display()
            ));
        }
        checkpoint(ctx, keeper, applied, &progress);
    }

    let mut deadline = tokio::time::Instant::now()
        + if progress.saw_event {
            agents_shared::TURN_WATCHDOG
        } else {
            FIRST_EVENT_TIMEOUT
        };
    let mut queued: Option<TurnEvent> = None;
    let mut shells = shells::ForegroundShells::default();
    let (background_tx, mut background_rx) = tokio::sync::mpsc::unbounded_channel();
    if resumed {
        shells.restore(ctx);
        shells.background_if_waiting(ctx, client, &progress.steers, &background_tx);
    }
    loop {
        if progress.finishing {
            let grace = progress.turn.saw_background_task && !progress.turn.turn_errored;
            if grace {
                checkpoint(ctx, keeper, applied, &progress);
            }
            let until = tokio::time::Instant::now()
                + if grace {
                    BACKGROUND_RESUME_GRACE
                } else {
                    Duration::ZERO
                };
            let next_segment = loop {
                let event = match tokio::time::timeout_at(until, rx.recv()).await {
                    Ok(event) => event,
                    Err(_) => {
                        checkpoint(ctx, keeper, applied, &progress);
                        route.end(&mut rx)
                    }
                };
                match event {
                    Some(TurnEvent::Line(line, offset)) if starts_segment(&line) => {
                        break Some(TurnEvent::Line(line, offset))
                    }
                    Some(TurnEvent::Line(line, offset)) => {
                        apply_event(ctx, &mut progress.turn, &line);
                        applied = offset;
                    }
                    Some(TurnEvent::Closed) => {
                        host().kill_session(&ctx.session_id).await;
                        break None;
                    }
                    None => break None,
                }
            };
            let Some(init) = next_segment else {
                break;
            };
            progress.finishing = false;
            queued = Some(init);
        }
        let waited = match queued.take() {
            Some(event) => AttemptWait::Event(Ok(Some(event))),
            None => {
                let flush_due = commit_due(ctx.sink.view().commit_due);
                let steering = &mut ctx.steering;
                tokio::select! {
                    event = tokio::time::timeout_at(deadline, rx.recv()) => AttemptWait::Event(event),
                    result = background_rx.recv() => AttemptWait::Background(result),
                    steer = next_steer(steering) => AttemptWait::Steer(Box::new(steer)),
                    _ = flush_due => AttemptWait::Flush,
                }
            }
        };
        let event = match waited {
            AttemptWait::Flush => {
                checkpoint(ctx, keeper, applied, &progress);
                continue;
            }
            AttemptWait::Steer(steer) => {
                let steer = *steer;
                if ctx
                    .sink
                    .pending_steer(PendingSteer::Id(&steer.id))
                    .is_some()
                {
                    adopt_settings(ctx, client, &steer).await;
                    progress.steers.retain(|sent| {
                        ctx.sink.pending_steer(PendingSteer::Id(&sent.id)).is_some()
                    });
                    progress.steers.push(steer.clone());
                    checkpoint(ctx, keeper, applied, &progress);
                    if client.send_steer(&steer).await.is_err() {
                        ctx.sink.steer(SteerFate::Released(&steer.id));
                        progress.steers.retain(|sent| sent.id != steer.id);
                    } else if steer.orx.is_none() {
                        shells.background_if_waiting(ctx, client, &progress.steers, &background_tx);
                    }
                }
                continue;
            }
            AttemptWait::Background(Some((id, backgrounded))) => {
                shells.confirmed(&(id, backgrounded));
                continue;
            }
            AttemptWait::Background(None) => continue,
            AttemptWait::Event(Ok(event)) => {
                deadline = tokio::time::Instant::now() + agents_shared::TURN_WATCHDOG;
                event
            }
            AttemptWait::Event(Err(_)) if ctx.sink.permission_pending() => {
                deadline = tokio::time::Instant::now()
                    + if progress.saw_event {
                        agents_shared::TURN_WATCHDOG
                    } else {
                        FIRST_EVENT_TIMEOUT
                    };
                continue;
            }
            AttemptWait::Event(Err(_)) => {
                commit_attempt_session(ctx, &progress.turn);
                host().interrupt_session(&ctx.session_id).await;
                let _ = ctx.sink.commit(Commit::Message);
                let (what, hint) = if progress.saw_event {
                    (
                        format!(
                            "went quiet for {} minutes",
                            agents_shared::TURN_WATCHDOG.as_secs() / 60
                        ),
                        "",
                    )
                } else {
                    (
                        format!("produced no output for {}s", FIRST_EVENT_TIMEOUT.as_secs()),
                        " (check Claude Code in Agents settings)",
                    )
                };
                return Err(anyhow!(
                    "claude {what} — killed the wedged child{hint}. Sending another message \
                     resumes the session; see {}",
                    system::paths::data_dir().join("agent-claude.log").display()
                ));
            }
        };
        let Some(event) = event else {
            break;
        };
        match event {
            TurnEvent::Line(value, offset) => {
                let belongs = progress.accepted;
                let accepted_now = !progress.accepted
                    && progress
                        .prompt_uuid
                        .as_deref()
                        .is_some_and(|uuid| started_command(&value) == Some(uuid));
                if accepted_now {
                    progress.accepted = true;
                    ctx.mark_delivery(DeliveryState::Accepted);
                }
                if accepted_now && progress.folds_before_start {
                    progress.turn.turn_errored = false;
                    progress.turn.usage_limited = false;
                    progress.turn.model_limited = false;
                    ctx.sink.report(Report::UsageResets(Default::default()));
                    progress.turn.auth_failed = false;
                    ctx.sink.report(Report::FailureCleared);
                }
                let folded = progress.folds_before_start && !accepted_now;
                progress.saw_event = true;
                applied = offset;
                if !belongs && !folded {
                    if starts_segment(&value) {
                        if let Some(sid) = value.get("session_id").and_then(Value::as_str) {
                            progress.turn.native_session_id = Some(sid.to_string());
                        }
                    }
                    continue;
                }
                progress.finishing =
                    apply_event(ctx, &mut progress.turn, &value) && progress.accepted;
                shells.observe(ctx, client, &value, &progress.steers, &background_tx);
                if progress.turn.had_activity {
                    commit_attempt_session(ctx, &progress.turn);
                }
                progress.turn.saw_prompt |= ctx.sink.prompted();
                ctx.maybe_save(keeper, applied, &progress);
            }
            TurnEvent::Closed => {
                commit_attempt_session(ctx, &progress.turn);
                host().kill_session(&ctx.session_id).await;
                let _ = ctx.sink.commit(Commit::Message);
                let log = system::paths::data_dir().join("agent-claude.log");
                if forking && !progress.accepted {
                    return Err(abandon_fork(ctx, &spec, &log));
                }
                return Err(anyhow!("claude exited mid-turn; see {}", log.display()));
            }
        }
    }

    let state = progress.turn;
    if !state.saw_result {
        commit_attempt_session(ctx, &state);
        host().kill_session(&ctx.session_id).await;
        let _ = ctx.sink.commit(Commit::Message);
        return Err(anyhow!(
            "claude ended the turn without a result; see {}",
            system::paths::data_dir().join("agent-claude.log").display()
        ));
    }

    if state.auth_failed && !progress.accepted {
        ctx.mark_delivery(DeliveryState::Rejected);
    }
    commit_attempt_session(ctx, &state);
    if !state.turn_errored {
        report_compact_at(ctx, client).await;
    }
    Ok((state, auth_generation))
}

async fn report_compact_at(ctx: &mut Turn<'_>, client: &ClaudeClient) {
    let request = client.control_request(json!({ "subtype": "get_context_usage" }));
    let Ok(Ok(Ok(context))) = tokio::time::timeout(Duration::from_secs(2), request).await else {
        return;
    };
    if let Some(compact_at) = compact_at(&context) {
        ctx.sink.report(Report::CompactAt(compact_at));
    }
}

fn compact_at(context: &Value) -> Option<Option<u64>> {
    let enabled = context.get("isAutoCompactEnabled")?.as_bool()?;
    Some(
        enabled
            .then(|| context.get("autoCompactThreshold")?.as_u64())
            .flatten(),
    )
}

fn abandon_fork(ctx: &mut Turn<'_>, spec: &SpawnSpec, log: &Path) -> system::error::Error {
    eprintln!(
        "orx up: Claude could not branch session={} native={:?} at={:?}",
        ctx.session_id, spec.resume, spec.fork_at
    );
    ctx.mark_delivery(DeliveryState::Rejected);
    ctx.input.native_session_id = None;
    ctx.input.native_fork_at = None;
    match ctx.sink.record(Record::NativeSession(None)) {
        Ok(()) => anyhow!(
            "Claude Code could not resume this branch from its saved session. Retry to start \
             a new Claude session from this branch's conversation; Claude's error is in {}",
            log.display()
        ),
        Err(error) => anyhow!(
            "Claude Code could not resume this branch, and orx could not set its saved \
             session aside: {error}"
        ),
    }
}

pub(super) async fn run(input: TurnInput, sink: &mut dyn TurnHost) -> TurnResult {
    let mut ctx = Turn::begin(&SPEC, input, sink, ());
    let result = run_turn(&mut ctx).await;
    ctx.finish(result)
}

async fn run_turn(ctx: &mut Turn<'_>) -> Result<()> {
    let (skills, (repo, playbook)) = session_files(&ctx.events, ctx.skills_fingerprint).await?;

    let plan_mode = ctx.permission_mode == Some(PermissionMode::Plan);
    if ctx.resume.is_none() {
        let _ = ctx.sink.record(Record::StalePrompts);
    }

    let native_session = match ctx.native_session_id.clone() {
        Some(id) => tokio::task::spawn_blocking(move || super::process::home::claude_session(&id))
            .await
            .map_err(|error| anyhow!("Claude session lookup failed: {error}"))??,
        None => None,
    };
    let native_session = native_session
        .filter(|session| ctx.profile.is_none() || session.agent_home == AgentHome::Isolated);
    let agent_home = native_session
        .as_ref()
        .map(|session| session.agent_home)
        .unwrap_or(AgentHome::Isolated);
    let resume = ctx
        .native_session_id
        .clone()
        .filter(|_| native_session.is_some());
    let fork_at = ctx.native_fork_at.clone().filter(|_| resume.is_some());
    if ctx.native_session_id.is_some() && resume.is_none() && ctx.resume.is_none() {
        if let Some(recovery) = ctx.sink.replay("Claude Code")? {
            ctx.text = format!("{recovery}\n\n{}", ctx.text);
        }
    }
    let base_spec = SpawnSpec {
        events: ctx.events.clone(),
        session_id: ctx.session_id.clone(),
        repo,
        playbook,
        resume: resume.clone(),
        fork_at,
        config: spawn_config(ctx, agent_home),
        skills,
        tools: ctx.tools.clone(),
    };
    let mut retry_count = 0;
    let mut state;
    let mut signed_out = false;
    loop {
        // Always resume from the last known-good session id. An auth-failed
        // process can emit a synthetic init id that has no persisted history.
        let mut spec = base_spec.clone();
        spec.resume = resume.clone();
        let (attempt, failed_generation) = run_attempt(ctx, spec).await?;
        if !attempt.auth_failed {
            state = attempt;
            break;
        }
        if let Some(profile) = ctx.profile.as_deref() {
            signed_out = true;
            ctx.events.notify(SessionNote::AuthChanged {
                profile: Some(profile),
                state: HarnessAuthState::NeedsLogin,
            });
            ctx.sink.write(Write::Error(
                "Claude Code is signed out of this account. Sign in to it again to continue this chat."
                    .to_string(),
            ));
            state = attempt;
            break;
        }

        let auth = if retry_count == 0 {
            host().recover_auth_failure(failed_generation).await
        } else {
            host().reject_auth_generation(failed_generation).await
        };
        let snapshot = host().auth_snapshot();
        if host().claim_auth_announcement(snapshot.generation)
            || snapshot.state == HarnessAuthState::NeedsLogin
        {
            ctx.events.notify(SessionNote::AuthChanged {
                profile: None,
                state: snapshot.state,
            });
        }
        if auth == HarnessAuthState::Ready
            && !attempt.had_activity
            && retry_count == 0
            && ctx.sink.view().delivery == DeliveryState::Rejected
        {
            retry_count += 1;
            if !ctx
                .back_off("Claude Code authentication recovered", None)
                .await
            {
                state = attempt;
                ctx.sink.report(Report::Failed {
                    kind: "claude_auth",
                    message: "Claude Code authentication recovery exhausted the ORX retry budget"
                        .to_string(),
                });
                break;
            }
            continue;
        }

        signed_out = login_eligible_state(
            snapshot.state,
            snapshot.method,
            snapshot.provider.as_deref(),
            snapshot.credential_conflict,
        );
        let detail = match auth {
            HarnessAuthState::NeedsLogin if signed_out => {
                "Claude Code is signed out. Sign in with `claude auth login` to continue this chat."
            }
            HarnessAuthState::NeedsLogin => {
                "Claude Code authentication needs attention. Check `claude auth status`, then retry this message."
            }
            HarnessAuthState::Unknown => {
                "Claude Code authentication could not be verified. Run `claude auth status`, then re-check the agent."
            }
            _ => "Claude Code authentication failed. Re-check the agent, then retry this message.",
        };
        ctx.sink.write(Write::Error(detail.to_string()));
        state = attempt;
        break;
    }

    let saw_prompt = state.saw_prompt || ctx.sink.prompted();
    if plan_mode && !saw_prompt && !state.turn_errored && !state.last_text.trim().is_empty() {
        let plan = std::mem::take(&mut state.last_text);
        let card = agents_shared::plan_card(ctx.sink.view().message_id, &plan, true);
        ctx.sink.upsert(card);
    }
    if state.turn_errored && !state.usage_limited {
        let message = ctx
            .sink
            .parts()
            .iter()
            .rev()
            .find_map(|part| part.state.as_ref()?.error.clone())
            .unwrap_or_else(|| "Claude Code reported a terminal turn error".into());
        let kind = if signed_out {
            "claude_signed_out"
        } else {
            "claude_terminal"
        };
        ctx.sink.report(Report::Failed { kind, message });
    }
    let _ = ctx.sink.commit(Commit::Message);
    Ok(())
}

const CLAUDE_COMPACT_TIMEOUT: Duration = Duration::from_secs(180);

pub(super) async fn compact(
    input: CompactInput,
    events: Arc<dyn SessionHost>,
) -> Result<CompactOutcome> {
    let Some(native_id) = input.native_session_id.clone() else {
        return Ok(CompactOutcome::Fallback);
    };
    let lookup_id = native_id.clone();
    let native_session =
        tokio::task::spawn_blocking(move || super::process::home::claude_session(&lookup_id))
            .await
            .map_err(|error| anyhow!("Claude session lookup failed: {error}"))??
            .ok_or_else(|| {
                anyhow!("Claude Code's saved conversation is unavailable for compaction")
            })?;
    if input.profile.is_some() && native_session.agent_home == AgentHome::Personal {
        return Ok(CompactOutcome::Fallback);
    }
    let (skills, (repo, playbook)) = session_files(&events, input.skills_fingerprint).await?;
    let spec = SpawnSpec {
        session_id: input.session_id.clone(),
        repo,
        playbook,
        resume: Some(native_id),
        fork_at: None,
        config: SpawnConfig {
            permission_mode: input.permission_mode,
            effort: claude_effort(input.reasoning_level.as_deref()).map(str::to_string),
            model: input.model.clone(),
            agent_home: native_session.agent_home,
            profile: input.profile.clone(),
            alphaxiv_signed_in: ::account::alphaxiv::signed_in(),
            bridge_active: uses_permission_bridge(input.permission_mode)
                && events.provisions().up_port.is_some(),
            bin: find_claude(),
        },
        skills,
        tools: input.tools,
        events,
    };
    host().compact_session(spec, CLAUDE_COMPACT_TIMEOUT).await?;
    Ok(CompactOutcome::Native)
}

pub(super) async fn session_files(
    events: &Arc<dyn SessionHost>,
    skills_fingerprint: SkillsFingerprint,
) -> Result<(Option<u64>, (PathBuf, PathBuf))> {
    let skills = tokio::task::spawn_blocking(move || skills_fingerprint(&SPEC.id))
        .await
        .map_err(|error| anyhow!("playbook task failed: {error}"))?;
    let files = events.playbook(Some(SPEC.session_skills_dir)).await?;
    Ok((skills, files))
}
