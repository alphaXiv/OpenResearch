use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Instant;

pub use super::client::{Client, Stop};
use super::launch::{connect, spawn, stderr_path, Attached, StderrLog};
use super::one_shot::stop_one_shots;
pub use super::session::Event;
use crate::process::native::Definition;
use agents_contract::{
    Background, BackgroundTasks, HeldReply, InterruptOutcome, SessionHost, SessionRef, TaskStatus,
};
use agents_shared::accounts::installs::Copies;
use async_trait::async_trait;
use system::error::{anyhow, bail, Result};

type ClientSlot = Arc<tokio::sync::Mutex<Option<Arc<Client>>>>;

#[derive(Default)]
pub struct Host {
    clients: Mutex<HashMap<String, ClientSlot>>,
    reaper_started: std::sync::atomic::AtomicBool,
}

static HOST: LazyLock<Arc<Host>> = LazyLock::new(Arc::default);

pub fn host() -> &'static Arc<Host> {
    &HOST
}

impl Host {
    pub async fn get(
        self: &Arc<Self>,
        session: &SessionRef,
        definition: &Definition,
        cwd: &Path,
        log: Option<&Path>,
        copies: Copies,
    ) -> Result<Arc<Client>> {
        let (session_id, events) = (session.session_id.as_str(), &session.events);
        self.start_reaper();
        let id: agents_contract::Harness = definition.id.parse()?;
        let skills_fingerprint = session.skills_fingerprint;
        let skills = tokio::task::spawn_blocking(move || skills_fingerprint(&id))
            .await
            .map_err(|error| anyhow!("skill catalog task failed: {error}"))?;
        let slot = self
            .clients
            .lock()
            .unwrap()
            .entry(session_id.to_owned())
            .or_default()
            .clone();
        let mut saved = slot.lock().await;
        if let Some(client) = saved.as_ref().filter(|client| {
            client.closed.borrow().is_none()
                && client.alphaxiv_signed_in == account::alphaxiv::signed_in()
                && (!agents_contract::playbook::skills_changed(client.skills, skills)
                    || client.running_a_command())
                && client.launch == *definition
        }) {
            *client.idle_since.lock().unwrap() = None;
            return Ok(client.clone());
        }
        if let Some(client) = saved.take() {
            client.shutdown().await;
        }
        let client = spawn(
            definition,
            cwd,
            session_id,
            events.clone(),
            skills,
            log,
            copies,
        )
        .await?;
        *client.idle_since.lock().unwrap() = None;
        *saved = Some(client.clone());
        Ok(client)
    }

    pub async fn adopt(
        self: &Arc<Self>,
        adoption: agents_contract::Adoption,
        events: Arc<dyn SessionHost>,
        log: Option<&Path>,
        copies: Copies,
    ) -> Result<()> {
        if !adoption.state["initialized"].is_object() {
            bail!(
                "Kept ACP agent {} has no saved initialization result",
                adoption.keep_id
            );
        }
        let definition: Definition = serde_json::from_value(adoption.state["definition"].clone())?;
        let cwd: std::path::PathBuf = serde_json::from_value(adoption.state["cwd"].clone())?;
        let owner = keep::Owner::Agent {
            harness: definition.id.clone(),
            session_id: adoption.session_id.clone(),
            state: adoption.state,
        }
        .to_value();
        let kept = keep::attach(&adoption.keep_id).await?;
        let offset = adoption.resume_at.unwrap_or_else(|| kept.handle().start());
        let client = connect(
            &definition,
            &cwd,
            &adoption.session_id,
            Some(events),
            Attached {
                kept,
                owner,
                resume_at: Some(offset),
                stderr: StderrLog::at(stderr_path(&adoption.session_id, log), false),
            },
            copies,
        )
        .await?;
        for (keep_id, command_id, state) in adoption.commands {
            client.delegated.adopt(&keep_id, command_id, state).await?;
        }
        self.clients.lock().unwrap().insert(
            adoption.session_id,
            Arc::new(tokio::sync::Mutex::new(Some(client.clone()))),
        );
        if adoption.resume_at.is_none() {
            client.wire.advance();
        }
        self.start_reaper();
        Ok(())
    }

    pub async fn connected(&self, session_id: &str) -> Result<Arc<Client>> {
        let slot = self
            .clients
            .lock()
            .unwrap()
            .get(session_id)
            .cloned()
            .ok_or_else(|| anyhow!("The ACP connection has ended"))?;
        let client = slot
            .lock()
            .await
            .as_ref()
            .cloned()
            .filter(|client| client.closed.borrow().is_none())
            .ok_or_else(|| anyhow!("The ACP connection has ended"))?;
        Ok(client)
    }

    async fn background_client(&self, session_id: &str) -> Result<Arc<Client>> {
        let client = self.connected(session_id).await?;
        if client.is_closed() || !super::native::supports_background(&client.launch) {
            bail!("This ACP agent does not expose managed background tasks");
        }
        Ok(client)
    }

    pub async fn answer(&self, session_id: &str, id: &str, selected: &str) -> Result<()> {
        self.connected(session_id).await?.answer(id, selected)
    }

    pub async fn stop(&self, session_id: &str) {
        let _ = self.stop_and_settle_steers(session_id, &[]).await;
    }

    pub async fn stop_and_settle_steers(
        &self,
        session_id: &str,
        steers: &[String],
    ) -> InterruptOutcome {
        let mut outcome = InterruptOutcome::default();
        let slot = self.clients.lock().unwrap().get(session_id).cloned();
        if let Some(slot) = slot {
            let mut saved = slot.lock().await;
            if let Some(client) = saved.take() {
                if !steers.is_empty() {
                    client.wire.fence_steers().await;
                    for id in steers {
                        match client.wire.settle_steer_state(id) {
                            (Some(true), _) => outcome.read.push(id.clone()),
                            (None, true) => outcome.unknown.push(id.clone()),
                            (Some(false), _) | (None, false) => {}
                        }
                    }
                    if !outcome.unknown.is_empty() {
                        outcome.unknown_reason =
                            Some("the turn was stopped before the agent answered".into());
                    }
                }
                client.shutdown().await;
            }
        }
        self.prune_slots();
        outcome
    }

    fn prune_slots(&self) {
        self.clients.lock().unwrap().retain(|_, slot| {
            Arc::strong_count(slot) > 1
                || slot.try_lock().map_or(true, |saved| {
                    saved
                        .as_ref()
                        .is_some_and(|client| client.closed.has_changed().is_ok())
                })
        });
    }

    pub async fn shutdown(&self) {
        let slots = std::mem::take(&mut *self.clients.lock().unwrap());
        for slot in slots.into_values() {
            if let Some(client) = slot.lock().await.take() {
                client.shutdown().await;
            }
        }
        stop_one_shots().await;
    }

    fn start_reaper(self: &Arc<Self>) {
        if self
            .reaper_started
            .swap(true, std::sync::atomic::Ordering::AcqRel)
        {
            return;
        }
        agents_shared::lifecycle::spawn_reaper(self, None, Self::reap_idle_at);
    }

    async fn reap_idle_at(
        self: Arc<Self>,
        now: Instant,
        policy: agents_shared::lifecycle::IdlePolicy,
    ) {
        self.prune_slots();
        let slots: Vec<_> = self.clients.lock().unwrap().values().cloned().collect();
        let mut idle = Vec::new();
        for slot in slots {
            if let Ok(saved) = slot.try_lock() {
                if let Some(client) = saved.as_ref() {
                    let since = *client.idle_since.lock().unwrap();
                    if let Some(since) = since.filter(|_| !client.running_a_command()) {
                        idle.push((slot.clone(), now.saturating_duration_since(since)));
                    }
                }
            }
        }
        let picked = agents_shared::lifecycle::pick_idle(
            policy,
            &idle.iter().map(|(_, age)| *age).collect::<Vec<_>>(),
        );
        for (index, (slot, _)) in idle.into_iter().enumerate() {
            if !picked.iter().any(|(picked, _)| *picked == index) {
                continue;
            }
            if let Ok(mut saved) = slot.try_lock() {
                let idle = saved.as_ref().is_some_and(|client| {
                    client.idle_since.lock().unwrap().is_some()
                        && !client.awaiting_permission()
                        && !client.running_a_command()
                });
                if idle {
                    if let Some(client) = saved.take() {
                        client.end(Stop::Shutdown(true)).await;
                    }
                }
            }
        }
    }
}

#[async_trait]
impl Background for Host {
    async fn held_reply(&self, _session_id: &str) -> Option<Arc<dyn HeldReply>> {
        None
    }

    async fn tasks(&self) -> Vec<BackgroundTasks> {
        let clients: Vec<_> = self
            .clients
            .lock()
            .unwrap()
            .iter()
            .map(|(id, slot)| (id.clone(), slot.clone()))
            .collect();
        let mut tasks = Vec::new();
        for (session_id, slot) in clients {
            let client = slot.try_lock().ok().and_then(|saved| saved.clone());
            let Some(client) = client else {
                continue;
            };
            if client.is_closed() || !super::native::supports_background(&client.launch) {
                continue;
            }
            let commands = client.background_tasks();
            if commands.is_empty() {
                continue;
            }
            let since = commands
                .iter()
                .map(|(_, _, started)| *started)
                .min()
                .unwrap_or_default();
            tasks.push(BackgroundTasks {
                session_id,
                tasks: commands
                    .into_iter()
                    .map(|(id, description, _)| {
                        let name = if description.is_empty() {
                            "Running ACP terminal".to_owned()
                        } else {
                            description
                        };
                        (id, name)
                    })
                    .collect(),
                since,
            });
        }
        tasks
    }

    async fn task_status(&self, session_id: &str, task_id: &str) -> Result<TaskStatus> {
        let client = self.background_client(session_id).await?;
        Ok(TaskStatus {
            owner: client.wire.keeper.id().to_owned(),
            running: client.task_status(task_id) == Some(true),
        })
    }

    async fn output(&self, session_id: &str, task_id: &str) -> Result<Option<String>> {
        let client = self.background_client(session_id).await?;
        if client.task_status(task_id) != Some(true) {
            return Ok(None);
        }
        Ok(client.task_output(task_id))
    }

    async fn stop(&self, session_id: &str, task_id: &str) -> Result<bool> {
        self.background_client(session_id)
            .await?
            .stop_task(task_id)
            .await
    }

    async fn interrupt(&self, session_id: &str) -> bool {
        match self.background_client(session_id).await {
            Ok(client) => client.interrupt_background().await,
            Err(_) => false,
        }
    }
}
