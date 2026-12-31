use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use crate::answer::ensure_annotation_answer_display;
use crate::db::TurnsDb;
use crate::transcript::stored_parts;
use crate::Turns;
use agents::contract::PermissionDecision;
use agents::transcript::WirePrompt;
use store::Store;
use system::error::{anyhow, Result};

const BRIDGE_ANSWER_TIMEOUT: Duration = Duration::from_secs(55 * 60);

pub(crate) struct PendingPermission {
    pub session_id: String,
    pub tx: Option<tokio::sync::oneshot::Sender<PermissionDecision>>,
    pub held: u64,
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
fn plan_auto_policy(
    tool_name: &str,
    tool_input: &Value,
    readonly_orx: agents::contract::ReadonlyCommand,
) -> Option<PermissionDecision> {
    if tool_name == "Bash" {
        let readonly = tool_input
            .get("command")
            .and_then(Value::as_str)
            .is_some_and(|command| agents::command_is_readonly(command, readonly_orx));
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

pub(crate) struct PendingGuard {
    pub host: Arc<Turns>,
    pub session_id: String,
    pub prompt_id: String,
    pub held: u64,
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
        if keeper_client::handing_off() {
            return;
        }
        self.host
            .permissions()
            .resolve_zombie_prompt(&self.session_id, &self.prompt_id);
    }
}

const TURN_ENDED: &str = "the turn this approval belonged to has already ended";

const RESUMING_TURN_WAIT: Duration = Duration::from_secs(30);

const ASKED_AGAIN_WAIT: Duration = Duration::from_secs(8);

pub(crate) enum Posted {
    Held(HeldPermission),
    Refused(PermissionDecision),
}

pub(crate) struct HeldPermission {
    rx: tokio::sync::oneshot::Receiver<PermissionDecision>,
    _guard: PendingGuard,
}

impl HeldPermission {
    pub(crate) async fn decision(self) -> PermissionDecision {
        self.wait(BRIDGE_ANSWER_TIMEOUT).await.unwrap_or_else(|| {
            PermissionDecision::deny(
                "No one answered this approval within 55 minutes; treat it as denied \
                 and wrap up the turn cleanly.",
            )
        })
    }

    pub(crate) async fn wait(mut self, timeout: std::time::Duration) -> Option<PermissionDecision> {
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

pub(crate) struct GateToken {
    pub value: String,
    pub plan_mode: bool,
    pub bypass: bool,
}

impl Turns {
    pub(crate) fn bridge_prompted(&self, session_id: &str) -> bool {
        self.bridge_prompted.lock().unwrap().contains(session_id)
    }

    pub(crate) fn clear_bridge_prompted(&self, session_id: &str) {
        self.bridge_prompted.lock().unwrap().remove(session_id);
    }

    pub(crate) async fn turn_resuming(&self, session_id: &str) -> Result<bool> {
        let deadline = tokio::time::Instant::now() + RESUMING_TURN_WAIT;
        loop {
            if self.is_busy(session_id).await {
                return Ok(true);
            }
            let store = Store::open()?;
            let resumable = match Turns::latest_turn(&store, session_id)? {
                Some(turn) if turn.state == "running" => {
                    TurnsDb(&store).chat_turn_checkpoint(&turn.id)?.is_some()
                }
                _ => false,
            };
            if !resumable || tokio::time::Instant::now() >= deadline {
                return Ok(false);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    pub(crate) async fn post_permission(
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
        if let Some(shown) = Turns::message(&Store::open()?, &format!("msg_{prompt_id}"))? {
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
            agents::transcript::question_prompt(tool_name, Some(&tool_input))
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
        if is_question && is_swarm_member_session(self.owners, session_id)? {
            return Ok(Posted::Refused(PermissionDecision::deny(
                SWARM_MEMBER_NO_BLOCKING_QUESTION,
            )));
        }
        let held = self.post_held_card(session_id, prompt_id, prompt).await?;
        if !is_question {
            self.bridge_prompted
                .lock()
                .unwrap()
                .insert(session_id.to_string());
        }
        Ok(Posted::Held(held))
    }

    pub(crate) async fn post_held_card(
        self: &Arc<Self>,
        session_id: &str,
        prompt_id: String,
        prompt: WirePrompt,
    ) -> Result<HeldPermission> {
        let held = self.hold_card(
            &mut self.pending_permissions.lock().unwrap(),
            session_id,
            prompt_id.clone(),
        );
        self.permissions()
            .post_card(session_id, &prompt_id, prompt)
            .await?;
        Ok(held)
    }

    pub(crate) fn hold_card(
        self: &Arc<Self>,
        pending: &mut HashMap<String, PendingPermission>,
        session_id: &str,
        prompt_id: String,
    ) -> HeldPermission {
        static NEXT_HELD: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let held = NEXT_HELD.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let (tx, rx) = tokio::sync::oneshot::channel();
        pending.insert(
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

    pub(crate) fn take_pending_permission(
        &self,
        prompt_id: &str,
    ) -> Option<tokio::sync::oneshot::Sender<PermissionDecision>> {
        let mut pending = self.pending_permissions.lock().unwrap();
        pending.get(prompt_id)?.tx.as_ref()?;
        pending.remove(prompt_id)?.tx
    }

    pub(crate) fn has_pending_permission(&self, session_id: &str) -> bool {
        self.pending_permissions
            .lock()
            .unwrap()
            .values()
            .any(|p| p.session_id == session_id)
    }

    pub(crate) fn cancel_pending_permissions(&self, session_id: &str) {
        let drained: Vec<_> = {
            let mut map = self.pending_permissions.lock().unwrap();
            map.extract_if(|_, p| p.session_id == session_id && p.tx.is_some())
                .filter_map(|(_, p)| p.tx)
                .collect()
        };
        for tx in drained {
            let _ = tx.send(PermissionDecision::deny("the turn was interrupted"));
        }
    }
}

pub(crate) const SWARM_MEMBER_NO_BLOCKING_QUESTION: &str =
    "Swarm members must not block on interactive questions. Call `swarm_ask` instead and continue working on another lane while waiting for an answer.";

pub(crate) fn is_swarm_member_session(owners: store::Owners, session_id: &str) -> Result<bool> {
    let store = Store::open()?;
    TurnsDb(&store).swarm_member_is_running(owners, session_id)
}

pub struct Permissions<'a>(pub(crate) &'a Arc<Turns>);

impl Turns {
    pub fn permissions(self: &Arc<Self>) -> Permissions<'_> {
        Permissions(self)
    }
}

impl Permissions<'_> {
    pub fn mint_gate_token(&self, session_id: &str, plan_mode: bool, bypass: bool) -> String {
        let token = uuid::Uuid::new_v4().to_string();
        self.0.gate_tokens.lock().unwrap().insert(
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
        self.0.gate_tokens.lock().unwrap().insert(
            session_id.to_string(),
            GateToken {
                value: token.to_string(),
                plan_mode,
                bypass,
            },
        );
    }

    pub async fn in_turn(&self, session_id: &str) -> Result<bool> {
        self.0.turn_resuming(session_id).await
    }

    pub async fn request_permission(
        &self,
        session_id: &str,
        token: &str,
        tool_name: &str,
        tool_input: Value,
        tool_use_id: Option<&str>,
    ) -> Result<PermissionDecision> {
        // The endpoint grants tool permissions, so unlike the rest of the
        // localhost API it authenticates: the bridge must echo the token its
        // child was spawned with.
        let (plan_mode, bypass) = match self.0.gate_tokens.lock().unwrap().get(session_id) {
            Some(gate) if gate.value == token => (gate.plan_mode, gate.bypass),
            _ => return Err(anyhow!("unknown or stale gate token")),
        };
        if !self.in_turn(session_id).await? {
            return Ok(PermissionDecision::deny(TURN_ENDED));
        }

        let asks_the_user = matches!(tool_name, "AskUserQuestion" | "ExitPlanMode");
        if bypass && !asks_the_user {
            return Ok(PermissionDecision::Allow {
                updated_input: Some(tool_input),
            });
        }

        if plan_mode {
            if let Some(decision) = plan_auto_policy(tool_name, &tool_input, self.0.readonly_orx) {
                return Ok(decision);
            }
        }

        let review_lock = self
            .0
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
                        .0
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
                    return Ok(PermissionDecision::deny(agents::SKIPPED_QUESTION_MESSAGE));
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
                .0
                .post_permission(session_id, token, tool_name, tool_input, prompt_id)
                .await?
            {
                Posted::Held(card) => card.decision().await,
                Posted::Refused(decision) => decision,
            },
        )
    }

    pub async fn ask(
        &self,
        session_id: &str,
        prompt_id: String,
        prompt: WirePrompt,
        timeout: Duration,
    ) -> Result<Option<PermissionDecision>> {
        let Some((held, asked_at)) = self.claim_card(session_id, &prompt)? else {
            let held = self.0.post_held_card(session_id, prompt_id, prompt).await?;
            return Ok(held.wait(timeout).await);
        };

        let waited = system::now_ms().saturating_sub(asked_at);
        let left = timeout.saturating_sub(Duration::from_millis(waited.try_into().unwrap_or(0)));
        Ok(held.wait(left).await)
    }

    fn claim_card(
        &self,
        session_id: &str,
        asking: &WirePrompt,
    ) -> Result<Option<(HeldPermission, i64)>> {
        let requested = |prompt: &WirePrompt| -> BTreeSet<(String, bool)> {
            prompt
                .variables
                .iter()
                .map(|var| (var.name.clone(), var.secret))
                .collect()
        };
        let asking_for = requested(asking);
        let mut pending = self.0.pending_permissions.lock().unwrap();
        let messages = Turns::messages(&Store::open()?, session_id)?;

        let unclaimed = messages.iter().rev().find_map(|message| {
            let card = stored_parts(message).into_iter().find(|part| {
                part.prompt.as_ref().is_some_and(|shown| {
                    shown.kind == asking.kind
                        && !shown.resolved
                        && !pending.contains_key(&part.id)
                        && requested(shown) == asking_for
                })
            })?;
            Some((card.id, message.created_at))
        });
        Ok(unclaimed
            .map(|(card, asked_at)| (self.0.hold_card(&mut pending, session_id, card), asked_at)))
    }

    pub async fn asked_again(&self, session_id: &str, prompt_id: &str) -> Result<bool> {
        let deadline = tokio::time::Instant::now() + ASKED_AGAIN_WAIT;
        while !self
            .0
            .pending_permissions
            .lock()
            .unwrap()
            .contains_key(prompt_id)
        {
            if tokio::time::Instant::now() >= deadline || !self.in_turn(session_id).await? {
                return Ok(false);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Ok(true)
    }

    pub fn settle_permission(&self, prompt_id: &str, decision: PermissionDecision) -> Result<()> {
        let tx = self
            .0
            .take_pending_permission(prompt_id)
            .ok_or_else(|| anyhow!("this approval is no longer pending"))?;
        let _ = tx.send(decision);
        Ok(())
    }

    pub fn pending_permission_count(&self) -> usize {
        self.0.pending_permissions.lock().unwrap().len()
    }

    pub async fn answer_prompt(
        &self,
        agent: &dyn agents::contract::Driver,
        session: &store::StoredChatSession,
        prompt: &WirePrompt,
        answer: &mut agents::transcript::PromptAnswer,
    ) -> Result<agents::ResumeAction> {
        let resume_ctx = crate::answer::ResumeCtx {
            host: self.0.clone(),
            session_id: session.id.clone(),
            native_session_id: session.native_session_id.clone(),
        };
        let action = crate::sink::answer(agent, &resume_ctx, prompt, answer).await?;
        ensure_annotation_answer_display(prompt, answer);
        Ok(action)
    }

    pub fn settle_request<T>(
        &self,
        session_id: &str,
        answer: &agents::transcript::PromptAnswer,
        save: impl FnOnce() -> Result<T>,
        decide: impl FnOnce(&Result<T>) -> PermissionDecision,
    ) -> Result<Result<T>> {
        let tx = self
            .0
            .pending_permissions
            .lock()
            .unwrap()
            .get_mut(&answer.prompt_id)
            .and_then(|pending| pending.tx.take())
            .ok_or_else(|| anyhow!("This request has ended. The agent can ask again."))?;
        let result = save();
        let decision = decide(&result);
        if let Err(error) = self.mark_prompt_resolved(
            session_id,
            &answer.prompt_id,
            result.is_ok().then_some(answer),
        ) {
            eprintln!(
                "orx up: env request {} could not be marked resolved: {error:#}",
                answer.prompt_id
            );
        }
        let _ = tx.send(decision);
        Ok(result)
    }

    pub fn set_gate_mode(&self, session_id: &str, plan_mode: Option<bool>, bypass: bool) {
        if let Some(gate) = self.0.gate_tokens.lock().unwrap().get_mut(session_id) {
            if let Some(plan_mode) = plan_mode {
                gate.plan_mode = plan_mode;
            }
            gate.bypass = bypass;
        }
    }
}
