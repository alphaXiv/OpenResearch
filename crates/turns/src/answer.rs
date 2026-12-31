use std::sync::Arc;

use serde::Deserialize;
use tokio::sync::OwnedMutexGuard;

use crate::db::StoredChatMessage;
use crate::permissions::{Permissions, Posted};
use crate::{stored_parts, stored_to_wire, Turns};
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
        self.write_card(session_id, prompt_id, prompt, false)
            .await?;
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
        self.write_card(session_id, new_prompt_id, prompt, true)
            .await
    }

    async fn write_card(
        &self,
        session_id: &str,
        prompt_id: &str,
        prompt: WirePrompt,
        replace_open: bool,
    ) -> Result<bool> {
        let store = Store::open()?;
        let replaced = self.0.write_messages(&store, |messages| {
            if replace_open {
                for stored in Turns::messages(&store, session_id)?.iter().rev() {
                    if stored.role != "assistant" {
                        continue;
                    }
                    let mut msg = stored_to_wire(stored);
                    let existing = msg
                        .parts
                        .iter_mut()
                        .rev()
                        .filter(|part| part.kind == "prompt")
                        .filter_map(|part| part.prompt.as_mut())
                        .find(|card| !card.resolved && card.kind == prompt.kind);
                    if let Some(card) = existing {
                        *card = prompt;
                        messages.save(session_id, msg)?;
                        return Ok(true);
                    }
                }
            }

            let msg = WireMessage {
                id: format!("msg_{prompt_id}"),
                role: "assistant".into(),
                parts: vec![WirePart::prompt(prompt_id.to_string(), prompt)],
                created_at: now_ms(),
                completed_at: None,
                parent_id: None,
            };
            messages.save(session_id, msg)?;
            Ok(false)
        })?;
        self.0
            .observer()
            .emit_session(self.0.owners.chats.get_chat_session(&store, session_id)?)
            .await;
        Ok(replaced)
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
        if let Err(error) = self.mark_prompt_resolved(session_id, prompt_id, None) {
            eprintln!("orx up: could not close prompt {prompt_id} in chat {session_id}: {error:#}");
        }
    }

    pub fn resolve_prompt_card(&self, req: &PromptAnswer) {
        match self.mark_prompt_resolved(&req.session_id, &req.prompt_id, Some(req)) {
            Ok(true) => {}
            Ok(false) => eprintln!("orx up: answered prompt {} not found", req.prompt_id),
            Err(e) => eprintln!(
                "orx up: answered prompt {} not marked resolved: {e}",
                req.prompt_id
            ),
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
        Ok(Posted::Held(self.hold_card(
            &mut self.pending_permissions.lock().unwrap(),
            session_id,
            prompt_id.to_string(),
        )))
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

fn find_prompt(
    store: &Store,
    session_id: &str,
    prompt_id: &str,
) -> Result<Option<(String, WirePrompt)>> {
    for msg in Turns::messages(store, session_id)?.into_iter().rev() {
        if msg.role != "assistant" {
            continue;
        }
        if let Some(prompt) = stored_parts(&msg)
            .into_iter()
            .find(|p| p.id == prompt_id)
            .and_then(|p| p.prompt)
        {
            return Ok(Some((msg.id, prompt)));
        }
    }
    Ok(None)
}

pub fn unresolved_prompt(session_id: &str, prompt_id: &str) -> Result<Option<WirePrompt>> {
    Ok(find_prompt(&Store::open()?, session_id, prompt_id)?
        .and_then(|(_, prompt)| (!prompt.resolved).then_some(prompt)))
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

impl Permissions<'_> {
    pub(crate) fn mark_prompt_resolved(
        &self,
        session_id: &str,
        prompt_id: &str,
        answer: Option<&PromptAnswer>,
    ) -> Result<bool> {
        let store = Store::open()?;
        let Some((id, prompt)) = find_prompt(&store, session_id, prompt_id)? else {
            return Ok(false);
        };
        if prompt.resolved && answer.is_none() {
            return Ok(false);
        }

        self.0.write_messages(&store, |messages| {
            let Some(stored) = Turns::message(&store, &id)? else {
                return Ok(false);
            };
            let mut msg = stored_to_wire(&stored);
            let Some(prompt) = msg
                .parts
                .iter_mut()
                .find(|part| part.id == prompt_id)
                .and_then(|part| part.prompt.as_mut())
            else {
                return Ok(false);
            };
            if prompt.resolved && answer.is_none() {
                return Ok(false);
            }
            stamp_resolved(prompt, answer);
            messages.save(session_id, msg)?;
            Ok(true)
        })
    }

    pub fn resolve_stale_prompts(&self, session_id: &str) -> Result<()> {
        let store = Store::open()?;
        let held = |id: &str| self.0.pending_permissions.lock().unwrap().contains_key(id);
        let stale: Vec<_> = Turns::messages(&store, session_id)?
            .into_iter()
            .filter(|msg| msg.role == "assistant")
            .filter(|msg| resolve_stale_prompts_in_parts(&mut stored_parts(msg), &held))
            .map(|msg| msg.id)
            .collect();
        if stale.is_empty() {
            return Ok(());
        }

        self.0.write_messages(&store, |messages| {
            for id in stale {
                let Some(stored) = Turns::message(&store, &id)? else {
                    continue;
                };
                let mut msg = stored_to_wire(&stored);
                if resolve_stale_prompts_in_parts(&mut msg.parts, &held) {
                    messages.save(session_id, msg)?;
                }
            }
            Ok(())
        })
    }
}

fn resolve_stale_prompts_in_parts(parts: &mut [WirePart], held: &impl Fn(&str) -> bool) -> bool {
    let mut changed = false;
    for part in parts {
        if let Some(prompt) = part.prompt.as_mut() {
            if !prompt.resolved && prompt.native_id.is_some() && !held(&part.id) {
                stamp_resolved(prompt, None);
                changed = true;
            }
        }
        changed |= resolve_stale_prompts_in_parts(&mut part.children, held);
    }
    changed
}
