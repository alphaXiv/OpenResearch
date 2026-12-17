use std::path::PathBuf;
use std::sync::{Arc, Weak};

use async_trait::async_trait;
use serde_json::Value;

use crate::db::ChatsDb;
use crate::ChatEvent;
use crate::Chats;
use agents::contract::{
    NativeConfiguration, NativeState, PermissionDecision, Provisions, SessionHost, SessionModels,
    SessionNote, UsageEvent,
};
use agents::transcript::{OrxDisplay, WirePart};
use agents::PermissionMode;
use store::{InvocationIdentity, LocalProject, Store};
use system::error::{anyhow, Result};
use turns::record_unowned;

struct ChatEvents {
    host: Weak<Chats>,
    session_id: String,
    harness: String,
    project: Option<LocalProject>,
    env: Arc<turns::AgentEnv>,
}

pub(crate) fn session_events(
    host: &Arc<Chats>,
    session_id: &str,
    harness: &str,
    project: Option<LocalProject>,
) -> Arc<dyn SessionHost> {
    Arc::new(ChatEvents {
        host: Arc::downgrade(host),
        session_id: session_id.to_string(),
        harness: harness.to_string(),
        project,
        env: host.env.clone(),
    })
}

impl ChatEvents {
    fn host(&self) -> Result<Arc<Chats>> {
        self.host.upgrade().ok_or_else(|| {
            anyhow!(
                "OpenResearch stopped before chat {} finished",
                self.session_id
            )
        })
    }

    fn project(&self) -> Result<LocalProject> {
        if let Some(project) = &self.project {
            return Ok(project.clone());
        }
        let store = Store::open()?;
        let session = store
            .get_chat_session(&self.session_id)?
            .ok_or_else(|| anyhow!("chat {} is gone", self.session_id))?;
        store
            .get_local_project(&session.project_id)?
            .ok_or_else(|| anyhow!("the project of chat {} is gone", self.session_id))
    }
}

#[async_trait]
impl SessionHost for ChatEvents {
    fn notify(&self, note: SessionNote<'_>) {
        match note {
            SessionNote::Closed => {
                let prefix = format!("{}-late:{}:", self.harness, self.session_id);
                if let Err(error) = Store::open().and_then(|store| {
                    turns::Turns::finalize_usage_turns(&store, &prefix, "cancelled")
                }) {
                    eprintln!(
                        "orx up: could not close {} sub-agent usage: {error}",
                        self.harness
                    );
                }
            }
            SessionNote::BackgroundChanged => {
                if let Some(host) = self.host.upgrade() {
                    host.emit(turns::TurnEvent::ChatBackground {
                        session_id: self.session_id.clone(),
                    });
                }
            }
            SessionNote::Continuation => {
                if let Some(host) = self.host.upgrade() {
                    let session_id = self.session_id.clone();
                    tokio::spawn(async move { host.record_continuation(&session_id).await });
                }
            }
            SessionNote::AuthChanged { profile, state } => {
                if let Some(host) = self.host.upgrade() {
                    host.emit(ChatEvent::HarnessAuth {
                        harness: self.harness.clone(),
                        profile: profile.map(str::to_string),
                        auth_state: state,
                    });
                }
            }
            SessionNote::Title { title, busy } => {
                let title = title.trim();
                if title.is_empty() {
                    return;
                }
                let Ok(store) = Store::open() else {
                    return;
                };
                if ChatsDb(&store)
                    .set_chat_session_title_if_placeholder(&self.session_id, title)
                    .unwrap_or(false)
                {
                    self.emit_session(&store, busy);
                }
            }
            SessionNote::SessionChanged { busy } => {
                if let Ok(store) = Store::open() {
                    self.emit_session(&store, busy);
                }
            }
            SessionNote::PromptGone(prompt_id) => {
                if let Some(host) = self.host.upgrade() {
                    host.turns
                        .resolve_zombie_prompt(&self.session_id, prompt_id);
                }
            }
            SessionNote::SteerReleased(steer_id) => {
                if let Some(host) = self.host.upgrade() {
                    host.release_steer(&self.session_id, steer_id);
                }
            }
            SessionNote::GateRestored {
                token,
                plan,
                bypass,
            } => {
                if let Some(host) = self.host.upgrade() {
                    host.turns
                        .restore_gate_token(&self.session_id, token, plan, bypass);
                }
            }
            SessionNote::Rerouted { key, model } => {
                let identity = InvocationIdentity {
                    harness: self.harness.clone(),
                    model: model.to_string(),
                    provider: None,
                };
                if let Err(error) = Store::open()
                    .and_then(|store| turns::Turns::record_native_reroute(&store, key, &identity))
                {
                    eprintln!("orx up: could not record {} reroute: {error}", self.harness);
                }
            }
        }
    }

    fn prepare_command(&self, command: &mut tokio::process::Command) -> Result<()> {
        let up_port = self.host.upgrade().and_then(|host| host.up_port());
        self.env
            .prepare(command, &self.session_id, &self.harness, up_port)
    }

    async fn playbook(&self, skills_dir: Option<&'static str>) -> Result<(PathBuf, PathBuf)> {
        let project = self.project()?;
        let session_id = self.session_id.clone();
        tokio::task::spawn_blocking(move || {
            crate::playbook::ensure_playbook(&project, &session_id, skills_dir)
        })
        .await
        .map_err(|e| anyhow!("playbook task failed: {e}"))?
    }

    fn skills_fingerprint(&self, harness: &str) -> Option<u64> {
        projects::skills::fingerprint(harness)
    }

    fn command_is_readonly(&self, command: &str) -> bool {
        self.host
            .upgrade()
            .is_some_and(|host| host.turns.command_is_readonly(command))
    }

    fn provisions(&self) -> Provisions {
        Provisions {
            up_port: self.host.upgrade().and_then(|host| host.up_port()),
            agent_token: self.env.agent_token(&self.session_id),
        }
    }

    fn delegated(&self) -> bool {
        Store::open()
            .and_then(|store| store.delegation(&self.session_id))
            .is_ok_and(|delegation| delegation.parent.is_some())
    }

    fn idle_usage(&self, events: &[UsageEvent]) -> Result<()> {
        let store = Store::open()?;
        for event in events {
            record_unowned(&store, &self.harness, &self.session_id, event)?;
        }
        Ok(())
    }

    async fn is_busy(&self) -> bool {
        match self.host.upgrade() {
            Some(host) => host
                .turns
                .state()
                .occupied(&self.session_id)
                .await
                .is_some(),
            None => false,
        }
    }

    async fn steer(&self, text: String, shown: Option<OrxDisplay>) -> Result<()> {
        self.host()?
            .steer_message(
                &self.session_id,
                text,
                Default::default(),
                Vec::new(),
                Vec::new(),
                None,
                shown,
            )
            .await?;
        Ok(())
    }

    fn steer_pending(&self, steer_id: &str) -> bool {
        self.host
            .upgrade()
            .is_some_and(|host| host.steer_pending(&self.session_id, steer_id))
    }

    fn mint_gate(&self, plan: bool, bypass: bool) -> String {
        match self.host.upgrade() {
            Some(host) => host.turns.mint_gate_token(&self.session_id, plan, bypass),
            None => uuid::Uuid::new_v4().to_string(),
        }
    }

    fn settle_permission(&self, prompt_id: &str, decision: PermissionDecision) -> Result<()> {
        self.host()?.turns.settle_permission(prompt_id, decision)
    }

    fn permission_mode(&self) -> Result<Option<PermissionMode>> {
        let session = Store::open()?.get_chat_session(&self.session_id)?;
        Ok(session
            .and_then(|session| session.permission_mode)
            .and_then(|id| PermissionMode::from_id(&id)))
    }

    async fn permission_mode_changed(
        &self,
        previous: PermissionMode,
        mode: PermissionMode,
    ) -> Result<()> {
        self.host()?
            .sync_permission_mode(&self.session_id, &self.harness, previous, mode)
            .await
    }

    fn permission_id(&self) -> Result<Option<String>> {
        let session = Store::open()?
            .get_chat_session(&self.session_id)?
            .ok_or_else(|| anyhow!("chat session not found"))?;
        Ok(session
            .permission_mode
            .filter(|_| session.harness == self.harness))
    }

    fn resolve_stale_prompts(&self) -> Result<()> {
        self.host()?
            .turns
            .resolve_stale_prompts(&self.session_id, true)
    }

    async fn set_plan_mode(&self, plan_mode: bool) -> Result<()> {
        self.host()?
            .set_plan_mode(&self.session_id, plan_mode)
            .await?;
        Ok(())
    }

    fn workdir(&self) -> Result<PathBuf> {
        let project = self.project()?;
        projects::git::existing_session_worktree_path(&Store::open()?, &project, &self.session_id)
    }

    fn saved_parts(&self) -> Result<Vec<WirePart>> {
        let mut parts = Vec::new();
        for message in turns::Turns::messages(&Store::open()?, &self.session_id)? {
            parts.extend(serde_json::from_value::<Vec<WirePart>>(message.parts_json)?);
        }
        Ok(parts)
    }

    fn models(&self) -> &dyn SessionModels {
        self
    }

    fn native(&self) -> &dyn NativeState {
        self
    }
}

#[async_trait]
impl SessionModels for ChatEvents {
    fn invocation_context(&self, model: &str) -> Result<String> {
        let identity = InvocationIdentity {
            harness: self.harness.clone(),
            model: model.to_string(),
            provider: None,
        };
        identity.validate()?;
        Ok(serde_json::to_string(&identity)?)
    }

    async fn resolved(&self, profile: Option<&str>, model: &str) -> Option<String> {
        let host = self.host.upgrade()?;
        let payload = host.harnesses.lock().unwrap().clone()?;
        agents::catalog_entry(&payload, &self.harness, profile)?["models"]
            .as_array()?
            .iter()
            .find(|entry| entry["id"].as_str() == Some(model))?["resolvedModel"]
            .as_str()
            .map(str::to_owned)
    }

    fn rerouted(&self, key: &str) -> Option<String> {
        let identity = Store::open()
            .ok()?
            .native_invocation_identity(&self.harness, key);
        Some(identity.ok()??.model)
    }

    fn used_since(&self, since: i64) -> Result<Vec<String>> {
        turns::Turns::invocation_models(&Store::open()?, &self.harness, &self.session_id, since)
    }

    fn review(&self) -> Result<Option<String>> {
        Ok(Store::open()?.ui_state()?.opencode_review_model)
    }
}

#[async_trait]
impl NativeState for ChatEvents {
    fn configuration(&self) -> Result<Option<Value>> {
        Ok(turns::Turns::acp_state(&Store::open()?, &self.session_id)?
            .map(|state| state.configuration))
    }

    fn configure(&self, change: NativeConfiguration<'_>) -> Result<()> {
        let store = Store::open()?;
        match change {
            NativeConfiguration::Replace(configuration) => {
                ChatsDb(&store).set_acp_configuration(&self.session_id, configuration)?
            }
            NativeConfiguration::Update(update) => {
                ChatsDb(&store).apply_acp_configuration_update(&self.session_id, update)?
            }
            NativeConfiguration::Set { path, value } => {
                ChatsDb(&store).set_acp_configuration_value(&self.session_id, path, value)?
            }
        }
        Ok(())
    }

    fn handed_off(&self) -> Result<bool> {
        let store = Store::open()?;
        let session = store
            .get_chat_session(&self.session_id)?
            .ok_or_else(|| anyhow!("chat {} is gone", self.session_id))?;
        Ok(crate::handoff::position_for(&store, &session)?.switched)
    }

    async fn reserve(&self) -> Result<Box<dyn Send>> {
        let guard = self
            .host()?
            .turns
            .reserve(&self.session_id, turns::Reserve::Turn(None))
            .await
            .ok_or_else(|| {
                anyhow!("Chat is busy; try changing the option again after the turn finishes")
            })?;
        Ok(Box::new(guard))
    }
}

impl ChatEvents {
    fn emit_session(&self, store: &Store, busy: bool) {
        if let (Some(host), Ok(Some(session))) = (
            self.host.upgrade(),
            store.get_chat_session(&self.session_id),
        ) {
            host.emit(ChatEvent::ChatSession {
                session: Box::new(crate::session_json(&session, busy)),
            });
        }
    }
}
