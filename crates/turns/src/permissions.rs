use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use crate::answer::mark_prompt_resolved;
use crate::db::TurnsDb;
use crate::{TurnEvent, Turns};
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
fn plan_auto_policy(tool_name: &str, tool_input: &Value) -> Option<PermissionDecision> {
    if tool_name == "Bash" {
        let readonly = tool_input
            .get("command")
            .and_then(Value::as_str)
            .is_some_and(|command| {
                agents::command_is_readonly(command, agents::hooks::readonly_orx)
            });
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
        if keep::handing_off() {
            return;
        }
        if let Ok(Some(msg)) = mark_prompt_resolved(
            &self.host.msg_write,
            &self.session_id,
            &self.prompt_id,
            None,
        ) {
            self.host.emit(TurnEvent::message(&msg, &self.session_id));
        }
    }
}

const TURN_ENDED: &str = "the turn this approval belonged to has already ended";

const RESUMING_TURN_WAIT: Duration = Duration::from_secs(30);

pub(crate) enum Posted {
    Held(HeldPermission),
    Refused(PermissionDecision),
}

pub struct HeldPermission {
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

    pub async fn wait(mut self, timeout: std::time::Duration) -> Option<PermissionDecision> {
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
    pub(crate) fn mint_gate_token(
        &self,
        session_id: &str,
        plan_mode: bool,
        bypass: bool,
    ) -> String {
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

    pub(crate) fn restore_gate_token(
        &self,
        session_id: &str,
        token: &str,
        plan_mode: bool,
        bypass: bool,
    ) {
        self.gate_tokens.lock().unwrap().insert(
            session_id.to_string(),
            GateToken {
                value: token.to_string(),
                plan_mode,
                bypass,
            },
        );
    }

    pub(crate) fn bridge_prompted(&self, session_id: &str) -> bool {
        self.bridge_prompted.lock().unwrap().contains(session_id)
    }

    pub(crate) fn take_bridge_prompted(&self, session_id: &str) -> bool {
        self.bridge_prompted.lock().unwrap().remove(session_id)
    }

    pub(crate) async fn request_permission(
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
                .post_permission(session_id, token, tool_name, tool_input, prompt_id)
                .await?
            {
                Posted::Held(card) => card.decision().await,
                Posted::Refused(decision) => decision,
            },
        )
    }

    pub(crate) async fn turn_resuming(&self, session_id: &str) -> Result<bool> {
        let deadline = tokio::time::Instant::now() + RESUMING_TURN_WAIT;
        loop {
            if self.is_busy(session_id).await {
                return Ok(true);
            }
            let store = Store::open()?;
            let resumable = match TurnsDb(&store).latest_chat_turn(session_id)? {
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
        if let Some(shown) =
            TurnsDb(&Store::open()?).get_chat_message(&format!("msg_{prompt_id}"))?
        {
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
        if is_question && is_swarm_member_session(session_id)? {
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
        let held = self.hold_card(session_id, prompt_id.clone());
        self.post_card(session_id, &prompt_id, prompt).await?;
        Ok(held)
    }

    pub(crate) fn hold_card(
        self: &Arc<Self>,
        session_id: &str,
        prompt_id: String,
    ) -> HeldPermission {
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

    pub(crate) fn take_pending_permission(
        &self,
        prompt_id: &str,
    ) -> Option<tokio::sync::oneshot::Sender<PermissionDecision>> {
        let mut pending = self.pending_permissions.lock().unwrap();
        pending.get(prompt_id)?.tx.as_ref()?;
        pending.remove(prompt_id)?.tx
    }

    pub(crate) fn settle_permission(
        &self,
        prompt_id: &str,
        decision: PermissionDecision,
    ) -> Result<()> {
        let tx = self
            .take_pending_permission(prompt_id)
            .ok_or_else(|| anyhow!("this approval is no longer pending"))?;
        let _ = tx.send(decision);
        Ok(())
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

    pub(crate) fn pending_permission_count(&self) -> usize {
        self.pending_permissions.lock().unwrap().len()
    }
}

pub(crate) const SWARM_MEMBER_NO_BLOCKING_QUESTION: &str =
    "Swarm members must not block on interactive questions. Call `swarm_ask` instead and continue working on another lane while waiting for an answer.";

pub(crate) fn is_swarm_member_session(session_id: &str) -> Result<bool> {
    let store = Store::open()?;
    let Some(member) = TurnsDb(&store).get_swarm_member_by_session(session_id)? else {
        return Ok(false);
    };
    Ok(TurnsDb(&store)
        .get_swarm(&member.swarm_id)?
        .is_some_and(|swarm| swarm.status == "running"))
}

pub struct Permissions<'a>(&'a Arc<Turns>);

impl Turns {
    pub fn permissions(self: &Arc<Self>) -> Permissions<'_> {
        Permissions(self)
    }
}

impl Permissions<'_> {
    pub async fn post_card(
        &self,
        session_id: &str,
        prompt_id: &str,
        prompt: WirePrompt,
    ) -> Result<()> {
        self.0.post_card(session_id, prompt_id, prompt).await
    }

    pub async fn hold_card(
        &self,
        session_id: &str,
        prompt_id: String,
        prompt: WirePrompt,
    ) -> Result<HeldPermission> {
        self.0.post_held_card(session_id, prompt_id, prompt).await
    }

    pub async fn upsert_card(
        &self,
        session_id: &str,
        prompt_id: &str,
        prompt: WirePrompt,
    ) -> Result<bool> {
        self.0.upsert_open_card(session_id, prompt_id, prompt).await
    }

    pub fn open_card(&self, session_id: &str, kind: &str) -> Result<Option<WirePrompt>> {
        self.0.latest_open_card_prompt(session_id, kind)
    }

    pub async fn answer(
        &self,
        agent: &dyn agents::contract::Driver,
        session: &store::StoredChatSession,
        prompt: &WirePrompt,
        answer: &agents::transcript::PromptAnswer,
    ) -> Result<agents::ResumeAction> {
        let resume_ctx = crate::answer::ResumeCtx {
            host: self.0.clone(),
            session_id: session.id.clone(),
            native_session_id: session.native_session_id.clone(),
        };
        crate::sink::answer(agent, &resume_ctx, prompt, answer).await
    }

    pub async fn respond_lock(&self, session_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.0.respond_lock(session_id).await
    }

    pub fn settle(&self, answer: &agents::transcript::PromptAnswer) {
        self.0.resolve_prompt_card(answer);
    }

    pub fn settle_zombie(&self, session_id: &str, prompt_id: &str) {
        self.0.resolve_zombie_prompt(session_id, prompt_id);
    }

    pub fn settle_stale(&self, session_id: &str, native_only: bool) -> Result<()> {
        self.0.resolve_stale_prompts(session_id, native_only)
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
        match mark_prompt_resolved(
            &self.0.msg_write,
            session_id,
            &answer.prompt_id,
            result.is_ok().then_some(answer),
        ) {
            Ok(Some(msg)) => self.0.emit(TurnEvent::message(&msg, session_id)),
            Ok(None) => {}
            Err(error) => eprintln!(
                "orx up: env request {} could not be marked resolved: {error:#}",
                answer.prompt_id
            ),
        }
        let _ = tx.send(decision);
        Ok(result)
    }

    pub fn decide(&self, prompt_id: &str, decision: PermissionDecision) -> Result<()> {
        self.0.settle_permission(prompt_id, decision)
    }

    pub fn mint_gate(&self, session_id: &str, plan_mode: bool, bypass: bool) -> String {
        self.0.mint_gate_token(session_id, plan_mode, bypass)
    }

    pub fn restore_gate(&self, session_id: &str, token: &str, plan_mode: bool, bypass: bool) {
        self.0
            .restore_gate_token(session_id, token, plan_mode, bypass);
    }

    pub fn set_gate_mode(&self, session_id: &str, plan_mode: Option<bool>, bypass: bool) {
        if let Some(gate) = self.0.gate_tokens.lock().unwrap().get_mut(session_id) {
            if let Some(plan_mode) = plan_mode {
                gate.plan_mode = plan_mode;
            }
            gate.bypass = bypass;
        }
    }

    pub async fn request(
        &self,
        session_id: &str,
        token: &str,
        tool_name: &str,
        tool_input: Value,
        tool_use_id: Option<&str>,
    ) -> Result<PermissionDecision> {
        self.0
            .request_permission(session_id, token, tool_name, tool_input, tool_use_id)
            .await
    }

    pub fn pending_count(&self) -> usize {
        self.0.pending_permission_count()
    }
}
