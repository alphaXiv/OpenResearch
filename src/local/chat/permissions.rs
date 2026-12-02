use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use serde_json::{json, Value};

use super::prompts::mark_prompt_resolved;
use super::wire::{message_json, WireMessage, WirePart, WirePrompt};
use super::ChatHost;
use crate::error::{anyhow, Result};
use crate::store::{now_ms, Store, StoredChatMessage, StoredChatSession};

const BRIDGE_ANSWER_TIMEOUT: Duration = Duration::from_secs(55 * 60);

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "behavior", rename_all = "lowercase")]
pub enum PermissionDecision {
    Allow {
        #[serde(rename = "updatedInput", skip_serializing_if = "Option::is_none")]
        updated_input: Option<Value>,
    },
    Deny {
        message: String,
    },
}

impl PermissionDecision {
    pub(super) fn deny(message: impl Into<String>) -> Self {
        Self::Deny {
            message: message.into(),
        }
    }
}

pub(super) struct PendingPermission {
    pub(super) session_id: String,
    pub(super) tx: Option<tokio::sync::oneshot::Sender<PermissionDecision>>,
    held: u64,
}

/// The card-less tier of plan-mode permission policy: `Some(decision)` where
/// the answer is unambiguous, `None` where the user must decide (a card).
///
/// Read-only Bash allows — the PreToolUse hook normally short-circuits these
/// before the permission tool ever fires; this keeps behavior right if the
/// hook wasn't wired. WebFetch/WebSearch are read-only research that plan mode
/// denies natively (verified on claude 2.1.197) — exactly what planning needs,
/// so allow. File edits DENY: with a permission tool configured the CLI
/// *delegates* plan mode's edit block to it (verified: an allow here creates
/// files mid-plan), so this branch IS the plan-mode safety, not dead defense.
fn plan_auto_policy(tool_name: &str, tool_input: &Value) -> Option<PermissionDecision> {
    if tool_name == "Bash" {
        let readonly = tool_input
            .get("command")
            .and_then(Value::as_str)
            .is_some_and(crate::local::harness::command_is_readonly);
        if readonly {
            return Some(PermissionDecision::Allow {
                updated_input: Some(tool_input.clone()),
            });
        }
        return None;
    }
    match tool_name {
        "WebFetch" | "WebSearch" => Some(PermissionDecision::Allow {
            updated_input: Some(tool_input.clone()),
        }),
        "Write" | "Edit" | "MultiEdit" | "NotebookEdit" => Some(PermissionDecision::deny(
            "File edits are blocked in plan mode. Present your plan with the \
             ExitPlanMode tool so the user can approve it before implementation.",
        )),
        _ => None,
    }
}

struct PendingGuard {
    host: Arc<ChatHost>,
    session_id: String,
    prompt_id: String,
    held: u64,
}

impl Drop for PendingGuard {
    fn drop(&mut self) {
        {
            let mut pending = self.host.pending_permissions.lock().unwrap();
            if pending
                .get(&self.prompt_id)
                .is_some_and(|entry| entry.held != self.held)
            {
                return;
            }
            let saving = pending
                .remove(&self.prompt_id)
                .is_some_and(|entry| entry.tx.is_none());
            if saving {
                return;
            }
        }
        if crate::keep::handing_off() {
            return;
        }
        if let Ok(Some(msg)) = mark_prompt_resolved(
            &self.host.msg_write,
            &self.session_id,
            &self.prompt_id,
            None,
        ) {
            self.host
                .emit("chat.message", message_json(&msg, &self.session_id));
        }
    }
}

const TURN_ENDED: &str = "the turn this approval belonged to has already ended";

const RESUMING_TURN_WAIT: Duration = Duration::from_secs(30);

enum Posted {
    Held(HeldPermission),
    Refused(PermissionDecision),
}

pub(super) struct HeldPermission {
    rx: tokio::sync::oneshot::Receiver<PermissionDecision>,
    _guard: PendingGuard,
}

impl HeldPermission {
    async fn decision(self) -> PermissionDecision {
        self.wait(BRIDGE_ANSWER_TIMEOUT).await.unwrap_or_else(|| {
            PermissionDecision::deny(
                "No one answered this approval within 55 minutes; treat it as denied \
                 and wrap up the turn cleanly.",
            )
        })
    }

    pub(super) async fn wait(mut self, timeout: std::time::Duration) -> Option<PermissionDecision> {
        let result = match tokio::time::timeout(timeout, &mut self.rx).await {
            Ok(result) => result,
            Err(_) => {
                if self
                    ._guard
                    .host
                    .take_pending_permission(&self._guard.prompt_id)
                    .is_some()
                {
                    return None;
                }
                self.rx.await
            }
        };
        Some(result.unwrap_or_else(|_| PermissionDecision::deny("the approval was cancelled")))
    }
}

pub(super) struct GateToken {
    value: String,
    plan_mode: bool,
    bypass: bool,
}

impl ChatHost {
    pub fn mint_gate_token(&self, session_id: &str, plan_mode: bool, bypass: bool) -> String {
        let token = uuid::Uuid::new_v4().to_string();
        self.gate_tokens.lock().unwrap().insert(
            session_id.to_string(),
            GateToken {
                value: token.clone(),
                plan_mode,
                bypass,
            },
        );
        token
    }

    pub fn restore_gate_token(&self, session_id: &str, token: &str, plan_mode: bool, bypass: bool) {
        self.gate_tokens.lock().unwrap().insert(
            session_id.to_string(),
            GateToken {
                value: token.to_string(),
                plan_mode,
                bypass,
            },
        );
    }

    pub fn bridge_prompted(&self, session_id: &str) -> bool {
        self.bridge_prompted.lock().unwrap().contains(session_id)
    }

    pub fn take_bridge_prompted(&self, session_id: &str) -> bool {
        self.bridge_prompted.lock().unwrap().remove(session_id)
    }

    pub async fn request_permission(
        self: &Arc<Self>,
        session_id: &str,
        token: &str,
        tool_name: &str,
        tool_input: Value,
        tool_use_id: Option<&str>,
    ) -> Result<PermissionDecision> {
        // The endpoint grants tool permissions, so unlike the rest of the
        // localhost API it authenticates: the bridge must echo the token its
        // child was spawned with.
        let plan_mode = match self.gate_tokens.lock().unwrap().get(session_id) {
            Some(gate) if gate.value == token => gate.plan_mode,
            _ => return Err(anyhow!("unknown or stale gate token")),
        };
        if !self.is_busy(session_id).await && !self.turn_resuming(session_id).await? {
            return Ok(PermissionDecision::deny(TURN_ENDED));
        }

        if plan_mode {
            if let Some(decision) = plan_auto_policy(tool_name, &tool_input) {
                return Ok(decision);
            }
        }

        let review_lock = self
            .permission_review_locks
            .lock()
            .await
            .entry(session_id.to_string())
            .or_default()
            .clone();
        let _review = review_lock.lock().await;

        if tool_name == "AskUserQuestion" {
            if let Some(questions) = tool_input
                .get("questions")
                .and_then(Value::as_array)
                .filter(|q| !q.is_empty())
            {
                let mut cards = Vec::with_capacity(questions.len());
                for (index, question) in questions.iter().enumerate() {
                    let input = json!({ "questions": [question] });
                    let prompt_id = tool_use_id.map(|id| format!("perm_{id}_{index}"));
                    match self
                        .post_permission(session_id, token, tool_name, input, prompt_id)
                        .await?
                    {
                        Posted::Held(card) => cards.push(card),
                        Posted::Refused(decision) => return Ok(decision),
                    }
                }
                let mut answers = serde_json::Map::new();
                for card in cards {
                    match card.decision().await {
                        PermissionDecision::Allow {
                            updated_input: Some(input),
                        } => {
                            let returned =
                                input.get("answers").and_then(Value::as_object).ok_or_else(
                                    || anyhow!("question response did not contain answers"),
                                )?;
                            answers.extend(returned.clone());
                        }
                        decision => return Ok(decision),
                    }
                }
                if answers.is_empty() {
                    return Ok(PermissionDecision::deny(
                        crate::local::harness::SKIPPED_QUESTION_MESSAGE,
                    ));
                }
                let mut input = tool_input.clone();
                input["answers"] = Value::Object(answers);
                return Ok(PermissionDecision::Allow {
                    updated_input: Some(input),
                });
            }
        }
        let prompt_id = tool_use_id.map(|id| format!("perm_{id}"));
        Ok(
            match self
                .post_permission(session_id, token, tool_name, tool_input, prompt_id)
                .await?
            {
                Posted::Held(card) => card.decision().await,
                Posted::Refused(decision) => decision,
            },
        )
    }

    async fn turn_resuming(&self, session_id: &str) -> Result<bool> {
        let deadline = tokio::time::Instant::now() + RESUMING_TURN_WAIT;
        loop {
            if self.is_busy(session_id).await {
                return Ok(true);
            }
            let store = Store::open()?;
            let resumable = match store.latest_chat_turn(session_id)? {
                Some(turn) if turn.state == "running" => {
                    store.chat_turn_checkpoint(&turn.id)?.is_some()
                }
                _ => false,
            };
            if !resumable || tokio::time::Instant::now() >= deadline {
                return Ok(false);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    async fn post_permission(
        self: &Arc<Self>,
        session_id: &str,
        token: &str,
        tool_name: &str,
        tool_input: Value,
        prompt_id: Option<String>,
    ) -> Result<Posted> {
        let gate_is_current = self
            .gate_tokens
            .lock()
            .unwrap()
            .get(session_id)
            .is_some_and(|gate| gate.value == token);
        if !gate_is_current || !self.is_busy(session_id).await {
            return Ok(Posted::Refused(PermissionDecision::deny(TURN_ENDED)));
        }

        let prompt_id = prompt_id.unwrap_or_else(|| format!("perm_{}", uuid::Uuid::new_v4()));
        if let Some(shown) = Store::open()?.get_chat_message(&format!("msg_{prompt_id}"))? {
            return self.take_over_card(session_id, &prompt_id, shown);
        }
        let prompt = if tool_name == "ExitPlanMode" {
            WirePrompt {
                kind: "plan".into(),
                plan: Some(
                    tool_input
                        .get("plan")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                ),
                native_id: Some(prompt_id.clone()),
                ..Default::default()
            }
        } else if let Some(question) =
            crate::local::harness::question_prompt(tool_name, Some(&tool_input))
                .filter(|q| !q.options.is_empty())
        {
            WirePrompt {
                native_id: Some(prompt_id.clone()),
                tool_input: Some(tool_input),
                ..question
            }
        } else {
            WirePrompt {
                kind: "permission".into(),
                tool: Some(tool_name.to_string()),
                tool_input: Some(tool_input),
                native_id: Some(prompt_id.clone()),
                ..Default::default()
            }
        };

        let is_question = prompt.kind == "question";
        let held = self.post_held_card(session_id, prompt_id, prompt).await?;
        if !is_question {
            self.bridge_prompted
                .lock()
                .unwrap()
                .insert(session_id.to_string());
        }
        Ok(Posted::Held(held))
    }

    pub(super) async fn post_held_card(
        self: &Arc<Self>,
        session_id: &str,
        prompt_id: String,
        prompt: WirePrompt,
    ) -> Result<HeldPermission> {
        let held = self.hold_card(session_id, prompt_id.clone());
        self.post_card(session_id, &prompt_id, prompt).await?;
        Ok(held)
    }

    pub(super) async fn post_card(
        self: &Arc<Self>,
        session_id: &str,
        prompt_id: &str,
        prompt: WirePrompt,
    ) -> Result<()> {
        let mut msg = WireMessage {
            id: format!("msg_{prompt_id}"),
            role: "assistant".into(),
            parts: vec![WirePart::prompt(prompt_id.to_string(), prompt)],
            created_at: now_ms(),
            completed_at: None,
            parent_id: None,
        };
        msg.parent_id = Store::open()?.upsert_chat_message_on_branch(&StoredChatMessage {
            id: msg.id.clone(),
            session_id: session_id.to_string(),
            role: "assistant".into(),
            parts_json: serde_json::to_string(&msg.parts)?,
            created_at: msg.created_at,
            completed_at: msg.completed_at,
            parent_id: None,
            base_native_session_id: None,
            result_native_session_id: None,
            result_native_message_id: None,
            native_harness: None,
        })?;
        self.emit("chat.message", message_json(&msg, session_id));
        self.emit_session(Store::open()?.get_chat_session(session_id)?)
            .await;
        Ok(())
    }

    fn take_over_card(
        self: &Arc<Self>,
        session_id: &str,
        prompt_id: &str,
        shown: StoredChatMessage,
    ) -> Result<Posted> {
        if shown.session_id != session_id {
            return Err(anyhow!("approval {prompt_id} belongs to another chat"));
        }
        let parts: Vec<WirePart> = serde_json::from_str(&shown.parts_json)?;
        let Some(prompt) = parts.iter().find_map(|part| part.prompt.as_ref()) else {
            return Err(anyhow!("message msg_{prompt_id} holds no approval"));
        };
        if prompt.resolved {
            return Ok(Posted::Refused(PermissionDecision::deny(
                "The user answered this request while orx restarted, and the answer was lost. \
                 Ask for it again.",
            )));
        }
        if prompt.kind != "question" {
            self.bridge_prompted
                .lock()
                .unwrap()
                .insert(session_id.to_string());
        }
        Ok(Posted::Held(
            self.hold_card(session_id, prompt_id.to_string()),
        ))
    }

    fn hold_card(self: &Arc<Self>, session_id: &str, prompt_id: String) -> HeldPermission {
        static NEXT_HELD: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let held = NEXT_HELD.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.pending_permissions.lock().unwrap().insert(
            prompt_id.clone(),
            PendingPermission {
                session_id: session_id.to_string(),
                tx: Some(tx),
                held,
            },
        );
        HeldPermission {
            rx,
            _guard: PendingGuard {
                host: self.clone(),
                session_id: session_id.to_string(),
                prompt_id,
                held,
            },
        }
    }

    fn take_pending_permission(
        &self,
        prompt_id: &str,
    ) -> Option<tokio::sync::oneshot::Sender<PermissionDecision>> {
        let mut pending = self.pending_permissions.lock().unwrap();
        pending.get(prompt_id)?.tx.as_ref()?;
        pending.remove(prompt_id)?.tx
    }

    pub fn settle_permission(&self, prompt_id: &str, decision: PermissionDecision) -> Result<()> {
        let tx = self
            .take_pending_permission(prompt_id)
            .ok_or_else(|| anyhow!("this approval is no longer pending"))?;
        let _ = tx.send(decision);
        Ok(())
    }

    pub fn has_pending_permission(&self, session_id: &str) -> bool {
        self.pending_permissions
            .lock()
            .unwrap()
            .values()
            .any(|p| p.session_id == session_id)
    }

    pub(super) fn cancel_pending_permissions(&self, session_id: &str) {
        let drained: Vec<_> = {
            let mut map = self.pending_permissions.lock().unwrap();
            let ids: Vec<String> = map
                .iter()
                .filter(|(_, p)| p.session_id == session_id && p.tx.is_some())
                .map(|(id, _)| id.clone())
                .collect();
            ids.into_iter()
                .filter_map(|id| map.remove(&id)?.tx)
                .collect()
        };
        for tx in drained {
            let _ = tx.send(PermissionDecision::deny("the turn was interrupted"));
        }
    }

    pub fn pending_permission_count(&self) -> usize {
        self.pending_permissions.lock().unwrap().len()
    }

    pub async fn set_plan_mode(
        &self,
        session_id: &str,
        plan_mode: bool,
    ) -> Result<Option<StoredChatSession>> {
        let store = Store::open()?;
        let Some(session) = store.get_chat_session(session_id)? else {
            return Ok(None);
        };
        if !crate::local::harness::supports_command_plan(&session.harness) {
            return Err(anyhow!("this agent activates Plan through permissions"));
        }
        {
            let mut changes = self.plan_changes.lock().unwrap();
            let session = store
                .get_chat_session(session_id)?
                .ok_or_else(|| anyhow!("chat session not found"))?;
            let revision = changes
                .get(session_id)
                .map_or(1, |(revision, _)| revision + 1);
            let reset_pending = !plan_mode
                && session.harness == "codex"
                && (session.plan_mode || session.plan_reset_pending);
            store.set_chat_session_plan_state(session_id, plan_mode, reset_pending)?;
            changes.insert(session_id.to_string(), (revision, plan_mode));
            if let Some(items) = self.queued.lock().unwrap().get_mut(session_id) {
                for item in items {
                    if item
                        .overrides
                        .plan_revision
                        .is_some_and(|queued_revision| queued_revision < revision)
                    {
                        item.overrides.plan_mode = None;
                        item.overrides.plan_revision = None;
                    }
                }
            }
        }
        self.emit_queued(session_id);
        Ok(self.emit_session(store.get_chat_session(session_id)?).await)
    }

    pub(crate) async fn sync_claude_permission_mode(
        &self,
        session_id: &str,
        previous: crate::local::harness::PermissionMode,
        mode: crate::local::harness::PermissionMode,
    ) -> Result<()> {
        use crate::local::harness::{permission_id_for_mode, permission_mode_for, PermissionMode};
        let updated = {
            let store = Store::open()?;
            let mut changes = self.permission_changes.lock().unwrap();
            let Some(session) = store.get_chat_session(session_id)? else {
                return Ok(());
            };
            let selected = session
                .permission_mode
                .as_deref()
                .and_then(|id| permission_mode_for(&session.harness, id))
                .unwrap_or(PermissionMode::Auto);
            if session.harness != "claude-code" || selected != previous {
                return Ok(());
            }
            let id = permission_id_for_mode("claude-code", mode)
                .ok_or_else(|| anyhow!("unsupported Claude permission mode"))?;
            store.set_chat_session_permission_mode(session_id, &id)?;
            let revision = changes
                .get(session_id)
                .map_or(1, |(revision, _)| revision + 1);
            changes.insert(session_id.to_string(), (revision, id));
            if let Some(gate) = self.gate_tokens.lock().unwrap().get_mut(session_id) {
                gate.plan_mode = mode == PermissionMode::Plan;
                gate.bypass = mode == PermissionMode::Bypass;
            }
            store.get_chat_session(session_id)?
        };
        self.emit_session(updated).await;
        Ok(())
    }

    pub async fn set_permission_mode(
        &self,
        session_id: &str,
        permission_mode: &str,
    ) -> Result<Option<StoredChatSession>> {
        let store = Store::open()?;
        let Some(session) = store.get_chat_session(session_id)? else {
            return Ok(None);
        };
        if crate::local::harness::permission_mode_for(&session.harness, permission_mode).is_none() {
            return Err(anyhow!("invalid permission mode for the selected agent"));
        }
        {
            let mut changes = self.permission_changes.lock().unwrap();
            let revision = changes
                .get(session_id)
                .map_or(1, |(revision, _)| revision + 1);
            store.set_chat_session_permission_mode(session_id, permission_mode)?;
            changes.insert(
                session_id.to_string(),
                (revision, permission_mode.to_string()),
            );
        }
        if let Some(gate) = self.gate_tokens.lock().unwrap().get_mut(session_id) {
            gate.bypass = permission_mode == "bypass";
        }
        Ok(self.emit_session(store.get_chat_session(session_id)?).await)
    }
}
