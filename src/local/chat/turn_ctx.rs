use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::attachments::rebase_prepared_attachment_paths;
use super::steering::{SteerMessage, SteerReceiver};
use super::targets::{
    attach_target_event, cap_tool_parts, TOOL_TARGET_INSPECTION_CAP, TOOL_TARGET_SCAN_BYTES,
};
use super::wire::{
    classify_turn_failure, find_part_mut, message_json, session_json, upsert_preserving_children,
    ContextUsage, MessagePhase, WireMessage, WirePart,
};
use super::{handoff, ChatHost, DeliveryState};
use crate::error::{anyhow, Result};
use crate::local::model::LocalProject;
use crate::store::{Store, StoredChatMessage, StoredChatSession, StoredChatTurn};

const FLUSH_INTERVAL: Duration = Duration::from_millis(75);

fn tool_state_signature(parts: &[WirePart]) -> Vec<(String, String)> {
    fn collect(parts: &[WirePart], parent: &str, states: &mut Vec<(String, String)>) {
        for part in parts {
            let path = if parent.is_empty() {
                part.id.clone()
            } else {
                format!("{parent}/{}", part.id)
            };
            if let Some(state) = &part.state {
                states.push((path.clone(), state.status.clone()));
            }
            collect(&part.children, &path, states);
        }
    }

    let mut states = Vec::new();
    collect(parts, "", &mut states);
    states
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnOverrides {
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub clear_model: bool,
    pub service_tier: Option<String>,
    pub permission_mode: Option<String>,
    #[serde(skip)]
    pub(crate) permission_revision: Option<u64>,
    pub plan_mode: Option<bool>,
    #[serde(skip)]
    pub(crate) plan_revision: Option<u64>,
    pub reasoning_level: Option<String>,
}

impl TurnOverrides {
    fn apply_explicit(&mut self, next: &Self) {
        if next.clear_model {
            self.model = None;
            self.clear_model = true;
        } else if next.model.is_some() {
            self.model.clone_from(&next.model);
            self.clear_model = false;
        }
        if next.service_tier.is_some() {
            self.service_tier.clone_from(&next.service_tier);
        }
        if next.permission_mode.is_some() {
            self.permission_mode.clone_from(&next.permission_mode);
            self.permission_revision = next.permission_revision;
        }
        if next.plan_mode.is_some() {
            self.plan_mode = next.plan_mode;
            self.plan_revision = next.plan_revision;
        }
        if next.reasoning_level.is_some() {
            self.reasoning_level.clone_from(&next.reasoning_level);
        }
    }
}

pub(super) fn stamp_turn_revisions(
    overrides: &mut TurnOverrides,
    session_id: &str,
    plan_changes: &mut HashMap<String, (u64, bool)>,
    permission_changes: &mut HashMap<String, (u64, String)>,
) {
    if overrides.plan_revision.is_none() {
        if let Some(plan_mode) = overrides.plan_mode {
            let revision = plan_changes
                .get(session_id)
                .map_or(1, |(revision, _)| revision + 1);
            plan_changes.insert(session_id.to_string(), (revision, plan_mode));
            overrides.plan_revision = Some(revision);
        }
    }
    if overrides.permission_revision.is_none() {
        if let Some(permission_mode) = overrides.permission_mode.as_ref() {
            let revision = permission_changes
                .get(session_id)
                .map_or(1, |(revision, _)| revision + 1);
            permission_changes.insert(session_id.to_string(), (revision, permission_mode.clone()));
            overrides.permission_revision = Some(revision);
        }
    }
}

pub(super) fn resolve_plan_change(
    changes: &HashMap<String, (u64, bool)>,
    session_id: &str,
    requested: bool,
    revision: Option<u64>,
) -> (u64, bool) {
    match (revision, changes.get(session_id).copied()) {
        (Some(revision), Some((latest, mode))) if latest > revision => (latest, mode),
        (Some(revision), _) => (revision, requested),
        (None, latest) => {
            let revision = latest.map_or(1, |(revision, _)| revision + 1);
            (revision, requested)
        }
    }
}

pub(super) fn resolve_permission_change(
    changes: &HashMap<String, (u64, String)>,
    session_id: &str,
    requested: String,
    revision: Option<u64>,
) -> (u64, String) {
    match (revision, changes.get(session_id)) {
        (Some(revision), Some((latest, mode))) if *latest > revision => (*latest, mode.clone()),
        (Some(revision), _) => (revision, requested),
        (None, latest) => {
            let revision = latest.map_or(1, |(revision, _)| revision + 1);
            (revision, requested)
        }
    }
}

pub struct TurnCtx {
    pub profile: Option<String>,
    pub host: Arc<ChatHost>,
    pub turn_id: String,
    asking: Option<String>,
    durable: bool,
    pub(super) usage_execution_id: String,
    pub(crate) native_message_models: HashMap<String, crate::store::InvocationIdentity>,
    pub(crate) native_usage_scopes: HashSet<String>,
    pub(super) delivery_state: DeliveryState,
    retry_delivery_at: Option<Instant>,
    pub(super) attempt_count: i64,
    pub(super) retry_owner: Option<String>,
    retry_started_emitted: bool,
    retry_exhausted: bool,
    setup_failure_reason: Option<&'static str>,
    pub(crate) orx_retry_started: Option<Instant>,
    orx_retry_count: u32,
    pub(crate) terminal_error: Option<(String, String)>,
    pub(crate) usage_reset_at: Option<i64>,
    pub session_id: String,
    pub harness: String,
    pub native_session_id: Option<String>,
    pub native_fork_at: Option<String>,
    pub native_message_id: Option<String>,
    pub model: Option<String>,
    pub reset_codex_model: bool,
    pub service_tier: Option<String>,
    pub permission_mode: Option<crate::local::harness::PermissionMode>,
    pub plan_mode: bool,
    pub plan_reset_pending: bool,
    pub reasoning_level: Option<String>,
    pub project: LocalProject,
    pub text: String,
    pub assistant: WireMessage,
    pub context_usage: Option<ContextUsage>,
    pub steering: Option<SteerReceiver>,
    last_flush: Instant,
    deferred_flush: bool,
    read_steers: Vec<String>,
    last_flushed_tool_states: Vec<(String, String)>,
    last_attempted_tool_states: Vec<(String, String)>,
    last_saved: Option<SavedMessageSnapshot>,
    pub(super) target_event_path: Option<PathBuf>,
    pub(super) target_event_offset: u64,
    pending_target_events: Vec<(String, String, String, String, String)>,
    target_event_bindings: HashMap<String, Vec<String>>,
    pub continuation: bool,
    pub resume: Option<Resume>,
    checkpointed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SavedMessageSnapshot {
    parts_json: String,
    completed_at: Option<i64>,
    result_native_session_id: Option<String>,
    result_native_message_id: Option<String>,
    native_harness: String,
}

#[derive(Debug, Clone)]
pub struct Resume {
    pub keep_id: String,
    pub offset: u64,
    pub state: Value,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct CtxCheckpoint {
    delivery_state: Option<DeliveryState>,
    attempt_count: i64,
    usage_execution_id: String,
    native_message_models: HashMap<String, crate::store::InvocationIdentity>,
    native_usage_scopes: HashSet<String>,
    retry_owner: Option<String>,
    retry_started_emitted: bool,
    retry_exhausted: bool,
    orx_retry_count: u32,
    terminal_error: Option<(String, String)>,
    native_session_id: Option<String>,
    native_message_id: Option<String>,
    context_usage: Option<ContextUsage>,
    target_event_offset: u64,
    pending_target_events: Vec<(String, String, String, String, String)>,
    target_event_bindings: HashMap<String, Vec<String>>,
    continuation: bool,
}

pub(super) fn turn_ctx_from_stored(
    host: Arc<ChatHost>,
    store: &Store,
    session: &StoredChatSession,
    project: LocalProject,
    turn: &StoredChatTurn,
    assistant: WireMessage,
) -> Result<TurnCtx> {
    let mut text = rebase_prepared_attachment_paths(&turn.prepared_input);
    if let Some(flags) = &turn.flag_input {
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str(flags);
    }
    let position = handoff::position_for(store, session)?;
    if position.switched || position.since.is_none() || session.native_fork_at.is_some() {
        let prompt = turn
            .user_message_id
            .as_deref()
            .or(session.active_leaf_id.as_deref());
        let context = handoff::context(
            store,
            session,
            prompt,
            position.since.as_deref(),
            position.context_window,
        )?;
        if !context.is_empty() {
            text = format!("{context}\n\n{text}");
        }
    }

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
        usage_reset_at: None,
        session_id: session.id.clone(),
        harness: session.harness.clone(),
        native_session_id: session.native_session_id.clone(),
        native_fork_at: session.native_fork_at.clone(),
        native_message_id: None,
        model: session.model.clone(),
        reset_codex_model: serde_json::from_str::<TurnOverrides>(&turn.settings_json)
            .is_ok_and(|settings| settings.clear_model),
        service_tier: session.service_tier.clone(),
        permission_mode: session
            .permission_mode
            .as_deref()
            .and_then(|mode| crate::local::harness::permission_mode_for(&session.harness, mode)),
        plan_mode: session.plan_mode,
        plan_reset_pending: session.plan_reset_pending,
        reasoning_level: session.reasoning_level.clone(),
        project,
        text,
        assistant,
        context_usage: session
            .context_usage_json
            .as_deref()
            .and_then(|json| serde_json::from_str(json).ok()),
        steering: None,
        last_flush: Instant::now() - FLUSH_INTERVAL,
        deferred_flush: false,
        read_steers: Vec::new(),
        last_flushed_tool_states: Vec::new(),
        last_attempted_tool_states: Vec::new(),
        last_saved: None,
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
    pub(crate) fn record_cumulative_usage(
        &self,
        native_scope: &str,
        native_turn: &str,
        model: Option<&str>,
        total: crate::store::TokenUsage,
        last: crate::store::TokenUsage,
    ) {
        if !self.durable {
            return;
        }
        if let Err(error) = Store::open().and_then(|store| {
            store.record_cumulative_usage(
                &self.usage_execution_id,
                &self.harness,
                native_scope,
                native_turn,
                model,
                &total,
                &last,
            )
        }) {
            eprintln!("orx up: could not persist cumulative usage: {error}");
        }
    }

    pub(crate) fn record_native_aggregate(
        &self,
        prefix: &str,
        native_scope: &str,
        samples: &[(
            String,
            Option<String>,
            crate::store::TokenUsage,
            Option<crate::store::Cost>,
        )],
    ) {
        if !self.durable {
            return;
        }
        if let Err(error) = Store::open().and_then(|store| {
            store.replace_native_usage_aggregate(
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

    pub(crate) fn usage_execution_id(&self) -> Option<&str> {
        self.durable.then_some(self.usage_execution_id.as_str())
    }

    pub(crate) fn attempt_count_for_usage(&self) -> i64 {
        self.attempt_count
    }

    pub(crate) fn record_native_usage(
        &self,
        sample_id: &str,
        model: Option<&str>,
        provider: Option<&str>,
        usage: crate::store::TokenUsage,
        cost: Option<crate::store::Cost>,
    ) {
        if !self.durable {
            return;
        }
        let cost = match &cost {
            Some(cost) => crate::store::SampleCost::Reported(cost),
            None => crate::store::SampleCost::Unreported { one_request: false },
        };
        if let Err(error) = Store::open().and_then(|store| {
            store.record_usage_sample(
                &self.usage_execution_id,
                sample_id,
                &self.harness,
                model,
                provider,
                &usage,
                cost,
            )
        }) {
            eprintln!("orx up: could not persist native token usage: {error}");
        }
    }

    pub fn http(&self) -> &reqwest::Client {
        &self.host.http
    }

    pub fn delivery_state(&self) -> DeliveryState {
        self.delivery_state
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
            store.update_chat_turn_progress(
                &self.turn_id,
                "running",
                delivery.as_str(),
                self.attempt_count.max(1),
                None,
            )
        });
        if delivery == DeliveryState::Accepted
            && saved.as_ref().is_err_and(crate::store::is_db_locked)
        {
            if !retrying {
                eprintln!(
                    "orx up: store busy recording acceptance of turn {}. Retrying.",
                    self.turn_id
                );
            }
            self.retry_delivery_at =
                Some(Instant::now() + crate::config::paced(Duration::from_secs(1)));
            return Ok(());
        }
        saved
    }

    pub fn mark_terminal_failure(&mut self, kind: impl Into<String>, message: impl Into<String>) {
        self.terminal_error = Some((kind.into(), message.into()));
    }

    pub(crate) fn mark_setup_failure(&mut self, kind: &'static str, error: &crate::error::Error) {
        self.setup_failure_reason = error
            .downcast_ref::<crate::local::harness::SetupFailure>()
            .map(|failure| failure.reason);
        self.mark_delivery(DeliveryState::NotSent);
        self.mark_terminal_failure(kind, error.to_string());
    }

    pub(crate) fn exhausted_retry_properties(&self, owner: &str, kind: &str) -> Option<Value> {
        self.retry_exhausted.then(|| {
            json!({
                "harness": self.harness,
                "owner": owner,
                "reason": self.setup_failure_reason.unwrap_or(kind),
                "attempt": self.attempt_count,
            })
        })
    }

    pub fn mark_usage_reset_at(&mut self, reset_at: i64) {
        self.usage_reset_at = Some(reset_at);
    }

    pub fn schedule_orx_retry(&mut self, explicit: Option<Duration>) -> Option<(u32, Duration)> {
        let started = *self.orx_retry_started.get_or_insert_with(Instant::now);
        let retry_number = self.orx_retry_count + 1;
        let Some(delay) =
            crate::local::harness::orx_retry_delay(&self.turn_id, retry_number, explicit)
        else {
            self.retry_exhausted = self.orx_retry_count > 0;
            return None;
        };
        if started.elapsed() + delay > crate::local::harness::ORX_RETRY_BUDGET {
            self.retry_exhausted = self.orx_retry_count > 0;
            return None;
        }
        self.orx_retry_count = retry_number;
        Some((retry_number, crate::config::paced(delay)))
    }

    pub fn orx_retry_remaining(&self) -> Option<Duration> {
        self.orx_retry_started.map(|started| {
            crate::local::harness::ORX_RETRY_BUDGET.saturating_sub(started.elapsed())
        })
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
            crate::telemetry::capture(
                "chat_retry_started",
                json!({
                    "harness": self.harness,
                    "owner": owner,
                    "reason": if owner == "native" {
                        "provider_transient"
                    } else {
                        "local_control_plane"
                    },
                    "attempt": attempt,
                }),
            );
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
            store.update_chat_turn_progress(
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
            let _ = store.update_chat_turn_progress(
                &self.turn_id,
                "running",
                self.delivery_state.as_str(),
                self.attempt_count.max(1),
                None,
            );
            if self.assistant.parts.is_empty() {
                if let Ok(parts_json) = serde_json::to_string(&self.assistant.parts) {
                    let _ = store.upsert_chat_message(&StoredChatMessage {
                        id: self.assistant.id.clone(),
                        session_id: self.session_id.clone(),
                        role: self.assistant.role.clone(),
                        parts_json,
                        created_at: self.assistant.created_at,
                        completed_at: self.assistant.completed_at,
                        parent_id: self.assistant.parent_id.clone(),
                        base_native_session_id: None,
                        result_native_session_id: None,
                        result_native_message_id: None,
                        native_harness: None,
                    });
                    self.host.emit(
                        "chat.message",
                        message_json(&self.assistant, &self.session_id),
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

    pub(super) fn push_turn_failure(&mut self, kind: &str, message: String, recovery_action: &str) {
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
            if let Some(reset_at) = self.usage_reset_at {
                input["resetAt"] = json!(reset_at);
            }
            state.input = Some(input);
        }
        classify_turn_failure(&mut part);
        self.upsert_part_raw(part);
    }

    pub(crate) fn upsert_part_raw(&mut self, part: WirePart) {
        upsert_preserving_children(&mut self.assistant.parts, part);
    }

    fn apply_target_events(&mut self) {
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
        Store::open()?.set_chat_session_native_id(&self.session_id, Some(native_id))?;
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
            let _ = store.set_chat_session_native_id(&self.session_id, Some(native_id));
        }
    }

    pub fn set_title(&self, title: &str) {
        let title = title.trim();
        if title.is_empty() {
            return;
        }
        if let Ok(store) = Store::open() {
            match store.set_chat_session_title_if_placeholder(&self.session_id, title) {
                Ok(true) => {}
                _ => return,
            }
            if let Ok(Some(session)) = store.get_chat_session(&self.session_id) {
                self.host.emit(
                    "chat.session",
                    json!({ "session": session_json(&session, true) }),
                );
            }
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

    fn publish_usage(&mut self, usage: ContextUsage) {
        if self.context_usage.as_ref() == Some(&usage) {
            return;
        }
        if self.durable {
            let _ = Store::open().and_then(|store| {
                store.set_chat_session_context_usage(
                    &self.session_id,
                    &serde_json::to_string(&usage)?,
                )
            });
        }
        self.context_usage = Some(usage.clone());
        self.host.emit(
            "chat.usage",
            json!({ "sessionId": self.session_id, "usage": usage }),
        );
    }

    pub fn upsert_part(&mut self, part: WirePart) {
        self.clear_retry_status();
        self.upsert_part_raw(part);
    }

    pub fn pending_steer_sent_as(&self, text: &str) -> Option<SteerMessage> {
        self.host
            .pending_steers
            .lock()
            .unwrap()
            .get(&self.session_id)?
            .iter()
            .find(|steer| steer.text == text && !self.read_steers.contains(&steer.id))
            .cloned()
    }

    pub fn record_steer(&mut self, steer: &SteerMessage) {
        self.record_steer_at(steer, self.assistant.parts.len());
    }

    pub fn record_steer_at(&mut self, steer: &SteerMessage, index: usize) {
        self.clear_retry_status();
        let part = WirePart {
            orx: steer.orx.clone(),
            ..WirePart::steer(format!("steer-{}", uuid::Uuid::new_v4()), &steer.display)
        };
        let pos = index.min(self.assistant.parts.len());
        self.assistant.parts.insert(pos, part);
        self.read_steers.push(steer.id.clone());
        if self.checkpointed {
            self.last_flush = Instant::now() - FLUSH_INTERVAL;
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

    pub fn upsert_part_preserving_children(&mut self, part: WirePart) {
        self.clear_retry_status();
        self.upsert_part_raw(part);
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

    pub fn upsert_child(&mut self, parent_id: &str, part: WirePart) {
        self.clear_retry_status();
        if let Some(parent) = find_part_mut(&mut self.assistant.parts, parent_id) {
            upsert_preserving_children(&mut parent.children, part);
        }
    }

    pub fn append_child_text(
        &mut self,
        parent_id: &str,
        child_id: &str,
        delta: &str,
        make: impl FnOnce() -> WirePart,
    ) {
        self.clear_retry_status();
        let Some(parent) = find_part_mut(&mut self.assistant.parts, parent_id) else {
            return;
        };
        if !parent.children.iter().any(|p| p.id == child_id) {
            parent.children.push(make());
        }
        if let Some(child) = parent.children.iter_mut().find(|p| p.id == child_id) {
            child.text.get_or_insert_with(String::new).push_str(delta);
        }
    }

    pub fn push_error(&mut self, message: String) {
        let id = format!("err-{}", self.assistant.parts.len());
        self.assistant
            .parts
            .push(WirePart::tool(id, "error", "error", Some(message)));
    }

    fn flush_interval(&self) -> Duration {
        const SMALL_BYTES: usize = 64 * 1024;
        const LARGE_BYTES: usize = 512 * 1024;
        const EXTRA_MAX_MS: usize = 425;
        let bytes = self
            .last_saved
            .as_ref()
            .map_or(0, |saved| saved.parts_json.len());
        if bytes <= SMALL_BYTES {
            return FLUSH_INTERVAL;
        }
        let extra =
            ((bytes - SMALL_BYTES) * EXTRA_MAX_MS / (LARGE_BYTES - SMALL_BYTES)).min(EXTRA_MAX_MS);
        FLUSH_INTERVAL + Duration::from_millis(extra as u64)
    }

    pub fn maybe_flush(&mut self) {
        let tool_states = tool_state_signature(&self.assistant.parts);
        let unattempted_state = tool_states != self.last_flushed_tool_states
            && tool_states != self.last_attempted_tool_states;
        if unattempted_state || self.last_flush.elapsed() >= self.flush_interval() {
            self.last_attempted_tool_states = tool_states;
            let _ = self.flush();
        } else {
            self.deferred_flush = true;
        }
    }

    pub fn flush_due(&self) -> impl std::future::Future<Output = ()> + Send + 'static {
        let interval = self.flush_interval();
        let reply = self.deferred_flush.then(|| self.last_flush + interval);
        let due = reply.into_iter().chain(self.retry_delivery_at).min();
        async move {
            match due {
                Some(due) => tokio::time::sleep_until(due.into()).await,
                None => std::future::pending().await,
            }
        }
    }

    pub fn maybe_flush_at(
        &mut self,
        keeper: &crate::keep::KeptHandle,
        offset: u64,
        state: &impl Serialize,
    ) {
        let tool_states = tool_state_signature(&self.assistant.parts);
        let unattempted_state = tool_states != self.last_flushed_tool_states
            && tool_states != self.last_attempted_tool_states;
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
        keeper: &crate::keep::KeptHandle,
        offset: u64,
        state: &impl Serialize,
    ) -> Result<()> {
        let state_json = serde_json::to_string(&json!({
            "ctx": self.ctx_checkpoint(),
            "harness": state,
        }))?;
        self.flush_with(crate::store::TurnCheckpointWrite::Set {
            turn_id: &self.turn_id.clone(),
            keep_id: keeper.id(),
            offset,
            state_json: &state_json,
        })?;
        self.checkpointed = true;
        keeper.ack(offset);
        Ok(())
    }

    fn ctx_checkpoint(&self) -> CtxCheckpoint {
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
            native_session_id: self.native_session_id.clone(),
            native_message_id: self.native_message_id.clone(),
            context_usage: self.context_usage.clone(),
            target_event_offset: self.target_event_offset,
            pending_target_events: self.pending_target_events.clone(),
            target_event_bindings: self.target_event_bindings.clone(),
            continuation: self.continuation,
        }
    }

    pub(crate) fn restore_checkpoint(
        &mut self,
        checkpoint: &crate::store::StoredTurnCheckpoint,
    ) -> Result<()> {
        let mut state: Value = serde_json::from_str(&checkpoint.state_json).map_err(|error| {
            anyhow!(
                "turn {} has an unreadable checkpoint: {error}",
                self.turn_id
            )
        })?;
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
        self.native_session_id = ctx.native_session_id.or(self.native_session_id.take());
        self.native_message_id = ctx.native_message_id;
        self.context_usage = ctx.context_usage.or(self.context_usage.take());
        self.target_event_offset = ctx.target_event_offset;
        self.pending_target_events = ctx.pending_target_events;
        self.target_event_bindings = ctx.target_event_bindings;
        self.continuation = ctx.continuation;
        self.checkpointed = true;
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
            crate::store::TurnCheckpointWrite::Clear { turn_id: &turn_id }
        } else {
            crate::store::TurnCheckpointWrite::Keep
        };
        self.flush_with(checkpoint)?;
        self.checkpointed &= !stale;
        Ok(())
    }

    fn flush_with(&mut self, checkpoint: crate::store::TurnCheckpointWrite<'_>) -> Result<()> {
        self.save(checkpoint)?;
        let host = self.host.clone();
        let session_id = self.session_id.clone();
        self.read_steers
            .retain(|id| !host.forget_steer(&session_id, id));
        Ok(())
    }

    fn save(&mut self, checkpoint: crate::store::TurnCheckpointWrite<'_>) -> Result<()> {
        self.last_flush = Instant::now();
        self.deferred_flush = false;
        if self
            .retry_delivery_at
            .is_some_and(|at| self.last_flush >= at)
        {
            self.mark_delivery(self.delivery_state);
        }
        if self.assistant.parts.is_empty() {
            return Store::open()?.write_chat_turn_checkpoint(checkpoint);
        }
        self.apply_target_events();
        cap_tool_parts(&mut self.assistant.parts);
        let store = Store::open()?;
        // A prompt card the harness surfaced mid-turn (opencode's inline
        // permission/question) may be answered *while the turn is still running*
        // — `respond` flips its `resolved` flag on the persisted message from a
        // different task. This in-memory copy still has it `false`, so a naive
        // rewrite would revert the card to actionable. Carry forward any
        // already-resolved flag from the store, then persist — under `msg_write`
        // so the read+write is atomic against a concurrent `mark_prompt_resolved`
        // (else that reconcile-then-clobber is a lost update). Only pay the lock
        // when this message actually carries a prompt part.
        let has_prompt = self.assistant.parts.iter().any(|p| p.prompt.is_some());
        {
            let host = self.host.clone();
            let _guard = has_prompt.then(|| host.msg_write.lock().unwrap());
            let stored = if has_prompt || self.last_saved.is_none() {
                store.get_chat_message(&self.assistant.id)?
            } else {
                None
            };
            if has_prompt {
                self.adopt_resolved_prompts(stored.as_ref());
            }
            let parts_json = serde_json::to_string(&self.assistant.parts)?;
            let snapshot = SavedMessageSnapshot {
                parts_json: parts_json.clone(),
                completed_at: self.assistant.completed_at,
                result_native_session_id: self.native_session_id.clone(),
                result_native_message_id: self.native_message_id.clone(),
                native_harness: self.harness.clone(),
            };
            let unchanged = if has_prompt || self.last_saved.is_none() {
                stored.as_ref().is_some_and(|stored| {
                    stored.parts_json == snapshot.parts_json
                        && stored.completed_at == snapshot.completed_at
                        && stored.result_native_session_id == snapshot.result_native_session_id
                        && stored.result_native_message_id == snapshot.result_native_message_id
                        && stored.native_harness.as_deref()
                            == Some(snapshot.native_harness.as_str())
                })
            } else {
                self.last_saved.as_ref() == Some(&snapshot)
            };
            if unchanged {
                store.write_chat_turn_checkpoint(checkpoint)?;
            } else {
                let mut wire_assistant = self.assistant.clone();
                wire_assistant.parent_id = store.upsert_chat_message_with_checkpoint(
                    &StoredChatMessage {
                        id: wire_assistant.id.clone(),
                        session_id: self.session_id.clone(),
                        role: wire_assistant.role.clone(),
                        parts_json,
                        created_at: wire_assistant.created_at,
                        completed_at: wire_assistant.completed_at,
                        parent_id: None,
                        base_native_session_id: None,
                        result_native_session_id: self.native_session_id.clone(),
                        result_native_message_id: self.native_message_id.clone(),
                        native_harness: Some(self.harness.clone()),
                    },
                    checkpoint,
                )?;
                self.host.emit(
                    "chat.message",
                    message_json(&wire_assistant, &self.session_id),
                );
            }
            self.last_saved = Some(snapshot);
        }
        let asking = self.assistant.parts.iter().find_map(|part| {
            part.prompt
                .as_ref()
                .filter(|prompt| !prompt.resolved)
                .map(|prompt| prompt.kind.clone())
        });
        if asking != self.asking {
            if let Some(session) = store.get_chat_session(&self.session_id)? {
                self.host.emit(
                    "chat.session",
                    json!({ "session": session_json(&session, true) }),
                );
            }
            self.asking = asking;
        }
        self.last_flushed_tool_states = tool_state_signature(&self.assistant.parts);
        self.last_attempted_tool_states = self.last_flushed_tool_states.clone();
        Ok(())
    }

    fn adopt_resolved_prompts(&mut self, stored: Option<&StoredChatMessage>) {
        let Some(stored) = stored else {
            return;
        };
        let persisted: Vec<WirePart> = serde_json::from_str(&stored.parts_json).unwrap_or_default();
        for part in self.assistant.parts.iter_mut() {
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
            prompt.resolved = true;
            if prompt.answers.is_empty()
                && prompt.approved.is_none()
                && prompt.note.is_none()
                && prompt.annotations.is_empty()
            {
                prompt.answers = stored_prompt.answers.clone();
                prompt.approved = stored_prompt.approved;
                prompt.note = stored_prompt.note.clone();
                prompt.annotations = stored_prompt.annotations.clone();
                prompt.answered_by = stored_prompt.answered_by.clone();
            }
        }
    }
}
