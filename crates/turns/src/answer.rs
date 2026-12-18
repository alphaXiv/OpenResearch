use std::sync::Arc;

use serde::Deserialize;
use tokio::sync::OwnedMutexGuard;

use crate::db::StoredChatMessage;
use crate::permissions::{Permissions, Posted};
use crate::{stored_parts, stored_to_wire, TurnEvent, Turns};
use agents::contract::PermissionDecision;
use agents::transcript::{PromptAnswer, WireMessage, WirePart, WirePrompt};
use store::Store;
use system::error::{anyhow, Result};
use system::now_ms;

impl Permissions<'_> {
    pub async fn post_card(
        &self,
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
        msg.parent_id = Turns::upsert_message_on_branch(
            &Store::open()?,
            self.0.owners,
            &StoredChatMessage {
                id: msg.id.clone(),
                session_id: session_id.to_string(),
                role: "assistant".into(),
                parts_json: serde_json::to_value(&msg.parts)?,
                created_at: msg.created_at,
                completed_at: msg.completed_at,
                parent_id: None,
                base_native_session_id: None,
                result_native_session_id: None,
                result_native_message_id: None,
                native_harness: None,
            },
        )?;
        self.0.emit(TurnEvent::message(&msg, session_id));
        self.0
            .observer()
            .emit_session(
                self.0
                    .owners
                    .chats
                    .get_chat_session(&Store::open()?, session_id)?,
            )
            .await;
        Ok(())
    }

    pub fn latest_open_card_prompt(
        &self,
        session_id: &str,
        kind: &str,
    ) -> Result<Option<WirePrompt>> {
        let store = Store::open()?;
        let messages = Turns::messages(&store, session_id)?;
        for stored in messages.iter().rev() {
            if stored.role != "assistant" {
                continue;
            }
            for part in stored_to_wire(stored).parts.into_iter().rev() {
                if part.kind == "prompt" {
                    if let Some(prompt) = part.prompt {
                        if !prompt.resolved && prompt.kind == kind {
                            return Ok(Some(prompt));
                        }
                    }
                }
            }
        }
        Ok(None)
    }

    pub async fn upsert_open_card(
        &self,
        session_id: &str,
        new_prompt_id: &str,
        prompt: WirePrompt,
    ) -> Result<bool> {
        let store = Store::open()?;
        let messages = Turns::messages(&store, session_id)?;
        for stored in messages.into_iter().rev() {
            if stored.role != "assistant" {
                continue;
            }
            let mut msg = stored_to_wire(&stored);
            let mut updated = false;
            for part in msg.parts.iter_mut().rev() {
                if part.kind == "prompt" {
                    if let Some(existing) = part.prompt.as_ref() {
                        if !existing.resolved && existing.kind == prompt.kind {
                            part.prompt = Some(prompt.clone());
                            updated = true;
                            break;
                        }
                    }
                }
            }
            if updated {
                let next = StoredChatMessage {
                    parts_json: serde_json::to_value(&msg.parts)?,
                    ..stored
                };
                Turns::upsert_message(&store, self.0.owners, &next)?;
                self.0.emit(TurnEvent::message(&msg, session_id));
                self.0
                    .observer()
                    .emit_session(self.0.owners.chats.get_chat_session(&store, session_id)?)
                    .await;
                return Ok(true);
            }
        }
        drop(store);
        self.post_card(session_id, new_prompt_id, prompt).await?;
        Ok(false)
    }

    pub async fn lock_answers(&self, session_id: &str) -> OwnedMutexGuard<()> {
        let gate = self
            .0
            .respond_locks
            .lock()
            .await
            .entry(session_id.to_string())
            .or_default()
            .clone();
        gate.lock_owned().await
    }

    pub fn resolve_zombie_prompt(&self, session_id: &str, prompt_id: &str) {
        if let Ok(Some(msg)) = mark_prompt_resolved(
            self.0.owners,
            &self.0.msg_write,
            session_id,
            prompt_id,
            None,
        ) {
            self.0.emit(TurnEvent::message(&msg, session_id));
        }
    }

    pub fn resolve_prompt_card(&self, req: &PromptAnswer) {
        let resolved = mark_prompt_resolved(
            self.0.owners,
            &self.0.msg_write,
            &req.session_id,
            &req.prompt_id,
            Some(req),
        )
        .and_then(|m| m.ok_or_else(|| anyhow!("prompt not found")));
        match resolved {
            Ok(msg) => self.0.emit(TurnEvent::message(&msg, &req.session_id)),
            Err(e) => eprintln!("orx up: answered prompt not marked resolved: {e}"),
        }
        let _ = self.0.prompt_answered.send(req.session_id.clone());
        if let Ok(Some(session)) = Store::open().and_then(|store| {
            self.0
                .owners
                .chats
                .get_chat_session(&store, &req.session_id)
        }) {
            self.0
                .observer()
                .session_view(Store::open().ok().as_ref(), &session)(true);
        }
    }
}

impl Turns {
    pub(crate) fn take_over_card(
        self: &Arc<Self>,
        session_id: &str,
        prompt_id: &str,
        shown: StoredChatMessage,
    ) -> Result<Posted> {
        if shown.session_id != session_id {
            return Err(anyhow!("approval {prompt_id} belongs to another chat"));
        }
        let parts: Vec<WirePart> = Deserialize::deserialize(&shown.parts_json)?;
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
}

pub(crate) fn ensure_annotation_answer_display(prompt: &WirePrompt, answer: &mut PromptAnswer) {
    if prompt.kind == "question"
        && !answer.annotations.is_empty()
        && answer.plain_answer_text().is_empty()
    {
        answer.note = Some("Asked about selected text".into());
    }
}

pub(crate) struct ResumeCtx {
    pub host: Arc<Turns>,
    pub session_id: String,
    pub native_session_id: Option<String>,
}

pub fn unresolved_prompt(session_id: &str, prompt_id: &str) -> Result<Option<WirePrompt>> {
    let store = Store::open()?;
    for msg in Turns::messages(&store, session_id)?.iter().rev() {
        if msg.role != "assistant" {
            continue;
        }
        let parts = stored_parts(msg);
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

pub fn first_unresolved_permission_in_parts(parts: &[WirePart]) -> Option<String> {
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

pub fn first_unresolved_permission_id(session_id: &str) -> Result<Option<String>> {
    let store = Store::open()?;
    for msg in Turns::messages(&store, session_id)? {
        if msg.role != "assistant" {
            continue;
        }
        let parts = stored_parts(&msg);
        if let Some(id) = first_unresolved_permission_in_parts(&parts) {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

pub fn stamp_resolved(prompt: &mut WirePrompt, answer: Option<&PromptAnswer>) {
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

pub fn mark_prompt_resolved(
    owners: store::Owners,
    msg_write: &std::sync::Mutex<()>,
    session_id: &str,
    prompt_id: &str,
    answer: Option<&PromptAnswer>,
) -> Result<Option<WireMessage>> {
    let _guard = msg_write.lock().unwrap();
    let store = Store::open()?;
    for msg in Turns::messages(&store, session_id)?.iter().rev() {
        if msg.role != "assistant" {
            continue;
        }
        let mut parts = stored_parts(msg);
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
            Turns::upsert_message(
                &store,
                owners,
                &StoredChatMessage {
                    parts_json: serde_json::to_value(&parts)?,
                    ..msg.clone()
                },
            )?;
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
pub fn resolve_stale_prompts(
    owners: store::Owners,
    msg_write: &std::sync::Mutex<()>,
    session_id: &str,
    native_only: bool,
) -> Result<Vec<WireMessage>> {
    let _guard = msg_write.lock().unwrap();
    let store = Store::open()?;
    let mut updated = Vec::new();
    for msg in Turns::messages(&store, session_id)? {
        if msg.role != "assistant" {
            continue;
        }
        let mut parts = stored_parts(&msg);
        let changed = resolve_stale_prompts_in_parts(&mut parts, native_only);
        if changed {
            Turns::upsert_message(
                &store,
                owners,
                &StoredChatMessage {
                    parts_json: serde_json::to_value(&parts)?,
                    ..msg.clone()
                },
            )?;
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

pub fn resolve_stale_prompts_in_parts(parts: &mut [WirePart], native_only: bool) -> bool {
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

impl Permissions<'_> {
    pub fn resolve_stale_prompts(&self, session_id: &str, native_only: bool) -> Result<()> {
        for msg in resolve_stale_prompts(self.0.owners, &self.0.msg_write, session_id, native_only)?
        {
            self.0.emit(TurnEvent::message(&msg, session_id));
        }
        Ok(())
    }
}
