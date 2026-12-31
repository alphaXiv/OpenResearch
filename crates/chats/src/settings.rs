use crate::db::ChatStore;
use std::collections::HashMap;
use std::sync::Arc;

use crate::db::ChatsDb;
use crate::forks::active_path;
use crate::{delegation, Chats};
use store::{Store, StoredChatSession};
use system::error::{anyhow, Result};
use turns::TurnOverrides;

impl Chats {
    pub(crate) async fn set_goal(
        &self,
        session_id: &str,
        goal: Option<&str>,
    ) -> Result<Option<StoredChatSession>> {
        let store = Store::open()?;
        ChatsDb(&store).set_chat_session_goal(session_id, goal)?;
        Ok(self.emit_session(store.get_chat_session(session_id)?).await)
    }

    pub(crate) async fn set_plan_mode(
        &self,
        session_id: &str,
        plan_mode: bool,
    ) -> Result<Option<StoredChatSession>> {
        let store = Store::open()?;
        let Some(session) = store.get_chat_session(session_id)? else {
            return Ok(None);
        };
        if !agents::agent(&session.harness).is_some_and(|agent| {
            (agent.spec().options)().plan_activation == Some(agents::PlanActivation::Command)
        }) {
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
                && agents::agent(&session.harness)
                    .is_some_and(|agent| agent.spec().caps.plan_reset)
                && (session.plan_mode || session.plan_reset_pending);
            ChatsDb(&store).set_chat_session_plan_state(session_id, plan_mode, reset_pending)?;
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

    pub(crate) async fn save_steer_settings(
        &self,
        session: &StoredChatSession,
        overrides: &TurnOverrides,
    ) -> Result<()> {
        let given = |value: &Option<String>| value.clone().filter(|value| !value.is_empty());
        let tier = given(&overrides.service_tier)
            .filter(|tier| session.service_tier.as_ref() != Some(tier));
        if let Some(tier) = &tier {
            agents::agent(&session.harness)
                .and_then(|agent| agent.spec().caps.service_tier(tier))
                .ok_or_else(|| anyhow!("invalid speed for the selected agent"))?;
        }

        if let Some(mode) = given(&overrides.permission_mode)
            .filter(|mode| session.permission_mode.as_ref() != Some(mode))
        {
            self.set_permission_mode(&session.id, &mode).await?;
        }

        let model = given(&overrides.model);
        let new_model = (overrides.clear_model || model.is_some()) && session.model != model;
        let level = given(&overrides.reasoning_level);
        let new_level = (overrides.clear_reasoning_level || level.is_some())
            && session.reasoning_level != level;
        if !new_model && tier.is_none() && !new_level {
            return Ok(());
        }

        let store = Store::open()?;
        if new_model {
            ChatsDb(&store).set_chat_session_model(&session.id, model.as_deref())?;
        }
        if let Some(tier) = &tier {
            ChatsDb(&store).set_chat_session_service_tier(&session.id, Some(tier))?;
        }
        if new_level {
            ChatsDb(&store).set_chat_session_reasoning_level(&session.id, level.as_deref())?;
        }
        self.emit_session(store.get_chat_session(&session.id)?)
            .await;
        Ok(())
    }

    pub(crate) async fn sync_permission_mode(
        &self,
        session_id: &str,
        harness: &agents::Harness,
        previous: agents::PermissionMode,
        mode: agents::PermissionMode,
    ) -> Result<()> {
        use agents::PermissionMode;
        self.turns
            .steering()
            .set_planning(session_id, mode == PermissionMode::Plan);
        let updated = {
            let store = Store::open()?;
            let mut changes = self.permission_changes.lock().unwrap();
            let Some(session) = store.get_chat_session(session_id)? else {
                return Ok(());
            };
            let selected = session
                .permission_mode
                .as_deref()
                .and_then(|id| {
                    agents::harness_options(&session.harness)
                        .and_then(|options| options.permission_mode(id))
                })
                .unwrap_or(PermissionMode::Auto);
            if session.harness != *harness || selected != previous {
                return Ok(());
            }
            let id = agents::harness_options(harness)
                .and_then(|options| options.permission_id_for_mode(mode))
                .ok_or_else(|| {
                    anyhow!("{harness} reported a permission mode orx does not offer")
                })?;
            ChatsDb(&store).set_chat_session_permission_mode(session_id, &id)?;
            let revision = changes
                .get(session_id)
                .map_or(1, |(revision, _)| revision + 1);
            changes.insert(session_id.to_string(), (revision, id));
            self.turns.permissions().set_gate_mode(
                session_id,
                Some(mode == PermissionMode::Plan),
                mode == PermissionMode::Bypass,
            );
            store.get_chat_session(session_id)?
        };
        self.emit_session(updated).await;
        Ok(())
    }

    pub(crate) async fn set_permission_mode(
        &self,
        session_id: &str,
        permission_mode: &str,
    ) -> Result<Option<StoredChatSession>> {
        let store = Store::open()?;
        let Some(session) = store.get_chat_session(session_id)? else {
            return Ok(None);
        };
        let Some(mode) = agents::harness_options(&session.harness)
            .and_then(|options| options.permission_mode(permission_mode))
        else {
            return Err(anyhow!("invalid permission mode for the selected agent"));
        };
        if let Some(agent) = agents::agent(&session.harness) {
            agent.check_mode(mode).map_err(api::bad_request)?;
        }
        {
            let mut changes = self.permission_changes.lock().unwrap();
            let revision = changes
                .get(session_id)
                .map_or(1, |(revision, _)| revision + 1);
            ChatsDb(&store).set_chat_session_permission_mode(session_id, permission_mode)?;
            changes.insert(
                session_id.to_string(),
                (revision, permission_mode.to_string()),
            );
            self.turns.permissions().set_gate_mode(
                session_id,
                None,
                mode == agents::PermissionMode::Bypass,
            );
        }
        Ok(self.emit_session(store.get_chat_session(session_id)?).await)
    }

    pub(crate) fn spawn_title_generation(
        self: &Arc<Self>,
        session_id: String,
        harness_id: agents::Harness,
        first_message: String,
        model: Option<String>,
        profile: Option<String>,
    ) {
        let host = self.clone();
        tokio::spawn(async move {
            let Some(agent) = agents::agent(&harness_id) else {
                return;
            };
            let Some(title) = agents::generate_name(
                agent.as_ref(),
                &agents::title::title_prompt(&first_message),
                model.as_deref(),
                profile.as_deref(),
            )
            .await
            else {
                return;
            };
            let Ok(store) = Store::open() else { return };
            if !matches!(
                ChatsDb(&store).set_chat_session_title_if_placeholder(&session_id, &title),
                Ok(true)
            ) {
                return;
            }
            let session = store.get_chat_session(&session_id).ok().flatten();
            host.emit_session(session).await;
        });
    }

    pub(crate) fn spawn_project_name_suggestion(self: &Arc<Self>, session_id: &str) {
        let host = self.clone();
        let session_id = session_id.to_string();
        tokio::spawn(async move {
            let Some((harness_id, model, profile, conversation)) = project_name_input(&session_id)
            else {
                return;
            };
            let Some(agent) = agents::agent(&harness_id) else {
                return;
            };
            let prompt = agents::title::project_name_prompt(&conversation);
            let Some(name) = agents::generate_name(
                agent.as_ref(),
                &prompt,
                model.as_deref(),
                profile.as_deref(),
            )
            .await
            else {
                return;
            };
            let Ok(store) = Store::open() else { return };
            if let Err(error) = ChatsDb(&store).set_suggested_project_name(&session_id, &name) {
                eprintln!("orx up: could not save the project name suggested for chat {session_id}: {error}");
                return;
            }
            let session = store.get_chat_session(&session_id).ok().flatten();
            host.emit_session(session).await;
        });
    }

    pub(crate) async fn set_title(
        &self,
        session_id: &str,
        title: &str,
    ) -> Result<Option<StoredChatSession>> {
        let store = Store::open()?;
        ChatsDb(&store).set_chat_session_title(session_id, title, "user")?;
        Ok(self.emit_session(store.get_chat_session(session_id)?).await)
    }
}

pub fn stamp_turn_revisions(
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

pub fn resolve_plan_change(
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

pub fn resolve_permission_change(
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

/// The agent and the first two turns of a chat in a new project that has no
/// name yet, or `None` once the chat is past its second turn or its project is
/// named.
pub fn project_name_input(
    session_id: &str,
) -> Option<(agents::Harness, Option<String>, Option<String>, String)> {
    const MESSAGE_CAP: usize = 600;
    let store = Store::open().ok()?;
    let session = store.get_chat_session(session_id).ok().flatten()?;
    if session.side_parent_session_id.is_some() {
        return None;
    }
    let project = ::projects::get_local_project(&store, &session.project_id)
        .ok()
        .flatten()?;
    if !project.is_unnamed_scratch()
        || ChatsDb(&store)
            .suggested_project_name(session_id)
            .ok()?
            .is_some()
    {
        return None;
    }
    let messages = turns::Turns::messages(&store, session_id).ok()?;
    let path = active_path(&messages, session.active_leaf_id.as_deref());
    let turns = path.iter().filter(|message| message.role == "user").count();
    if turns == 0 || turns > 2 {
        return None;
    }
    let conversation: Vec<String> = path
        .iter()
        .filter(|message| matches!(message.role.as_str(), "user" | "assistant"))
        .filter_map(|message| {
            let text: String = delegation::message_text(message)
                .chars()
                .take(MESSAGE_CAP)
                .collect();
            (!text.is_empty()).then(|| format!("{}: {text}", message.role))
        })
        .collect();
    Some((
        session.harness,
        session.model,
        session.profile_id,
        conversation.join("\n\n"),
    ))
}
