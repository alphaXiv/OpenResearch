use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Instant;

pub use super::client::{Client, Stop};
use super::launch::{connect, spawn, stderr_path, Attached, StderrLog};
use super::one_shot::stop_one_shots;
pub use super::session::Event;
use crate::process::native::Definition;
use agents_contract::{InterruptOutcome, SessionHost, SessionRef};
use agents_shared::accounts::installs::Copies;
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
            let Ok(saved) = slot.try_lock() else { continue };
            let Some(client) = saved.as_ref() else {
                continue;
            };
            let Some(since) = *client.idle_since.lock().unwrap() else {
                continue;
            };
            if policy.max_idle.is_some()
                || now.saturating_duration_since(since) >= policy.idle_timeout
            {
                idle.push((slot.clone(), client.clone(), since));
            }
        }
        if idle.is_empty() {
            return;
        }
        let idle = match tokio::task::spawn_blocking(move || {
            let scan = system::process::CommandScan::default();
            idle.retain(|(_, client, _)| !client.running_in(&scan));
            idle
        })
        .await
        {
            Ok(idle) => idle,
            Err(error) => {
                eprintln!("orx up: ACP idle scan failed: {error}");
                return;
            }
        };
        let ages = idle
            .iter()
            .map(|(_, _, since)| now.saturating_duration_since(*since))
            .collect::<Vec<_>>();
        use futures::StreamExt;
        futures::stream::iter(agents_shared::lifecycle::pick_idle(policy, &ages))
            .filter_map(|(index, _)| {
                let (slot, client, since) = idle[index].clone();
                async move {
                    if *client.idle_since.lock().unwrap() != Some(since)
                        || client.awaiting_permission()
                    {
                        return None;
                    }
                    match client.inspect_command().await {
                        Ok(false) => {}
                        Ok(true) => return None,
                        Err(error) => {
                            eprintln!("orx up: {error}");
                            return None;
                        }
                    }
                    let mut saved = slot.try_lock_owned().ok()?;
                    if saved
                        .as_ref()
                        .is_some_and(|current| Arc::ptr_eq(current, &client))
                        && *client.idle_since.lock().unwrap() == Some(since)
                        && !client.awaiting_permission()
                        && !client.delegated.running_a_terminal()
                    {
                        saved.take();
                        Some((saved, client))
                    } else {
                        None
                    }
                }
            })
            .for_each_concurrent(4, |(saved, client)| async move {
                client.end(Stop::Idle).await;
                drop(saved);
            })
            .await;
    }
}
