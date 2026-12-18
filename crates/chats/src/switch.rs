use crate::db::ChatStore;
use std::sync::Arc;

use serde::Deserialize;
use serde_json::json;

use crate::attachments::AttachmentRef;
use crate::db::ChatsDb;
use crate::db::StoredQueuedChatMessage;
use crate::forks::{active_path, fork_point, forks_at_message};
use crate::queue::{new_queued_id, QueuedMessage};
use crate::{
    client_turn_conflict, handoff, message_request_hash, message_transcript, Chats,
    SendMessageResult,
};
use agents::transcript::{OrxDisplay, TextAnnotation, WirePart};
use store::{Store, StoredChatSession};
use system::error::{anyhow, Result};
use system::now_ms;
use turns::db::StoredChatMessage;
use turns::Stop;
use turns::TurnOverrides;
use turns::{session_harness, transcript::stored_to_wire, TurnEvent};
use turns::{Occupied, Reserve};

pub fn fresh_branches(owners: store::Owners, session: &StoredChatSession) -> bool {
    session_harness(owners.chats, &session.harness, &session.id)
        .is_some_and(|agent| agent.spec().caps.fresh_branches)
}

pub fn refuse_acp_switch(store: &Store, session_id: &str, harness: &agents::Harness) -> Result<()> {
    if harness.is_acp()
        && turns::Turns::native_state(store, session_id)?
            .map(agents::AcpSessionState::parse)
            .transpose()?
            .is_some_and(|state| !state.launched_as(harness))
    {
        return Err(anyhow!(
            "This chat already uses another ACP agent. Start a new chat for this agent."
        ));
    }
    Ok(())
}

impl QueuedMessage {
    fn same_takeover(&self, target: Option<&account::StoredAgentSelection>) -> bool {
        self.agent.as_ref().zip(target).is_some_and(|(a, b)| {
            a.harness == b.harness && a.profile == b.profile && a.model == b.model
        })
    }
}

impl Chats {
    pub(crate) async fn set_agent(
        self: &Arc<Self>,
        session_id: &str,
        agent: account::StoredAgentSelection,
    ) -> Result<StoredChatSession> {
        let guard = self
            .turns
            .reserve(session_id, Reserve::Switch { allow_queued: true })
            .await
            .ok_or_else(|| anyhow!("Stop the turn before switching agents."))?;
        let store = Store::open()?;
        let mut session = store
            .get_chat_session(session_id)?
            .ok_or_else(|| anyhow!("chat session not found"))?;
        let queued = ChatsDb(&store).list_queued_chat_messages_for_session(session_id)?;
        let first = queued
            .first()
            .map(|row| QueuedMessage::deserialize(&row.payload_json))
            .transpose()?;
        if first.is_some() && !self.holds_queue(session_id) {
            return Err(anyhow!(
                "Send or remove queued messages before switching agents."
            ));
        }
        if session.harness == agent.harness && session.profile_id == agent.profile {
            if let Some(item) = &first {
                let settings = TurnOverrides {
                    clear_model: agent.model.is_none(),
                    model: agent.model,
                    service_tier: agent.service_tier,
                    permission_mode: session.permission_mode.clone(),
                    reasoning_level: agent.reasoning_level,
                    ..TurnOverrides::default()
                };
                self.persist_recovery_settings(&store, &mut session, &settings, Some(item))?;
            } else if session.model != agent.model {
                return Err(anyhow!("Change this agent's model in the model picker."));
            }
            guard.release().await;
            self.emit_session(Some(session.clone())).await;
            return Ok(session);
        }
        let session = self.switch_agent(session, agent).await?;
        if let Some(first) = first {
            self.reset_queued_settings(session_id, first.agent.as_ref())?;
        }
        guard.release().await;
        self.emit_session(Some(session.clone())).await;
        Ok(session)
    }

    pub(crate) async fn switch_agent(
        self: &Arc<Self>,
        session: StoredChatSession,
        mut agent: account::StoredAgentSelection,
    ) -> Result<StoredChatSession> {
        let owners = self.owners;
        let session_id = session.id.as_str();
        let context_window = self.harnesses.lock().unwrap().as_ref().and_then(|catalog| {
            agents::catalog_entry(catalog, &agent.harness, agent.profile.as_deref())?["models"]
                .as_array()?
                .iter()
                .find(|model| model["id"].as_str() == agent.model.as_deref())?["contextWindow"]
                .as_u64()
        });
        let store = Store::open()?;
        refuse_acp_switch(&store, session_id, &agent.harness)?;
        let target = agents::require_requested(&agent.harness)?;
        let plan_mode = if agents::agent(&session.harness).is_some_and(|agent| {
            (agent.spec().options)().plan_activation == Some(agents::PlanActivation::Command)
        }) {
            session.plan_mode
        } else {
            session.permission_mode.as_deref().and_then(|mode| {
                agents::harness_options(&session.harness)
                    .and_then(|options| options.permission_mode(mode))
            }) == Some(agents::PermissionMode::Plan)
        };
        if plan_mode
            && (target.spec().options)().plan_activation == Some(agents::PlanActivation::Permission)
        {
            agent.permission_mode = Some("plan".into());
        }
        let messages = turns::Turns::messages(&store, session_id)?;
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
                    .find(|message| message.native_harness.as_ref() == Some(&agent.harness))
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
            "name": target.spec().name,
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
        let command_plan = plan_mode
            && agents::agent(&agent.harness).is_some_and(|agent| {
                (agent.spec().options)().plan_activation == Some(agents::PlanActivation::Command)
            });
        ChatsDb(&store).switch_chat_agent(
            owners,
            &agent,
            resume.as_deref(),
            fork_at.as_deref(),
            &marker,
            command_plan,
        )?;
        drop(store);
        agents::end_session(session_id, agents::contract::EndReason::Ended).await;
        self.emit(TurnEvent::message(&stored_to_wire(&marker), session_id));
        Store::open()?
            .get_chat_session(session_id)?
            .ok_or_else(|| anyhow!("chat session not found"))
    }
}

impl Chats {
    #[expect(clippy::too_many_arguments)]
    pub(crate) async fn take_over(
        self: &Arc<Self>,
        session_id: &str,
        agent: account::StoredAgentSelection,
        text: String,
        overrides: TurnOverrides,
        attachments: Vec<AttachmentRef>,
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
        let request_hash = message_request_hash(&text, &overrides, &attachments, &annotations)?;
        let running = match self.turns.state().occupied(session_id).await {
            Some(Occupied::Running { turn_id }) => turn_id,
            _ => None,
        };
        {
            let _mutation = self.queue_persistence.lock().unwrap();
            let store = Store::open()?;
            if let Some(turn) =
                turns::Turns::turn_by_client_id(&store, session_id, &client_turn_id)?
            {
                return Ok(SendMessageResult {
                    turn_id: turn.id,
                    queued: false,
                    existing: true,
                });
            }
            let queue = ChatsDb(&store).list_queued_chat_messages_for_session(session_id)?;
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
                attachments,
                images: Vec::new(),
                annotations,
                dispatch_attempts: 0,
                dispatch_error: None,
                next_retry_at: None,
                agent: Some(agent),
            };
            let mut created_at = now_ms();
            if let Some(row) = queue.first() {
                let first = QueuedMessage::deserialize(&row.payload_json)?;
                if running.is_some() || !first.same_takeover(message.agent.as_ref()) {
                    created_at = row.created_at - 1;
                }
            }
            ChatsDb(&store).insert_queued_chat_message(&StoredQueuedChatMessage {
                id: message.id.clone(),
                session_id: session_id.to_string(),
                client_turn_id: client_turn_id.clone(),
                request_hash,
                payload_json: serde_json::to_value(&message)?,
                created_at,
            })?;
            self.refresh_persisted_queue_locked(session_id, &store)?;
        }
        let stopped = match running.filter(|_| interrupt) {
            Some(turn_id) => self.turns.stop(session_id, Stop::TakeOver(turn_id)).await?,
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
        agent: account::StoredAgentSelection,
    ) -> Result<()> {
        let session = Store::open()?
            .get_chat_session(session_id)?
            .ok_or_else(|| anyhow!("chat session not found"))?;
        let switched = if session.harness == agent.harness && session.profile_id == agent.profile {
            None
        } else {
            Some(self.switch_agent(session, agent).await?)
        };
        self.reset_queued_settings(session_id, None)?;
        if let Some(session) = switched {
            self.emit_session(Some(session)).await;
        }
        Ok(())
    }

    fn reset_queued_settings(
        &self,
        session_id: &str,
        retarget: Option<&account::StoredAgentSelection>,
    ) -> Result<()> {
        let store = Store::open()?;
        let _mutation = self.queue_persistence.lock().unwrap();
        let tx = store.begin_immediate()?;
        for row in ChatsDb(&store).list_queued_chat_messages_for_session(session_id)? {
            let mut message = QueuedMessage::deserialize(&row.payload_json)?;
            if message.agent.is_some() && !message.same_takeover(retarget) {
                continue;
            }
            message.agent = None;
            message.overrides = TurnOverrides::default();
            ChatsDb(&store)
                .update_queued_chat_message(&row.id, &serde_json::to_value(&message)?)?;
        }
        tx.commit()?;
        self.refresh_persisted_queue_locked(session_id, &store)
    }
}
