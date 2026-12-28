use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::db::TurnsDb;
use crate::db::{StoredChatMessage, StoredChatTurn};
use crate::steer::SteerReceiver;
use crate::targets::{
    attach_target_event, cap_tool_parts, settled_output_bytes, tool_state_signature,
    TOOL_TARGET_INSPECTION_CAP, TOOL_TARGET_SCAN_BYTES,
};
use crate::{classify_turn_failure, stored_parts, stored_to_wire, TurnEvent, Turns};
use agents::contract::{DeliveryState, Resume};
use agents::transcript::{
    upsert_preserving_children, ContextUsage, MessagePhase, SteerMessage, WireMessage, WirePart,
};
use store::{LocalProject, Store, StoredChatSession};
use system::error::{anyhow, Result};

pub(crate) const FLUSH_INTERVAL: Duration = Duration::from_millis(75);
const EAGER_FLUSH_BYTES: usize = 512 * 1024;

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnOverrides {
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub clear_model: bool,
    pub service_tier: Option<String>,
    pub permission_mode: Option<String>,
    #[serde(skip)]
    pub permission_revision: Option<u64>,
    pub plan_mode: Option<bool>,
    #[serde(skip)]
    pub plan_revision: Option<u64>,
    pub reasoning_level: Option<String>,
}

impl TurnOverrides {
    pub fn selected_model<'a>(&'a self, session: &'a StoredChatSession) -> Option<&'a str> {
        if self.clear_model {
            None
        } else {
            self.model.as_deref().or(session.model.as_deref())
        }
    }
}

pub(crate) struct TurnCtx {
    pub profile: Option<String>,
    pub host: Arc<Turns>,
    pub turn_id: String,
    pub asking: Option<String>,
    pub durable: bool,
    pub usage_execution_id: String,
    pub native_message_models: HashMap<String, crate::db::InvocationIdentity>,
    pub native_usage_scopes: HashSet<String>,
    pub delivery_state: DeliveryState,
    pub retry_delivery_at: Option<Instant>,
    pub attempt_count: i64,
    pub retry_owner: Option<String>,
    pub retry_started_emitted: bool,
    pub retry_exhausted: bool,
    pub setup_failure_reason: Option<&'static str>,
    pub orx_retry_started: Option<Instant>,
    pub orx_retry_count: u32,
    pub terminal_error: Option<(String, String)>,
    pub usage_resets: agents::contract::UsageResets,
    pub session_id: String,
    pub harness: agents::Harness,
    pub native_session_id: Option<String>,
    pub native_fork_at: Option<String>,
    pub native_message_id: Option<String>,
    pub model: Option<String>,
    pub reset_native_model: bool,
    pub service_tier: Option<String>,
    pub permission_mode: Option<agents::PermissionMode>,
    pub plan_mode: bool,
    pub plan_reset_pending: bool,
    pub reasoning_level: Option<String>,
    pub project: LocalProject,
    pub text: String,
    pub assistant: WireMessage,
    pub context_usage: Option<ContextUsage>,
    pub steering: Option<SteerReceiver>,
    pub last_flush: Instant,
    pub deferred_flush: bool,
    pub read_steers: Vec<String>,
    last_flushed_tool_states: Vec<(String, String)>,
    last_attempted_tool_states: Vec<(String, String)>,
    last_flushed_output_bytes: usize,
    last_saved_bytes: usize,
    pub target_event_path: Option<PathBuf>,
    pub target_event_offset: u64,
    pub pending_target_events: Vec<(String, String, String, String, String)>,
    pub target_event_bindings: HashMap<String, Vec<String>>,
    pub continuation: bool,
    pub resume: Option<Resume>,
    pub checkpointed: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct CtxCheckpoint {
    pub delivery_state: Option<DeliveryState>,
    pub attempt_count: i64,
    pub usage_execution_id: String,
    pub native_message_models: HashMap<String, crate::db::InvocationIdentity>,
    pub native_usage_scopes: HashSet<String>,
    pub retry_owner: Option<String>,
    pub retry_started_emitted: bool,
    pub retry_exhausted: bool,
    pub orx_retry_count: u32,
    pub terminal_error: Option<(String, String)>,
    pub usage_resets: agents::contract::UsageResets,
    pub native_session_id: Option<String>,
    pub native_message_id: Option<String>,
    pub context_usage: Option<ContextUsage>,
    pub target_event_offset: u64,
    pub pending_target_events: Vec<(String, String, String, String, String)>,
    pub target_event_bindings: HashMap<String, Vec<String>>,
    pub continuation: bool,
}

pub(crate) fn turn_ctx_from_stored(
    host: Arc<Turns>,
    store: &Store,
    session: &StoredChatSession,
    project: LocalProject,
    turn: &StoredChatTurn,
    assistant: WireMessage,
) -> Result<TurnCtx> {
    let text = host.observer().transcript(crate::Transcript::Turn {
        store,
        session,
        turn,
    })?;
    turn_ctx_from_text(host, text, session, project, turn, assistant)
}

pub(crate) fn turn_ctx_from_text(
    host: Arc<Turns>,
    text: String,
    session: &StoredChatSession,
    project: LocalProject,
    turn: &StoredChatTurn,
    assistant: WireMessage,
) -> Result<TurnCtx> {
    let last_saved_bytes = serde_json::to_vec(&assistant.parts)?.len();

    Ok(TurnCtx {
        profile: session.profile_id.clone(),
        host,
        turn_id: turn.id.clone(),
        durable: true,
        usage_execution_id: uuid::Uuid::new_v4().to_string(),
        native_message_models: HashMap::new(),
        native_usage_scopes: HashSet::new(),
        delivery_state: DeliveryState::NotSent,
        retry_delivery_at: None,
        attempt_count: turn.attempt_count,
        retry_owner: None,
        retry_started_emitted: false,
        retry_exhausted: false,
        setup_failure_reason: None,
        asking: None,
        orx_retry_started: None,
        orx_retry_count: 0,
        terminal_error: None,
        usage_resets: Default::default(),
        session_id: session.id.clone(),
        harness: session.harness.clone(),
        native_session_id: session.native_session_id.clone(),
        native_fork_at: session.native_fork_at.clone(),
        native_message_id: None,
        model: session.model.clone(),
        reset_native_model: TurnOverrides::deserialize(&turn.settings_json)
            .is_ok_and(|settings| settings.clear_model),
        service_tier: session.service_tier.clone(),
        permission_mode: session.permission_mode.as_deref().and_then(|mode| {
            agents::harness_options(&session.harness)
                .and_then(|options| options.permission_mode(mode))
        }),
        plan_mode: session.plan_mode,
        plan_reset_pending: session.plan_reset_pending,
        reasoning_level: session.reasoning_level.clone(),
        project,
        text,
        assistant,
        context_usage: session
            .context_usage_json
            .as_ref()
            .and_then(|json| Deserialize::deserialize(json).ok()),
        steering: None,
        last_flush: Instant::now() - FLUSH_INTERVAL,
        deferred_flush: false,
        read_steers: Vec::new(),
        last_flushed_tool_states: Vec::new(),
        last_attempted_tool_states: Vec::new(),
        last_flushed_output_bytes: 0,
        last_saved_bytes,
        target_event_path: None,
        target_event_offset: 0,
        pending_target_events: Vec::new(),
        target_event_bindings: HashMap::new(),
        continuation: false,
        resume: None,
        checkpointed: false,
    })
}

impl TurnCtx {
    pub fn record_cumulative_usage(
        &self,
        native_scope: &str,
        native_turn: &str,
        model: Option<&str>,
        total: system::usage::TokenUsage,
        last: system::usage::TokenUsage,
    ) {
        if !self.durable {
            return;
        }
        if let Err(error) = Store::open().and_then(|store| {
            TurnsDb(&store).record_cumulative_usage(
                &self.usage_execution_id,
                crate::db::UsageSource {
                    harness: &self.harness,
                    model,
                    provider: None,
                },
                native_scope,
                native_turn,
                &total,
                &last,
            )
        }) {
            eprintln!("orx up: could not persist cumulative usage: {error}");
        }
    }

    pub fn record_native_aggregate(
        &self,
        prefix: &str,
        native_scope: &str,
        samples: &[(
            String,
            Option<String>,
            system::usage::TokenUsage,
            Option<system::usage::Cost>,
        )],
    ) {
        if !self.durable {
            return;
        }
        if let Err(error) = Store::open().and_then(|store| {
            TurnsDb(&store).replace_native_usage_aggregate(
                &self.usage_execution_id,
                prefix,
                &self.harness,
                native_scope,
                samples,
            )
        }) {
            eprintln!("orx up: could not reconcile native token usage: {error}");
        }
    }

    pub fn usage_execution_id(&self) -> Option<&str> {
        self.durable.then_some(self.usage_execution_id.as_str())
    }

    pub fn attempt_count_for_usage(&self) -> i64 {
        self.attempt_count
    }

    pub fn record_native_usage(
        &self,
        sample_id: &str,
        model: Option<&str>,
        provider: Option<&str>,
        usage: system::usage::TokenUsage,
        cost: Option<system::usage::Cost>,
    ) {
        if !self.durable {
            return;
        }
        let cost = match &cost {
            Some(cost) => crate::db::SampleCost::Reported(cost),
            None => crate::db::SampleCost::Unreported { one_request: false },
        };
        if let Err(error) = Store::open().and_then(|store| {
            TurnsDb(&store).record_usage_sample(
                &self.usage_execution_id,
                sample_id,
                crate::db::UsageSource {
                    harness: &self.harness,
                    model,
                    provider,
                },
                &usage,
                cost,
            )
        }) {
            eprintln!("orx up: could not persist native token usage: {error}");
        }
    }

    pub fn mark_delivery(&mut self, delivery: DeliveryState) {
        if let Err(error) = self.persist_delivery(delivery) {
            eprintln!(
                "orx up: could not record delivery of turn {}: {error:#}",
                self.turn_id
            );
        }
    }

    pub fn persist_delivery(&mut self, delivery: DeliveryState) -> Result<()> {
        if self.delivery_state == delivery
            && self.retry_delivery_at.is_none_or(|at| Instant::now() < at)
        {
            return Ok(());
        }
        self.delivery_state = delivery;
        let retrying = self.retry_delivery_at.take().is_some();
        if !self.durable {
            return Ok(());
        }
        let saved = Store::open().and_then(|store| {
            TurnsDb(&store).update_chat_turn_progress(
                self.host.owners,
                &self.turn_id,
                "running",
                delivery.as_str(),
                self.attempt_count.max(1),
                None,
            )
        });
        if delivery == DeliveryState::Accepted && saved.as_ref().is_err_and(store::is_db_locked) {
            if !retrying {
                eprintln!(
                    "orx up: store busy recording acceptance of turn {}. Retrying.",
                    self.turn_id
                );
            }
            self.retry_delivery_at =
                Some(Instant::now() + system::clock::paced(Duration::from_secs(1)));
            return Ok(());
        }
        if saved? {
            self.host.observer().turn_accepted(&self.turn_id);
        }
        Ok(())
    }

    pub fn mark_terminal_failure(&mut self, kind: impl Into<String>, message: impl Into<String>) {
        self.terminal_error = Some((kind.into(), message.into()));
    }

    pub fn mark_setup_failure(&mut self, kind: &'static str, error: &system::error::Error) {
        self.setup_failure_reason = error
            .downcast_ref::<agents::SetupFailure>()
            .map(|failure| failure.reason);
        self.mark_delivery(DeliveryState::NotSent);
        self.mark_terminal_failure(kind, error.to_string());
    }

    pub fn exhausted_retry<'a>(
        &'a self,
        owner: &'a str,
        kind: &'a str,
    ) -> Option<account::telemetry::Retry<'a>> {
        self.retry_exhausted.then(|| account::telemetry::Retry {
            harness: agents::telemetry_harness(&self.harness),
            owner,
            reason: self.setup_failure_reason.unwrap_or(kind),
            attempt: self.attempt_count,
        })
    }

    pub fn schedule_orx_retry(&mut self, explicit: Option<Duration>) -> Option<(u32, Duration)> {
        let started = *self.orx_retry_started.get_or_insert_with(Instant::now);
        let retry_number = self.orx_retry_count + 1;
        let Some(delay) = agents::orx_retry_delay(&self.turn_id, retry_number, explicit) else {
            self.retry_exhausted = self.orx_retry_count > 0;
            return None;
        };
        if started.elapsed() + delay > agents::ORX_RETRY_BUDGET {
            self.retry_exhausted = self.orx_retry_count > 0;
            return None;
        }
        self.orx_retry_count = retry_number;
        Some((retry_number, system::clock::paced(delay)))
    }

    pub fn orx_retry_remaining(&self) -> Option<Duration> {
        self.orx_retry_started
            .map(|started| agents::ORX_RETRY_BUDGET.saturating_sub(started.elapsed()))
    }

    pub fn show_retry_status(
        &mut self,
        owner: &str,
        reason: &str,
        attempt: i64,
        max_attempts: Option<i64>,
        next_retry_at: Option<i64>,
    ) {
        if self.durable && !self.retry_started_emitted {
            self.retry_started_emitted = true;
            account::telemetry::capture(account::telemetry::Event::ChatRetryStarted(
                account::telemetry::Retry {
                    harness: agents::telemetry_harness(&self.harness),
                    owner,
                    reason: if owner == "native" {
                        "provider_transient"
                    } else {
                        "local_control_plane"
                    },
                    attempt,
                },
            ));
        }
        self.attempt_count = self.attempt_count.max(attempt);
        self.retry_owner = Some(owner.to_string());
        let mut part = WirePart::tool("turn-retry", "retry", "running", None);
        if let Some(state) = part.state.as_mut() {
            state.title = Some(reason.to_string());
            state.input = Some(json!({
                "retryOwner": owner,
                "attempt": attempt,
                "maximum": max_attempts,
                "nextRetryAt": next_retry_at,
                "turnId": self.turn_id,
            }));
        }
        self.upsert_part_raw(part);
        if !self.durable {
            return;
        }
        let _ = Store::open().and_then(|store| {
            TurnsDb(&store).update_chat_turn_progress(
                self.host.owners,
                &self.turn_id,
                "retrying",
                self.delivery_state.as_str(),
                self.attempt_count,
                next_retry_at,
            )
        });
        let _ = self.flush();
    }

    pub fn clear_retry_status(&mut self) {
        let before = self.assistant.parts.len();
        self.assistant.parts.retain(|part| part.id != "turn-retry");
        if self.assistant.parts.len() == before {
            return;
        }
        if !self.durable {
            return;
        }
        if let Ok(store) = Store::open() {
            if let Ok(true) = TurnsDb(&store).update_chat_turn_progress(
                self.host.owners,
                &self.turn_id,
                "running",
                self.delivery_state.as_str(),
                self.attempt_count.max(1),
                None,
            ) {
                self.host.observer().turn_accepted(&self.turn_id);
            }
            if self.assistant.parts.is_empty() {
                if let Err(error) = self.host.write_messages(&store, |messages| {
                    let mut message = Turns::message(&store, &self.assistant.id)?
                        .as_ref()
                        .map(stored_to_wire)
                        .unwrap_or_else(|| self.assistant.clone());
                    message.parts.retain(|part| part.id != "turn-retry");
                    messages.save(&self.session_id, message)
                }) {
                    eprintln!(
                        "orx up: could not clear retry status for turn {}: {error:#}",
                        self.turn_id
                    );
                }
            } else {
                let _ = self.flush();
            }
        }
    }

    pub fn mark_native_retry_exhausted(&mut self) {
        if self.retry_owner.as_deref() == Some("native")
            && self
                .assistant
                .parts
                .iter()
                .any(|part| part.id == "turn-retry")
        {
            self.retry_exhausted = true;
        }
    }

    pub fn push_turn_failure(&mut self, kind: &str, message: String, recovery_action: &str) {
        self.clear_retry_status();
        let mut part = WirePart::tool("turn-recovery", "error", "error", Some(message));
        if let Some(state) = part.state.as_mut() {
            let mut input = json!({
                "turnId": self.turn_id,
                "errorKind": kind,
                "recoveryAction": recovery_action,
                "harness": self.harness,
                "profile": self.profile,
            });
            if let Some(reset_at) = self
                .usage_resets
                .account
                .max(self.model.as_ref().and(self.usage_resets.model))
                .filter(|at| *at > system::now_ms())
            {
                input["resetAt"] = json!(reset_at);
            }
            state.input = Some(input);
        }
        classify_turn_failure(&mut part);
        self.upsert_part_raw(part);
    }

    pub fn upsert_part_raw(&mut self, part: WirePart) {
        upsert_preserving_children(&mut self.assistant.parts, part);
    }

    pub fn apply_target_events(&mut self) {
        if let Some(path) = self.target_event_path.as_ref() {
            if let Ok(mut file) = std::fs::File::open(path) {
                if let Ok(length) = file.metadata().map(|metadata| metadata.len()) {
                    if length < self.target_event_offset {
                        self.target_event_offset = 0;
                    }
                    if file.seek(SeekFrom::Start(self.target_event_offset)).is_ok() {
                        let mut pending = String::new();
                        if file
                            .take(TOOL_TARGET_SCAN_BYTES as u64)
                            .read_to_string(&mut pending)
                            .is_ok()
                        {
                            if let Some(complete_end) = pending.rfind('\n').map(|index| index + 1) {
                                for line in pending[..complete_end].lines() {
                                    let Ok(event) = serde_json::from_str::<Value>(line) else {
                                        continue;
                                    };
                                    let (Some(scope), Some(command), Some(resource), Some(target)) = (
                                        event.get("scope").and_then(Value::as_str),
                                        event.get("command").and_then(Value::as_str),
                                        event.get("resource").and_then(Value::as_str),
                                        event.get("target").and_then(Value::as_str),
                                    ) else {
                                        continue;
                                    };
                                    let cwd = event
                                        .get("cwd")
                                        .and_then(Value::as_str)
                                        .unwrap_or_default();
                                    if self.pending_target_events.len() < TOOL_TARGET_INSPECTION_CAP
                                    {
                                        self.pending_target_events.push((
                                            scope.to_string(),
                                            command.to_string(),
                                            cwd.to_string(),
                                            resource.to_string(),
                                            target.to_string(),
                                        ));
                                    }
                                }
                                self.target_event_offset += complete_end as u64;
                            }
                        }
                    }
                }
            }
        }
        let mut claimed = self
            .target_event_bindings
            .values()
            .flatten()
            .cloned()
            .collect::<HashSet<_>>();
        let mut remaining = Vec::new();
        for (scope, command, cwd, resource, target) in
            std::mem::take(&mut self.pending_target_events)
        {
            let bound = self.target_event_bindings.get(&scope).map(Vec::as_slice);
            let part_ids = attach_target_event(
                &mut self.assistant.parts,
                bound,
                &claimed,
                &command,
                &cwd,
                &resource,
                &target,
            );
            if part_ids.is_empty() {
                remaining.push((scope, command, cwd, resource, target));
                continue;
            }
            self.target_event_bindings
                .entry(scope)
                .or_insert_with(|| part_ids.clone());
            claimed.extend(part_ids);
        }
        self.pending_target_events = remaining;
    }

    pub fn persist_native_session_id(&mut self, native_id: &str) -> Result<()> {
        TurnsDb(&Store::open()?).set_chat_session_native_id(
            self.host.owners,
            &self.session_id,
            Some(native_id),
        )?;
        self.native_session_id = Some(native_id.to_string());
        self.native_fork_at = None;
        Ok(())
    }

    pub fn set_native_session_id(&mut self, native_id: &str) {
        if self.native_session_id.as_deref() == Some(native_id) && self.native_fork_at.is_none() {
            return;
        }
        self.native_session_id = Some(native_id.to_string());
        self.native_fork_at = None;
        if let Ok(store) = Store::open() {
            let _ = TurnsDb(&store).set_chat_session_native_id(
                self.host.owners,
                &self.session_id,
                Some(native_id),
            );
        }
    }

    pub fn report_usage(&mut self, mut usage: ContextUsage) {
        if let Some(prev) = &self.context_usage {
            if usage.context_window.is_none() {
                usage.context_window = prev.context_window;
            }
            if usage.compact_at.is_none() {
                usage.compact_at = prev.compact_at;
            }
            if usage.cache_ttl_secs.is_none() {
                usage.cache_ttl_secs = prev.cache_ttl_secs;
            }
            if usage.cache_warmed_at.is_none() {
                usage.cache_warmed_at = prev.cache_warmed_at;
            }
        }
        self.publish_usage(usage);
    }

    pub fn report_compact_at(&mut self, compact_at: Option<u64>) {
        let Some(usage) = &self.context_usage else {
            return;
        };
        if usage.compact_at != compact_at {
            self.publish_usage(ContextUsage {
                compact_at,
                ..usage.clone()
            });
        }
    }

    pub fn publish_usage(&mut self, usage: ContextUsage) {
        if self.context_usage.as_ref() == Some(&usage) {
            return;
        }
        if self.durable {
            let _ = Store::open().and_then(|store| {
                TurnsDb(&store).set_chat_session_context_usage(
                    &self.session_id,
                    &serde_json::to_value(&usage)?,
                )
            });
        }
        self.context_usage = Some(usage.clone());
        self.host.emit(TurnEvent::ChatUsage {
            session_id: self.session_id.to_string(),
            usage: Some(usage),
        });
    }

    pub fn upsert_part(&mut self, part: WirePart) {
        self.clear_retry_status();
        self.upsert_part_raw(part);
    }

    pub fn pending_steer(&self, sent: impl Fn(&SteerMessage) -> bool) -> Option<SteerMessage> {
        self.host
            .observer()
            .pending_steers(&self.session_id)
            .into_iter()
            .find(|steer| sent(steer) && !self.read_steers.contains(&steer.id))
    }

    pub fn record_steer(&mut self, steer: &SteerMessage) {
        self.record_steer_at(steer, self.assistant.parts.len());
    }

    pub fn record_steer_at(&mut self, steer: &SteerMessage, index: usize) {
        self.clear_retry_status();
        let id = format!("steer-{}-{}", steer.id, uuid::Uuid::new_v4());
        let part = WirePart::from_steer(id, steer);
        let pos = index.min(self.assistant.parts.len());
        self.assistant.parts.insert(pos, part);
        self.read_steers.push(steer.id.clone());
        if self.checkpointed {
            self.last_flush = Instant::now() - self.flush_interval();
            self.deferred_flush = true;
            return;
        }
        if let Err(error) = self.flush() {
            eprintln!(
                "orx up: could not save a read steer in chat {}: {error}",
                self.session_id
            );
        }
    }

    pub fn mark_final_text_tail(&mut self) {
        let ids: HashSet<_> = self
            .assistant
            .parts
            .iter()
            .rev()
            .take_while(|part| matches!(part.kind.as_str(), "text" | "reasoning"))
            .map(|part| part.id.clone())
            .collect();
        self.mark_final_text(|part| ids.contains(&part.id));
    }

    pub fn mark_final_text(&mut self, matches: impl Fn(&WirePart) -> bool) {
        for part in &mut self.assistant.parts {
            if part.kind == "text" {
                part.phase = Some(if matches(part) {
                    MessagePhase::FinalAnswer
                } else {
                    MessagePhase::Commentary
                });
            }
        }
    }

    pub fn append_part_text(&mut self, part_id: &str, delta: &str) {
        self.clear_retry_status();
        if let Some(part) = self.assistant.parts.iter_mut().find(|p| p.id == part_id) {
            let text = part.text.get_or_insert_with(String::new);
            text.push_str(delta);
        }
    }

    pub fn push_error(&mut self, message: String) {
        let id = format!("err-{}", self.assistant.parts.len());
        self.assistant
            .parts
            .push(WirePart::tool(id, "error", "error", Some(message)));
    }

    pub(crate) async fn warn_unguarded_git(&mut self) {
        let Ok(Some(warning)) = tokio::task::spawn_blocking(crate::git_guard::unavailable).await
        else {
            return;
        };
        let shown = Store::open()
            .and_then(|store| Turns::messages(&store, &self.session_id))
            .is_ok_and(|messages| {
                messages
                    .iter()
                    .flat_map(|message| stored_to_wire(message).parts)
                    .any(|part| {
                        part.state
                            .is_some_and(|state| state.error.as_ref() == Some(&warning))
                    })
            });
        if !shown {
            self.push_error(warning);
            let _ = self.flush();
        }
    }

    fn flush_interval(&self) -> Duration {
        const SMALL_BYTES: usize = 64 * 1024;
        const LARGE_BYTES: usize = 512 * 1024;
        const EXTRA_MAX_MS: usize = 425;
        const LARGE_BYTES_PER_MS: usize = 2 * 1024;
        const MAX_INTERVAL: Duration = Duration::from_secs(5);
        let bytes = self.last_saved_bytes;
        if bytes <= SMALL_BYTES {
            return FLUSH_INTERVAL;
        }
        let extra =
            ((bytes - SMALL_BYTES) * EXTRA_MAX_MS / (LARGE_BYTES - SMALL_BYTES)).min(EXTRA_MAX_MS);
        let sized = Duration::from_millis((bytes / LARGE_BYTES_PER_MS) as u64).min(MAX_INTERVAL);
        (FLUSH_INTERVAL + Duration::from_millis(extra as u64)).max(sized)
    }

    pub fn flush_due(&self) -> Option<Instant> {
        let interval = self.flush_interval();
        let reply = self.deferred_flush.then(|| self.last_flush + interval);
        reply.into_iter().chain(self.retry_delivery_at).min()
    }

    pub fn maybe_flush_at(
        &mut self,
        keeper: &keep::KeptHandle,
        offset: u64,
        state: &impl Serialize,
    ) {
        let tool_states = tool_state_signature(&self.assistant.parts);
        let unattempted_state = tool_states != self.last_flushed_tool_states
            && tool_states != self.last_attempted_tool_states
            && self.last_saved_bytes <= EAGER_FLUSH_BYTES;
        if unattempted_state || self.last_flush.elapsed() >= self.flush_interval() {
            self.last_attempted_tool_states = tool_states;
            if let Err(error) = self.flush_at(keeper, offset, state) {
                eprintln!("orx up: could not save turn {}: {error:#}", self.turn_id);
            }
        } else {
            self.deferred_flush = true;
        }
    }

    pub fn flush_at(
        &mut self,
        keeper: &keep::KeptHandle,
        offset: u64,
        state: &impl Serialize,
    ) -> Result<()> {
        let state_json = json!({
            "ctx": self.ctx_checkpoint(),
            "harness": state,
        });
        self.save(crate::db::TurnCheckpointWrite::Set {
            turn_id: &self.turn_id.clone(),
            keep_id: keeper.id(),
            offset,
            state_json: &state_json,
        })?;
        self.checkpointed = true;
        keeper.ack(offset);
        Ok(())
    }

    pub fn ctx_checkpoint(&self) -> CtxCheckpoint {
        CtxCheckpoint {
            delivery_state: Some(self.delivery_state),
            attempt_count: self.attempt_count,
            usage_execution_id: self.usage_execution_id.clone(),
            native_message_models: self.native_message_models.clone(),
            native_usage_scopes: self.native_usage_scopes.clone(),
            retry_owner: self.retry_owner.clone(),
            retry_started_emitted: self.retry_started_emitted,
            retry_exhausted: self.retry_exhausted,
            orx_retry_count: self.orx_retry_count,
            terminal_error: self.terminal_error.clone(),
            usage_resets: self.usage_resets.clone(),
            native_session_id: self.native_session_id.clone(),
            native_message_id: self.native_message_id.clone(),
            context_usage: self.context_usage.clone(),
            target_event_offset: self.target_event_offset,
            pending_target_events: self.pending_target_events.clone(),
            target_event_bindings: self.target_event_bindings.clone(),
            continuation: self.continuation,
        }
    }

    pub fn restore_checkpoint(
        &mut self,
        checkpoint: &crate::db::StoredTurnCheckpoint,
    ) -> Result<()> {
        let mut state = checkpoint.state_json.clone();
        let ctx: CtxCheckpoint = serde_json::from_value(state["ctx"].take()).map_err(|error| {
            anyhow!(
                "turn {} has an unreadable checkpoint: {error}",
                self.turn_id
            )
        })?;
        if let Some(delivery_state) = ctx.delivery_state {
            self.delivery_state = delivery_state;
        }
        self.attempt_count = ctx.attempt_count;
        if !ctx.usage_execution_id.is_empty() {
            self.usage_execution_id = ctx.usage_execution_id;
        }
        self.native_message_models = ctx.native_message_models;
        self.native_usage_scopes = ctx.native_usage_scopes;
        self.retry_owner = ctx.retry_owner;
        self.retry_started_emitted = ctx.retry_started_emitted;
        self.retry_exhausted = ctx.retry_exhausted;
        self.orx_retry_count = ctx.orx_retry_count;
        self.terminal_error = ctx.terminal_error;
        self.usage_resets = ctx.usage_resets;
        self.native_session_id = ctx.native_session_id.or(self.native_session_id.take());
        self.native_message_id = ctx.native_message_id;
        self.context_usage = ctx.context_usage.or(self.context_usage.take());
        self.target_event_offset = ctx.target_event_offset;
        self.pending_target_events = ctx.pending_target_events;
        self.target_event_bindings = ctx.target_event_bindings;
        self.continuation = ctx.continuation;
        self.checkpointed = true;
        self.last_flush = Instant::now() - self.flush_interval();
        self.resume = Some(Resume {
            keep_id: checkpoint.keep_id.clone(),
            offset: checkpoint.offset,
            state: state["harness"].take(),
        });
        Ok(())
    }

    pub fn flush(&mut self) -> Result<()> {
        let turn_id = self.turn_id.clone();
        let stale = self.checkpointed && self.deferred_flush;
        let checkpoint = if stale {
            crate::db::TurnCheckpointWrite::Clear { turn_id: &turn_id }
        } else {
            crate::db::TurnCheckpointWrite::Keep
        };
        self.save(checkpoint)?;
        self.checkpointed &= !stale;
        Ok(())
    }

    fn save(&mut self, checkpoint: crate::db::TurnCheckpointWrite<'_>) -> Result<()> {
        self.last_flush = Instant::now();
        self.deferred_flush = false;
        if self
            .retry_delivery_at
            .is_some_and(|at| self.last_flush >= at)
        {
            self.mark_delivery(self.delivery_state);
        }
        if self.assistant.parts.is_empty() {
            return TurnsDb(&Store::open()?).write_chat_turn_checkpoint(checkpoint);
        }

        self.apply_target_events();
        cap_tool_parts(&mut self.assistant.parts);

        let tool_states = tool_state_signature(&self.assistant.parts);
        let output_bytes = settled_output_bytes(&self.assistant.parts);
        let store = Store::open()?;
        if self.assistant.completed_at.is_none()
            && self.read_steers.is_empty()
            && tool_states == self.last_flushed_tool_states
            && output_bytes == self.last_flushed_output_bytes
        {
            store_sql::skip_flush(&mut store.conn())?;
        }

        let has_prompt = self
            .assistant
            .parts
            .iter()
            .any(|part| part.prompt.is_some());
        let host = self.host.clone();
        let bytes = host.write_messages(&store, |messages| {
            if has_prompt {
                if let Some(stored) = Turns::message(&store, &self.assistant.id)? {
                    self.adopt_resolved_prompts(&stored);
                }
            }

            TurnsDb(&store).write_chat_turn_checkpoint(checkpoint)?;
            let mut message = self.assistant.clone();
            let bytes = messages.upsert_message(&self.session_id, &mut message, Some(self))?;
            for id in &self.read_steers {
                host.owners.chats.consume_queued_steer(&store, id)?;
            }
            Ok(bytes)
        })?;
        if let Some(bytes) = bytes {
            self.last_saved_bytes = bytes;
        }
        for id in self.read_steers.drain(..) {
            host.observer().steer_consumed(&self.session_id, &id);
        }

        let asking = self.assistant.parts.iter().find_map(|part| {
            part.prompt
                .as_ref()
                .filter(|prompt| !prompt.resolved)
                .map(|prompt| prompt.kind.clone())
        });
        if asking != self.asking {
            if let Some(session) = self
                .host
                .owners
                .chats
                .get_chat_session(&store, &self.session_id)?
            {
                self.host
                    .observer()
                    .session_view(Store::open().ok().as_ref(), &session)(true);
            }
            self.asking = asking;
        }
        self.last_flushed_tool_states = tool_states;
        self.last_attempted_tool_states = self.last_flushed_tool_states.clone();
        self.last_flushed_output_bytes = output_bytes;
        Ok(())
    }

    fn adopt_resolved_prompts(&mut self, stored: &StoredChatMessage) {
        let persisted = stored_parts(stored);
        for part in &mut self.assistant.parts {
            let Some(prompt) = part.prompt.as_mut() else {
                continue;
            };
            let stored_prompt = persisted
                .iter()
                .find(|p| p.id == part.id)
                .and_then(|p| p.prompt.as_ref());
            let Some(stored_prompt) = stored_prompt.filter(|p| p.resolved) else {
                continue;
            };
            prompt.clone_from(stored_prompt);
        }
    }
}
