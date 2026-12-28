use crate::db::ChatStore;
use std::sync::Arc;

use serde::Deserialize;

use crate::attachments::{
    attachment_path, attachments_dir, stays_in_attachments_dir, SavedAttachment,
};
use crate::db::ChatsDb;
use crate::switch::fresh_branches;
use crate::ChatEvent;
use crate::{
    handoff, AnnotatedText, Chats, SendTurnRequest, TranscriptDisplay, TurnAdmission,
    TurnAttachments, TurnSubmission,
};
use agents::transcript::{TextAnnotation, WirePart};
use store::{Store, StoredChatSession};
use system::error::{anyhow, Result};
use system::now_ms;
use turns::db::StoredChatMessage;
use turns::transcript::{is_reseeded_compaction, COMPACTED_TOOL};
use turns::Reserve;
use turns::TurnOverrides;
use turns::{session_harness, transcript::stored_to_wire};

impl Chats {
    pub(crate) async fn fork_turn(
        self: &Arc<Self>,
        session_id: &str,
        message_id: &str,
        kind: ForkKind,
    ) -> Result<bool> {
        let owners = self.owners;
        let mut overrides = TurnOverrides::default();
        let store = Store::open()?;
        let messages = turns::Turns::messages(&store, session_id)?;
        let target = messages
            .iter()
            .find(|m| m.id == message_id)
            .ok_or_else(|| anyhow!("message not found"))?;
        let anchor = turn_anchor(&messages, target)
            .ok_or_else(|| anyhow!("this message is not part of a turn that can be re-sampled"))?;
        let anchor_parts: Vec<WirePart> = Deserialize::deserialize(&anchor.parts_json)?;
        let steers: Vec<WirePart> = match &kind {
            ForkKind::Edit(_) => Vec::new(),
            ForkKind::Retry => {
                let target_parts: Vec<WirePart> = Deserialize::deserialize(&target.parts_json)?;
                target_parts
                    .into_iter()
                    .filter(|part| part.kind == "steer")
                    .collect()
            }
        };
        let inputs: Vec<&WirePart> = anchor_parts
            .iter()
            .chain(steers.iter().flat_map(|steer| &steer.children))
            .collect();
        let text = match &kind {
            ForkKind::Edit(edited) => edited.trim().to_string(),
            ForkKind::Retry => anchor_parts
                .iter()
                .filter(|part| part.kind == "text")
                .chain(&steers)
                .filter_map(|part| part.text.as_deref())
                .collect::<Vec<_>>()
                .join("\n"),
        };
        let annotations = inputs
            .iter()
            .filter(|part| part.kind == "annotation")
            .filter_map(|part| part.text.clone())
            .map(|text| TextAnnotation { text })
            .collect::<Vec<_>>();
        let attachments = match &kind {
            ForkKind::Edit(_) => Vec::new(),
            ForkKind::Retry => replayed_attachments(inputs.iter().copied())?,
        };
        let orx_input = match kind {
            ForkKind::Retry if anchor_parts.iter().any(|part| part.orx.is_some()) => {
                turns::db::chat_turn_for_user_message(&store, session_id, &anchor.id)?
                    .map(|turn| turn.prepared_input)
            }
            _ => None,
        };
        if text.is_empty() && annotations.is_empty() && attachments.is_empty() {
            return Err(anyhow!("nothing to re-sample"));
        }
        let guard = self
            .turns
            .reserve(session_id, Reserve::Turn(Some(&mut overrides)))
            .await
            .ok_or_else(|| anyhow!("session is busy — interrupt it first"))?;
        let (leaf, display) = match &kind {
            ForkKind::Retry => (
                Some(anchor.id.clone()),
                TranscriptDisplay {
                    text: Some(String::new()),
                    annotations: None,
                    orx: Vec::new(),
                    record_user_message: false,
                },
            ),
            ForkKind::Edit(_) => (
                anchor.parent_id.clone(),
                TranscriptDisplay {
                    text: Some(text.clone()),
                    annotations: Some(annotations.clone()),
                    orx: Vec::new(),
                    record_user_message: true,
                },
            ),
        };
        let session = store
            .get_chat_session(session_id)?
            .ok_or_else(|| anyhow!("chat session not found"))?;
        let forks = forks_at_message(&session.harness);
        let fresh = fresh_branches(owners, &session);
        let foreign = anchor
            .native_harness
            .as_ref()
            .is_some_and(|harness| *harness != session.harness);
        let rewind = if forks {
            None
        } else if fresh || foreign {
            Some(None)
        } else {
            rewind_target(anchor)
        };
        self.leave_branch(&session).await?;
        let native = if forks {
            Some(fork_point(&messages, &session.harness, leaf.as_deref()).unzip())
        } else {
            rewind.clone().map(|native| (native, None))
        };
        self.user_wrote(session_id).await?;
        turns::Turns::set_branch(
            &store,
            owners,
            session_id,
            &[],
            leaf.as_deref(),
            native
                .as_ref()
                .map(|(native, at)| (native.as_deref(), at.as_deref())),
        )?;
        self.emit(ChatEvent::ChatBranch {
            session_id: session_id.to_string(),
            active_leaf_id: leaf,
        });
        let submitted = self
            .send_message_showing(
                session_id,
                SendTurnRequest {
                    messages: vec![AnnotatedText { text, annotations }],
                    prepared_input: orx_input,
                    replace_settings: false,
                    transcript: display,
                    overrides,
                    images: TurnAttachments::Replayed(attachments),
                    admission: TurnAdmission::Preclaimed(guard),
                    client_turn_id: None,
                    request_hash: None,
                    continuation: false,
                },
            )
            .await;
        let started = matches!(&submitted, Ok(TurnSubmission::Started(_)));
        if !started {
            let _ = turns::Turns::set_branch(
                &store,
                owners,
                session_id,
                &[],
                session.active_leaf_id.as_deref(),
                (forks || rewind.is_some()).then_some((
                    session.native_session_id.as_deref(),
                    session.native_fork_at.as_deref(),
                )),
            );
            self.emit(ChatEvent::ChatBranch {
                session_id: session_id.to_string(),
                active_leaf_id: session.active_leaf_id,
            });
        }
        submitted.map(|_| started)
    }

    pub(crate) async fn select_branch(
        self: &Arc<Self>,
        session_id: &str,
        leaf_id: &str,
    ) -> Result<String> {
        let owners = self.owners;
        let guard = self
            .turns
            .reserve(session_id, Reserve::Turn(None))
            .await
            .ok_or_else(|| anyhow!("session is busy — interrupt it first"))?;
        let store = Store::open()?;
        let path = turns::db::branch_to_root(&store, session_id, leaf_id)?;
        let tip = path.first().ok_or_else(|| anyhow!("message not found"))?;
        let session = store
            .get_chat_session(session_id)?
            .ok_or_else(|| anyhow!("chat session not found"))?;
        self.leave_branch(&session).await?;
        let (native, at) = if forks_at_message(&session.harness) {
            path.iter()
                .find_map(|message| native_fork_point(message, &session.harness))
                .unzip()
        } else if fresh_branches(owners, &session) {
            (None, None)
        } else {
            let resume = path
                .iter()
                .find(|message| {
                    message.native_harness.as_ref() == Some(&session.harness)
                        || (message.native_harness.is_none()
                            && (message.result_native_session_id.is_some()
                                || message.base_native_session_id.is_some()))
                })
                .and_then(|message| {
                    message
                        .result_native_session_id
                        .clone()
                        .or_else(|| message.base_native_session_id.clone())
                });
            (resume, None)
        };
        turns::Turns::set_branch(
            &store,
            owners,
            session_id,
            &[],
            Some(&tip.id),
            Some((native.as_deref(), at.as_deref())),
        )?;
        self.emit(ChatEvent::ChatBranch {
            session_id: session_id.to_string(),
            active_leaf_id: Some(tip.id.clone()),
        });
        guard.release().await;
        self.emit_session(store.get_chat_session(session_id)?).await;
        Ok(tip.id.clone())
    }

    pub(crate) async fn leave_branch(&self, session: &StoredChatSession) -> Result<()> {
        let owners = self.owners;
        if let Some(agent) = session_harness(owners.chats, &session.harness, &session.id) {
            agent.stop_idle(&session.id).await?;
        }
        Ok(())
    }

    pub(crate) async fn open_side_chat(
        &self,
        parent: &StoredChatSession,
        agent: Option<account::StoredAgentSelection>,
    ) -> Result<StoredChatSession> {
        let catalog = self.harnesses.lock().unwrap().clone();
        let store = Store::open()?;
        let transaction = store.begin_immediate()?;
        let parent = store
            .get_chat_session(&parent.id)?
            .ok_or_else(|| anyhow!("chat session is gone"))?;
        let mut session = side_chat_session(&store, &parent)?;
        if let Some(agent) = agent {
            session.harness = agent.harness;
            session.profile_id = agent.profile;
            session.model = agent.model;
            session.service_tier = agent.service_tier;
            session.permission_mode = agent.permission_mode;
            session.reasoning_level = agent.reasoning_level;
        }
        if let Some(payload) = catalog.as_ref() {
            session.model = agents::selected_model(
                payload,
                &session.harness,
                session.profile_id.as_deref(),
                session.model.as_deref(),
            )?;
        }
        ChatsDb(&store).create_chat_session(&session)?;
        ChatsDb(&store).set_chat_lit_sources(
            &session.id,
            ChatsDb(&store).chat_lit_sources(&parent.id)?.as_deref(),
        )?;
        transaction.commit()?;
        if self.turns.state().deleting(&parent.id) || store.get_chat_session(&parent.id)?.is_none()
        {
            ChatsDb(&store).delete_chat_session(self.leases(), &session.id)?;
            return Err(anyhow!("chat session is gone"));
        }
        self.emit_session(Some(session.clone())).await;
        Ok(session)
    }
}

pub fn forks_at_message(harness: &agents::Harness) -> bool {
    agents::agent(harness).is_some_and(|agent| agent.spec().caps.forks_at_message)
}

pub fn native_fork_point(
    message: &turns::db::BranchMessage,
    harness: &agents::Harness,
) -> Option<(String, String)> {
    if message.role != "assistant" || message.native_harness.as_ref() != Some(harness) {
        return None;
    }
    Some((
        message.result_native_session_id.clone()?,
        message.result_native_message_id.clone()?,
    ))
}

pub fn fork_point(
    messages: &[StoredChatMessage],
    harness: &agents::Harness,
    leaf: Option<&str>,
) -> Option<(String, String)> {
    active_path(messages, Some(leaf?))
        .into_iter()
        .rev()
        .filter(|message| {
            message.role == "assistant" && message.native_harness.as_ref() == Some(harness)
        })
        .find_map(|message| {
            Some((
                message.result_native_session_id.clone()?,
                message.result_native_message_id.clone()?,
            ))
        })
}

pub fn rewind_target(anchor: &StoredChatMessage) -> Option<Option<String>> {
    match &anchor.base_native_session_id {
        Some(base) => Some(Some(base.clone())),
        None if anchor.parent_id.is_none() => Some(None),
        None => None,
    }
}

pub fn turn_anchor<'a>(
    messages: &'a [StoredChatMessage],
    message: &'a StoredChatMessage,
) -> Option<&'a StoredChatMessage> {
    let mut current = message;
    loop {
        if current.role == "user" {
            return Some(current);
        }
        let parent = current.parent_id.as_deref()?;
        current = messages.iter().find(|m| m.id == parent)?;
    }
}

pub fn active_path<'a>(
    messages: &'a [StoredChatMessage],
    leaf: Option<&str>,
) -> Vec<&'a StoredChatMessage> {
    let mut earlier = messages.iter().rev();
    let Some(mut current) = leaf.and_then(|id| earlier.find(|m| m.id == id)) else {
        return messages.iter().collect();
    };
    let mut path = vec![current];
    let mut index = None;
    while let Some(parent) = current.parent_id.as_deref() {
        let found = earlier.find(|m| m.id == parent).or_else(|| {
            let by_id = index.get_or_insert_with(|| {
                let mut rows: std::collections::HashMap<_, _> =
                    messages.iter().map(|m| (m.id.as_str(), m)).collect();
                for row in &path {
                    rows.remove(row.id.as_str());
                }
                rows
            });
            by_id.remove(parent)
        });
        let Some(found) = found else {
            break;
        };
        current = found;
        path.push(current);
    }
    path.reverse();
    path
}

pub fn side_chat_context<'a>(
    parent: &str,
    messages: impl IntoIterator<Item = &'a StoredChatMessage>,
) -> Option<String> {
    let snapshot = handoff::snapshot(messages, handoff::budget(None));
    side_chat_prompt(parent, snapshot)
}

fn side_chat_prompt(parent: &str, snapshot: String) -> Option<String> {
    (!snapshot.is_empty()).then(|| format!(
        "<orx-side-chat-context>\nThis is a side chat branched from chat `{parent}`, which may still be running in this same worktree and may have moved on since. Below is that chat as of when this side chat opened; before answering about where that chat is now, call `read {{\"chatId\":\"{parent}\"}}`. Do not modify files unless the user asks.\n{snapshot}\n</orx-side-chat-context>"
    ))
}

pub fn effective_bootstrap_context(
    store: &Store,
    session: &StoredChatSession,
) -> Result<Option<String>> {
    if let Some(context) = &session.bootstrap_context {
        let messages = turns::Turns::messages(store, &session.id)?;
        let compacted = messages
            .iter()
            .rev()
            .find(|message| is_reseeded_compaction(message))
            .or_else(|| {
                messages.iter().rev().find(|message| {
                    stored_to_wire(message).parts.iter().any(|part| {
                        part.tool.as_deref() == Some(COMPACTED_TOOL)
                            && part
                                .state
                                .as_ref()
                                .is_some_and(|state| state.status == "completed")
                    })
                })
            });
        let retained = compacted.is_none_or(|compacted| {
            session.active_leaf_id.as_deref().is_some_and(|leaf| {
                active_path(&messages, Some(leaf))
                    .iter()
                    .any(|message| message.id == compacted.id)
            })
        });
        if retained {
            return Ok(Some(context.clone()));
        }
    }
    let (Some(parent), Some(leaf)) = (
        &session.side_parent_session_id,
        &session.side_parent_leaf_id,
    ) else {
        return Ok(None);
    };
    let snapshot = handoff::branch_snapshot(store, parent, leaf)?;
    Ok(side_chat_prompt(parent, snapshot))
}

fn side_chat_session(store: &Store, parent: &StoredChatSession) -> Result<StoredChatSession> {
    let (leaf, bootstrap_context) = match &parent.active_leaf_id {
        Some(id) if turns::db::chat_message_in_session(store, &parent.id, id)? => {
            (Some(id.clone()), None)
        }
        _ => {
            let messages = turns::Turns::messages(store, &parent.id)?;
            (None, side_chat_context(&parent.id, &messages))
        }
    };
    let now = now_ms();
    Ok(StoredChatSession {
        profile_id: parent.profile_id.clone(),
        id: format!("chat_{}", uuid::Uuid::new_v4()),
        project_id: parent.project_id.clone(),
        harness: parent.harness.clone(),
        native_session_id: None,
        native_fork_at: None,
        title: None,
        title_source: None,
        model: parent.model.clone(),
        service_tier: parent.service_tier.clone(),
        permission_mode: parent.permission_mode.clone().filter(|mode| {
            agents::harness_options(&parent.harness)
                .and_then(|options| options.permission_mode(mode))
                != Some(agents::PermissionMode::Plan)
        }),
        plan_mode: false,
        plan_reset_pending: false,
        reasoning_level: parent.reasoning_level.clone(),
        archived: false,
        context_usage_json: None,
        bootstrap_context,
        goal: None,
        active_leaf_id: None,
        side_parent_session_id: Some(parent.id.clone()),
        side_parent_leaf_id: leaf,
        created_at: now,
        updated_at: now,
    })
}

pub fn replayed_attachments<'a>(
    parts: impl IntoIterator<Item = &'a WirePart>,
) -> Result<Vec<SavedAttachment>> {
    let dir = attachments_dir()?;
    let mut saved = Vec::new();
    for part in parts.into_iter().filter(|part| part.kind == "image") {
        let Some(file_name) = part.text.clone() else {
            continue;
        };
        if !stays_in_attachments_dir(&file_name) {
            continue;
        }
        let path = attachment_path(&dir, &file_name);
        if !path.exists() {
            continue;
        }
        let display_name = match file_name.rsplit_once('/') {
            Some((_, name)) => name,
            None => file_name
                .split_once("__")
                .map_or(file_name.as_str(), |(_, name)| name),
        }
        .to_string();
        saved.push(SavedAttachment {
            file_name,
            path,
            display_name,
        });
    }
    Ok(saved)
}

pub enum ForkKind {
    Retry,
    Edit(String),
}
