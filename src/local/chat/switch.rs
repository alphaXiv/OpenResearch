use std::sync::Arc;

use serde::Deserialize;
use serde_json::json;

use crate::local::chat::attachments::ImageAttachment;
use crate::local::chat::forks::{active_path, fork_point, forks_at_message};
use crate::local::chat::queue::{new_queued_id, QueuedMessage};
use crate::local::chat::{
    client_turn_conflict, handoff, message_request_hash, message_transcript, ChatHost,
    SendMessageResult,
};
use crate::local::harness::api::{OrxDisplay, TextAnnotation, WirePart};
use crate::local::turns::ctx::TurnOverrides;
use crate::local::turns::interrupt::StopMode;
use crate::local::turns::slot::{TurnGuard, TurnState};
use crate::local::turns::{message_event, sink, stored_to_wire};
use store::{Store, StoredChatMessage, StoredChatSession, StoredQueuedChatMessage};
use system::error::{anyhow, Result};
use system::now_ms;

pub(crate) fn fresh_branches(session: &StoredChatSession) -> bool {
    sink::session_harness(&session.harness, &session.id)
        .is_some_and(|harness| harness.fresh_branches())
}

pub(crate) fn refuse_acp_switch(store: &Store, session_id: &str, harness: &str) -> Result<()> {
    if harness.starts_with("acp:")
        && store
            .acp_session_state(session_id)?
            .is_some_and(|state| state.launch.id != harness)
    {
        return Err(anyhow!(
            "This chat already uses another ACP agent. Start a new chat for this agent."
        ));
    }
    Ok(())
}

impl ChatHost {
    pub async fn set_agent(
        self: &Arc<Self>,
        session_id: &str,
        agent: store::StoredAgentSelection,
    ) -> Result<StoredChatSession> {
        let mut guard = TurnGuard::claim_idle(&self.turns, session_id, TurnState::Switching)
            .await
            .ok_or_else(|| {
                anyhow!("Remove queued messages and stop the turn before switching agents.")
            })?;
        let (session, queued) = {
            let store = Store::open()?;
            let session = store
                .get_chat_session(session_id)?
                .ok_or_else(|| anyhow!("chat session not found"))?;
            let queued = !store
                .list_queued_chat_messages_for_session(session_id)?
                .is_empty();
            (session, queued)
        };
        if session.harness == agent.harness && session.profile_id == agent.profile {
            if session.model == agent.model {
                guard.release().await;
                return Ok(session);
            }
            return Err(anyhow!("Change this agent's model in the model picker."));
        }
        if queued {
            return Err(anyhow!(
                "Send or remove queued messages before switching agents."
            ));
        }
        let session = self.switch_agent(session, agent).await?;
        guard.release().await;
        self.emit_session(Some(session.clone())).await;
        Ok(session)
    }

    pub(crate) async fn switch_agent(
        self: &Arc<Self>,
        session: StoredChatSession,
        mut agent: store::StoredAgentSelection,
    ) -> Result<StoredChatSession> {
        let session_id = session.id.as_str();
        let context_window = self
            .harnesses
            .lock()
            .await
            .as_ref()
            .and_then(|(_, catalog)| {
                crate::local::harness::catalog_entry(
                    catalog,
                    &agent.harness,
                    agent.profile.as_deref(),
                )?["models"]
                    .as_array()?
                    .iter()
                    .find(|model| model["id"].as_str() == agent.model.as_deref())?["contextWindow"]
                    .as_u64()
            });
        let store = Store::open()?;
        refuse_acp_switch(&store, session_id, &agent.harness)?;
        let target = crate::local::harness::chat_harness(&agent.harness)
            .ok_or_else(|| anyhow!("unknown harness `{}`", agent.harness))?;
        let plan_mode =
            if crate::local::harness::supports_command_plan(&session.harness) {
                session.plan_mode
            } else {
                session.permission_mode.as_deref().and_then(|mode| {
                    crate::local::harness::permission_mode_for(&session.harness, mode)
                }) == Some(crate::local::harness::PermissionMode::Plan)
            };
        if plan_mode
            && target.options().plan_activation
                == Some(crate::local::harness::PlanActivation::Permission)
        {
            agent.permission_mode = Some("plan".into());
        }
        let messages = store.list_chat_messages(session_id)?;
        let (resume, fork_at) = if forks_at_message(&agent.harness) {
            fork_point(&messages, &agent.harness, session.active_leaf_id.as_deref()).unzip()
        } else {
            let path = session
                .active_leaf_id
                .as_deref()
                .map(|leaf| active_path(&messages, Some(leaf)))
                .unwrap_or_default();
            let resume = if session.harness == agent.harness {
                session.native_session_id.clone()
            } else {
                path.iter()
                    .rev()
                    .find(|message| message.native_harness.as_deref() == Some(&agent.harness))
                    .and_then(|message| {
                        message
                            .result_native_session_id
                            .clone()
                            .or(message.base_native_session_id.clone())
                    })
            };
            (resume, None)
        };
        let mut part = WirePart::tool("provider_switch", handoff::SWITCH_TOOL, "completed", None);
        part.state.as_mut().unwrap().input = Some(json!({
            "fromHarness": session.harness,
            "fromModel": session.model,
            "fromProfile": session.profile_id,
            "profile": agent.profile,
            "harness": agent.harness,
            "name": target.name(),
            "model": agent.model,
            "contextWindow": context_window,
        }));
        let marker = StoredChatMessage {
            id: format!("msg_{}", uuid::Uuid::new_v4()),
            session_id: session_id.to_string(),
            role: "assistant".into(),
            parts_json: serde_json::to_value(&[part])?,
            created_at: now_ms(),
            completed_at: Some(now_ms()),
            parent_id: session.active_leaf_id.clone(),
            base_native_session_id: session.native_session_id.clone(),
            result_native_session_id: None,
            result_native_message_id: None,
            native_harness: Some(session.harness.clone()),
        };
        let command_plan =
            plan_mode && crate::local::harness::supports_command_plan(&agent.harness);
        store.switch_chat_agent(
            session_id,
            &agent,
            resume.as_deref(),
            fork_at.as_deref(),
            &marker,
            command_plan,
        )?;
        drop(store);
        self.turns.end_agents(session_id).await;
        self.emit(message_event(&stored_to_wire(&marker), session_id));
        Store::open()?
            .get_chat_session(session_id)?
            .ok_or_else(|| anyhow!("chat session not found"))
    }
}

impl ChatHost {
    #[expect(clippy::too_many_arguments)]
    pub async fn take_over(
        self: &Arc<Self>,
        session_id: &str,
        agent: store::StoredAgentSelection,
        text: String,
        overrides: TurnOverrides,
        images: Vec<ImageAttachment>,
        annotations: Vec<TextAnnotation>,
        client_turn_id: Option<String>,
        orx: Option<OrxDisplay>,
        interrupt: bool,
    ) -> Result<SendMessageResult> {
        let lock = self
            .submission_locks
            .lock()
            .await
            .entry(session_id.to_string())
            .or_default()
            .clone();
        let _submission = lock.lock().await;
        let client_turn_id = client_turn_id
            .filter(|id| !id.trim().is_empty())
            .unwrap_or_else(|| format!("ct_{}", uuid::Uuid::new_v4()));
        let request_hash = message_request_hash(&text, &overrides, &images, &annotations)?;
        let running = match self.turns.slots.lock().await.get(session_id) {
            Some(TurnState::Active(active)) => Some(active.turn_id.clone()),
            Some(TurnState::Reserved { turn_id }) => turn_id.clone(),
            _ => None,
        };
        {
            let _mutation = self.queue_persistence.lock().unwrap();
            let store = Store::open()?;
            if let Some(turn) = store.get_chat_turn_by_client_id(session_id, &client_turn_id)? {
                return Ok(SendMessageResult {
                    turn_id: turn.id,
                    queued: false,
                    existing: true,
                });
            }
            let queue = store.list_queued_chat_messages_for_session(session_id)?;
            if let Some(row) = queue
                .iter()
                .find(|row| row.client_turn_id == client_turn_id)
            {
                if row.request_hash != request_hash {
                    return Err(client_turn_conflict());
                }
                return Ok(SendMessageResult {
                    turn_id: client_turn_id,
                    queued: true,
                    existing: true,
                });
            }
            let transcript_text = message_transcript(&text, &annotations).text;
            let message = QueuedMessage {
                id: new_queued_id(),
                client_turn_id: client_turn_id.clone(),
                request_hash: request_hash.clone(),
                text,
                transcript_text,
                orx: orx.into_iter().collect(),
                overrides,
                images,
                annotations,
                dispatch_attempts: 0,
                dispatch_error: None,
                next_retry_at: None,
                agent: Some(agent),
            };
            let ahead_of_queue = queue.first().map_or_else(now_ms, |row| row.created_at - 1);
            store.insert_queued_chat_message(&StoredQueuedChatMessage {
                id: message.id.clone(),
                session_id: session_id.to_string(),
                client_turn_id: client_turn_id.clone(),
                request_hash,
                payload_json: serde_json::to_value(&message)?,
                created_at: ahead_of_queue,
            })?;
            self.refresh_persisted_queue_locked(session_id, &store)?;
        }
        let stopped = match running.filter(|_| interrupt) {
            Some(turn_id) => {
                self.turns
                    .stop_turn(session_id, StopMode::TakeOver(turn_id))
                    .await?
            }
            None => false,
        };
        if !stopped {
            self.resume_persisted_queues();
        }
        Ok(SendMessageResult {
            turn_id: client_turn_id,
            queued: true,
            existing: false,
        })
    }

    pub(crate) async fn take_over_agent(
        self: &Arc<Self>,
        session_id: &str,
        item_id: &str,
        agent: store::StoredAgentSelection,
    ) -> Result<()> {
        let session = Store::open()?
            .get_chat_session(session_id)?
            .ok_or_else(|| anyhow!("chat session not found"))?;
        let switched = if session.harness == agent.harness && session.profile_id == agent.profile {
            None
        } else {
            Some(self.switch_agent(session, agent).await?)
        };
        {
            let store = Store::open()?;
            let _mutation = self.queue_persistence.lock().unwrap();
            for row in store.list_queued_chat_messages_for_session(session_id)? {
                let Ok(mut message) = QueuedMessage::deserialize(&row.payload_json) else {
                    continue;
                };
                if row.id == item_id || message.agent.is_some() {
                    continue;
                }
                message.overrides = TurnOverrides::default();
                store.update_queued_chat_message(&row.id, &serde_json::to_value(&message)?)?;
            }
            self.refresh_persisted_queue_locked(session_id, &store)?;
        }
        if let Some(session) = switched {
            self.emit_session(Some(session)).await;
        }
        Ok(())
    }
}
