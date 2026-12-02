use std::sync::Arc;

use serde::Deserialize;
use serde_json::json;
use tokio::sync::Mutex;

use super::attachments::TextAnnotation;
use super::turn_ctx::TurnOverrides;
use super::wire::{
    message_json, session_json, OrxDisplay, OrxKind, OrxSource, WireMessage, WirePart, WirePrompt,
    ORX_MESSAGE_PREFIX,
};
use super::{
    env_request, with_selected_chat_context, AnnotatedText, ChatHost, SendTurnRequest,
    TranscriptDisplay, TurnAdmission, TurnAttachments,
};
use crate::error::{anyhow, Result};
use crate::local::harness::ResumeAction;
use crate::store::{Store, StoredChatMessage};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptAnswer {
    pub session_id: String,
    pub prompt_id: String,
    #[serde(default = "default_true")]
    pub approve: bool,
    #[serde(default)]
    pub resume_mode: Option<String>,
    #[serde(default)]
    pub answers: Vec<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub annotations: Vec<TextAnnotation>,
    #[serde(skip)]
    pub from: Option<String>,
    #[serde(default)]
    pub env: Vec<env_request::EnvAnswer>,
}

impl PromptAnswer {
    pub(crate) fn as_written(&self, text: String) -> (String, Option<OrxDisplay>) {
        let Some(from) = &self.from else {
            return (text, None);
        };
        let shown = OrxDisplay {
            text: self.plain_answer_text(),
            source: OrxSource {
                kind: OrxKind::Message,
                from: Some(from.clone()),
                status: None,
            },
        };
        (
            format!("{ORX_MESSAGE_PREFIX}Chat `{from}` answered for the user:\n\n{text}"),
            Some(shown),
        )
    }

    pub(crate) fn plain_answer_text(&self) -> String {
        let note = self.note.as_deref().filter(|note| !note.trim().is_empty());
        let mut text = if self.answers.is_empty() {
            note.unwrap_or_default().to_string()
        } else {
            self.answers.join(", ")
        };
        if !self.answers.is_empty() {
            if let Some(note) = note {
                text.push_str(&format!("\n\n{note}"));
            }
        }
        text
    }

    pub(crate) fn contextualized_answer(&self, text: String) -> String {
        with_selected_chat_context(text, &self.annotations)
    }
}

fn ensure_annotation_answer_display(prompt: &WirePrompt, answer: &mut PromptAnswer) {
    if prompt.kind == "question"
        && !answer.annotations.is_empty()
        && answer.plain_answer_text().is_empty()
    {
        answer.note = Some("Asked about selected text".into());
    }
}

pub(super) fn default_true() -> bool {
    true
}

pub struct ResumeCtx {
    pub host: Arc<ChatHost>,
    pub session_id: String,
    pub native_session_id: Option<String>,
}

impl ResumeCtx {
    pub fn http(&self) -> &reqwest::Client {
        &self.host.http
    }

    pub async fn is_busy(&self) -> bool {
        self.host.is_busy(&self.session_id).await
    }
}

fn unresolved_prompt(session_id: &str, prompt_id: &str) -> Result<Option<WirePrompt>> {
    let store = Store::open()?;
    for msg in store.list_chat_messages(session_id)?.iter().rev() {
        if msg.role != "assistant" {
            continue;
        }
        let parts: Vec<WirePart> = serde_json::from_str(&msg.parts_json).unwrap_or_default();
        if let Some(prompt) = parts
            .iter()
            .find(|p| p.id == prompt_id)
            .and_then(|p| p.prompt.as_ref())
        {
            return Ok((!prompt.resolved).then(|| prompt.clone()));
        }
    }
    Ok(None)
}

fn first_unresolved_permission_in_parts(parts: &[WirePart]) -> Option<String> {
    for part in parts {
        if part
            .prompt
            .as_ref()
            .is_some_and(|prompt| prompt.kind == "permission" && !prompt.resolved)
        {
            return Some(part.id.clone());
        }
        if let Some(id) = first_unresolved_permission_in_parts(&part.children) {
            return Some(id);
        }
    }
    None
}

fn first_unresolved_permission_id(session_id: &str) -> Result<Option<String>> {
    let store = Store::open()?;
    for msg in store.list_chat_messages(session_id)? {
        if msg.role != "assistant" {
            continue;
        }
        let parts: Vec<WirePart> = serde_json::from_str(&msg.parts_json).unwrap_or_default();
        if let Some(id) = first_unresolved_permission_in_parts(&parts) {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

fn stamp_resolved(prompt: &mut WirePrompt, answer: Option<&PromptAnswer>) {
    prompt.resolved = true;
    if let Some(answer) = answer {
        prompt.answers = answer.answers.clone();
        prompt.approved = Some(answer.approve);
        prompt.note = answer.note.clone().filter(|n| !n.trim().is_empty());
        prompt.annotations = answer.annotations.clone();
        prompt.answered_by = answer.from.clone();
        for var in &mut prompt.variables {
            var.saved_to = answer
                .env
                .iter()
                .find(|saved| saved.name == var.name)
                .map(|saved| saved.scope);
        }
    }
}

pub(super) fn mark_prompt_resolved(
    msg_write: &std::sync::Mutex<()>,
    session_id: &str,
    prompt_id: &str,
    answer: Option<&PromptAnswer>,
) -> Result<Option<WireMessage>> {
    let _guard = msg_write.lock().unwrap();
    let store = Store::open()?;
    for msg in store.list_chat_messages(session_id)?.iter().rev() {
        if msg.role != "assistant" {
            continue;
        }
        let mut parts: Vec<WirePart> = serde_json::from_str(&msg.parts_json).unwrap_or_default();
        if let Some(part) = parts
            .iter_mut()
            .find(|p| p.id == prompt_id && p.prompt.is_some())
        {
            if let Some(prompt) = part.prompt.as_mut() {
                if prompt.resolved && answer.is_none() {
                    return Ok(None);
                }
                stamp_resolved(prompt, answer);
            }
            store.upsert_chat_message(&StoredChatMessage {
                parts_json: serde_json::to_string(&parts)?,
                ..msg.clone()
            })?;
            return Ok(Some(WireMessage {
                id: msg.id.clone(),
                role: msg.role.clone(),
                parts,
                created_at: msg.created_at,
                completed_at: msg.completed_at,
                parent_id: msg.parent_id.clone(),
            }));
        }
    }
    Ok(None)
}

/// Resolve still-unresolved prompt cards of a session, store-side.
///
/// For inline-approval harnesses whose prompts die with their turn (Codex and
/// OpenCode), a leftover unresolved card is a zombie — unanswerable, and worse,
/// its reply id can collide with a fresh request, so a click on the dead card
/// could be delivered to a *different, live* request.
///
/// End-turn harnesses (Claude) sweep with `native_only: true`: their
/// UN-held cards deliberately outlive turns and resume via a new message, but
/// a *held* (`native_id`) card can never outlive its process — one left
/// unresolved is a crash/restart artifact that would otherwise capture the
/// composer once the fresh turn makes the session busy again.
///
/// Same `msg_write` contract as `mark_prompt_resolved`. Returns the updated
/// messages so the caller can broadcast them.
fn resolve_stale_prompts(
    msg_write: &std::sync::Mutex<()>,
    session_id: &str,
    native_only: bool,
) -> Result<Vec<WireMessage>> {
    let _guard = msg_write.lock().unwrap();
    let store = Store::open()?;
    let mut updated = Vec::new();
    for msg in store.list_chat_messages(session_id)? {
        if msg.role != "assistant" {
            continue;
        }
        let mut parts: Vec<WirePart> = serde_json::from_str(&msg.parts_json).unwrap_or_default();
        let changed = resolve_stale_prompts_in_parts(&mut parts, native_only);
        if changed {
            store.upsert_chat_message(&StoredChatMessage {
                parts_json: serde_json::to_string(&parts)?,
                ..msg.clone()
            })?;
            updated.push(WireMessage {
                id: msg.id,
                role: msg.role,
                parts,
                created_at: msg.created_at,
                completed_at: msg.completed_at,
                parent_id: msg.parent_id,
            });
        }
    }
    Ok(updated)
}

fn resolve_stale_prompts_in_parts(parts: &mut [WirePart], native_only: bool) -> bool {
    let mut changed = false;
    for part in parts {
        if let Some(prompt) = part.prompt.as_mut() {
            if !prompt.resolved && (!native_only || prompt.native_id.is_some()) {
                stamp_resolved(prompt, None);
                changed = true;
            }
        }
        changed |= resolve_stale_prompts_in_parts(&mut part.children, native_only);
    }
    changed
}

impl ChatHost {
    async fn respond_lock(&self, session_id: &str) -> Arc<Mutex<()>> {
        self.respond_locks
            .lock()
            .await
            .entry(session_id.to_string())
            .or_default()
            .clone()
    }

    pub async fn respond(self: &Arc<Self>, mut req: PromptAnswer) -> Result<()> {
        let gate = self.respond_lock(&req.session_id).await;
        let _gate = gate.lock().await;

        let session = Store::open()?
            .get_chat_session(&req.session_id)?
            .ok_or_else(|| anyhow!("chat session not found"))?;
        let Some(prompt) = unresolved_prompt(&req.session_id, &req.prompt_id)? else {
            if session.harness.starts_with("acp:") {
                return Err(anyhow!(
                    "This agent permission request is no longer pending"
                ));
            }
            return Ok(());
        };
        if prompt.kind == "env" {
            return self.answer_env_request(session, prompt, req).await;
        }
        if prompt.kind == "instructions" {
            return self.answer_instructions(session, prompt, req).await;
        }
        if prompt.kind == "permission"
            && first_unresolved_permission_id(&req.session_id)?.as_deref()
                != Some(req.prompt_id.as_str())
        {
            return Err(anyhow!("another approval must be answered before this one"));
        }
        if let Some(mode) = req.resume_mode.as_deref() {
            if crate::local::harness::permission_mode_for(&session.harness, mode).is_none() {
                return Err(anyhow!("invalid resume mode for the selected agent"));
            }
        }
        let harness = crate::local::harness::session_harness(&session.harness, &session.id)
            .ok_or_else(|| anyhow!("unknown agent: {}", session.harness))?;

        let resume_ctx = ResumeCtx {
            host: self.clone(),
            session_id: session.id.clone(),
            native_session_id: session.native_session_id.clone(),
        };
        let action = harness
            .resume_from_prompt(&resume_ctx, &prompt, &req)
            .await?;
        ensure_annotation_answer_display(&prompt, &mut req);

        // Each arm delivers the answer FIRST and only then marks the card
        // resolved (`resolve_prompt_card`). The old order (resolve, then
        // deliver) had a stranding failure mode: if `send_message` was
        // rejected — e.g. the session was still busy because a held bridge
        // request kept the turn alive — the card was already read-only but
        // the answer was dropped, leaving no recourse but an interrupt.
        // Resolving after a successful delivery keeps a failed answer
        // retryable: nothing has been mutated, the card is still actionable.
        // (The resolve itself is best-effort — see `resolve_prompt_card`.)
        match action {
            ResumeAction::SendMessage {
                text,
                mode,
                plan_mode,
            } => {
                if prompt.native_id.is_some() && self.is_busy(&req.session_id).await {
                    self.interrupt(&req.session_id).await?;
                }
                let overrides = TurnOverrides {
                    model: None,
                    clear_model: false,
                    service_tier: None,
                    permission_mode: mode.and_then(|mode| {
                        crate::local::harness::permission_id_for_mode(&session.harness, mode)
                    }),
                    permission_revision: None,
                    plan_mode,
                    plan_revision: None,
                    reasoning_level: None,
                };
                let transcript = match prompt.kind.as_str() {
                    "plan" | "permission" => Some(req.note.clone().unwrap_or_default()),
                    "question" if !req.annotations.is_empty() => {
                        let answer = req.plain_answer_text();
                        Some(if answer.is_empty() {
                            "Asked about selected text".to_string()
                        } else {
                            answer
                        })
                    }
                    _ => None,
                };
                let (text, shown) = req.as_written(text);
                self.send_message_showing(
                    &req.session_id,
                    SendTurnRequest {
                        messages: vec![AnnotatedText {
                            text,
                            annotations: Vec::new(),
                        }],
                        prepared_input: None,
                        replace_settings: false,
                        transcript: TranscriptDisplay {
                            text: transcript,
                            annotations: Some(req.annotations.clone()),
                            orx: shown.into_iter().collect(),
                            record_user_message: true,
                        },
                        overrides,
                        images: TurnAttachments::Uploaded(Vec::new()),
                        admission: TurnAdmission::RejectIfBusy,
                        client_turn_id: None,
                        request_hash: None,
                        continuation: false,
                    },
                )
                .await?;
                let mut prompt_echo = req;
                prompt_echo.annotations.clear();
                self.resolve_prompt_card(&prompt_echo);
                Ok(())
            }
            ResumeAction::Handled { plan_mode } => {
                if let Some(plan_mode) = plan_mode {
                    self.set_plan_mode(&req.session_id, plan_mode).await?;
                }
                self.resolve_prompt_card(&req);
                if prompt.native_id.is_some()
                    && req.from.is_some()
                    && crate::local::harness::supports_steering(&session.harness)
                {
                    let (text, shown) = req.as_written(req.plain_answer_text());
                    self.steer_message(
                        &req.session_id,
                        text,
                        TurnOverrides::default(),
                        Vec::new(),
                        Vec::new(),
                        None,
                        shown,
                    )
                    .await?;
                }
                Ok(())
            }
            ResumeAction::Nothing => {
                self.resolve_prompt_card(&req);
                if let Ok(Some(session)) = Store::open()?.get_chat_session(&req.session_id) {
                    self.emit(
                        "chat.session",
                        json!({ "session": session_json(&session, false) }),
                    );
                }
                Ok(())
            }
        }
    }

    pub fn resolve_zombie_prompt(&self, session_id: &str, prompt_id: &str) {
        if let Ok(Some(msg)) = mark_prompt_resolved(&self.msg_write, session_id, prompt_id, None) {
            self.emit("chat.message", message_json(&msg, session_id));
        }
    }

    pub(super) fn resolve_prompt_card(&self, req: &PromptAnswer) {
        let resolved =
            mark_prompt_resolved(&self.msg_write, &req.session_id, &req.prompt_id, Some(req))
                .and_then(|m| m.ok_or_else(|| anyhow!("prompt not found")));
        match resolved {
            Ok(msg) => self.emit("chat.message", message_json(&msg, &req.session_id)),
            Err(e) => eprintln!("orx up: answered prompt not marked resolved: {e}"),
        }
        let _ = self.prompt_answered.send(req.session_id.clone());
        if let Ok(Some(session)) =
            Store::open().and_then(|store| store.get_chat_session(&req.session_id))
        {
            self.emit(
                "chat.session",
                json!({ "session": session_json(&session, true) }),
            );
        }
    }

    pub fn resolve_stale_prompts(&self, session_id: &str, native_only: bool) -> Result<()> {
        for msg in resolve_stale_prompts(&self.msg_write, session_id, native_only)? {
            self.emit("chat.message", message_json(&msg, session_id));
        }
        Ok(())
    }
}
