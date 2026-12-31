use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::broadcast;

use crate::db::StoredChatMessage;
use crate::db::TurnsDb;
use crate::slot::{ActiveTurn, Reservation, TurnState};
use crate::{sink, stored_to_wire, TurnEvent, Turns};
use agents::transcript::{ContextUsage, WireMessage, WirePart};
use store::{Store, StoredChatSession};
use system::error::{anyhow, Result};
use system::now_ms;

pub const COMPACTED_TOOL: &str = "compacted";

pub(crate) fn fail_running_compaction(parts: &mut [WirePart]) {
    for part in parts {
        if part.tool.as_deref() != Some(COMPACTED_TOOL) {
            continue;
        }
        if let Some(state) = part.state.as_mut() {
            if state.status == "running" {
                state.status = "error".into();
            }
        }
    }
}

fn native_compaction_timeout(
    timeouts: &system::settings::CompactionSettingsValues,
    harness: &agents::Harness,
) -> Duration {
    let seconds = match harness {
        agents::Harness::OpenCode => timeouts.opencode,
        agents::Harness::Codex => timeouts.codex,
        agents::Harness::ClaudeCode => timeouts.claude_code,
        agents::Harness::Antigravity => timeouts.antigravity,
        _ => timeouts.fallback,
    };
    Duration::from_secs(seconds)
}

pub const COMPACT_SYSTEM_PROMPT: &str = "Summarize this research chat for a fresh session. \
Preserve what the user cares about and why, including changes of direction. Distinguish their requests and limits from the agent's hypotheses. \
Keep decisions and their evidence, including negative results, work in flight and open questions. \
Retain the paths, commands, IDs and numbers needed to continue. Write the summary only.";

pub const DIRECTOR_COMPACT_SYSTEM_PROMPT: &str = "You are compacting a research planning chat because a multi-agent Research Swarm just launched and this chat is restarting as the swarm's autonomous Director in a fresh session. \
Summarize the planning conversation for the incoming Director: the research goal, primary metric, baseline commit and measured numbers, evaluation/guardrail commands, ruled-out dead ends, compute and roster constraints, and any user preferences or hard constraints. \
Keep exact commit SHAs, run IDs, file paths, thresholds, and numbers. Write the handoff summary only.";

pub enum Compact<'a> {
    Chat,
    Director {
        swarm_id: &'a str,
        title: &'a str,
        goal: &'a str,
    },
}

struct DirectorCompactionOptions {
    swarm_title: String,
    swarm_goal: String,
    fallback_timeout: Duration,
}

impl Turns {
    pub async fn compact(
        self: &Arc<Self>,
        session_id: &str,
        how: Compact<'_>,
    ) -> Result<Option<WireMessage>> {
        match how {
            Compact::Chat => self.compact_session(session_id).await.map(Some),
            Compact::Director {
                swarm_id,
                title,
                goal,
            } => {
                if let Err(err) = self
                    .compact_for_director(swarm_id, session_id, title, goal)
                    .await
                {
                    self.report_director_compaction_error(session_id, &err);
                }
                Ok(None)
            }
        }
    }

    async fn compact_session(self: &Arc<Self>, session_id: &str) -> Result<WireMessage> {
        let Some(guard) = Reservation::claim(self, session_id, None).await else {
            return Err(anyhow!("session is busy — interrupt it first"));
        };
        let session = {
            let store = Store::open()?;
            self.owners
                .chats
                .get_chat_session(&store, session_id)?
                .ok_or_else(|| anyhow!("chat session is gone"))?
        };
        let harness = sink::session_harness(self.owners.chats, &session.harness, session_id)
            .ok_or_else(|| agents::unknown_agent(&session.harness))?;
        if !harness.spec().caps.compaction {
            return Err(anyhow!(
                "Compaction is not supported by {}",
                harness.spec().name
            ));
        }
        harness
            .compact_ready(
                session_id,
                session.model.as_deref(),
                session.native_session_id.as_deref(),
            )
            .await?;
        let snapshot = self.observer().transcript(crate::Transcript::Recovery {
            session_id,
            current_turn_id: "",
        })?;
        if snapshot.trim().is_empty() {
            return Err(anyhow!("this chat has nothing to compact yet"));
        }
        let (marker, delegator) = {
            let store = Store::open()?;
            let marker =
                self.publish_compaction_marker(&store, session_id, None, "running", None, false)?;
            (marker, self.delegator(&store, session_id))
        };

        let host = self.clone();
        let owned_session = session_id.to_string();
        let owned_marker = marker.clone();
        let mut turns = self.slots.lock().await;
        let handle = tokio::spawn(async move {
            host.run_compaction(owned_session, session, snapshot, owned_marker)
                .await;
        });
        turns.insert(
            session_id.to_string(),
            TurnState::Active(ActiveTurn {
                handle,
                stop: None,
                message_id: marker.id.clone(),
                turn_id: format!("compact_{}", marker.id),
            }),
        );
        self.emit_busy(session_id, true, delegator);
        drop(turns);
        guard.defuse();
        Ok(marker)
    }

    async fn compact_for_director(
        self: &Arc<Self>,
        swarm_id: &str,
        session_id: &str,
        swarm_title: &str,
        swarm_goal: &str,
    ) -> Result<bool> {
        let Some(guard) = Reservation::claim(self, session_id, None).await else {
            self.defer_director_compaction(
                swarm_id.to_string(),
                session_id.to_string(),
                swarm_title.to_string(),
                swarm_goal.to_string(),
            );
            return Ok(false);
        };
        self.compact_for_director_with_guard(guard, session_id, swarm_title, swarm_goal)
            .await
    }

    pub(crate) fn defer_director_compaction(
        self: &Arc<Self>,
        swarm_id: String,
        session_id: String,
        swarm_title: String,
        swarm_goal: String,
    ) {
        let host = self.clone();
        let mut events = self.subscribe();
        tokio::spawn(async move {
            loop {
                if !host.is_busy(&session_id).await {
                    let still_attached = match Store::open() {
                        Ok(store) => match host.owners.chats.swarm_status(&store, &swarm_id) {
                            Ok(Some((status, companion_session_id))) => {
                                status == "running"
                                    && companion_session_id.as_deref() == Some(session_id.as_str())
                            }
                            Ok(None) => false,
                            Err(error) => {
                                eprintln!(
                                    "orx swarm: could not check swarm {swarm_id} before deferred director compaction: {error:#}"
                                );
                                false
                            }
                        },
                        Err(error) => {
                            eprintln!(
                                "orx swarm: could not open store for deferred director compaction on {session_id}: {error:#}"
                            );
                            false
                        }
                    };
                    if !still_attached {
                        return;
                    }
                    if let Some(guard) = Reservation::claim(&host, &session_id, None).await {
                        if let Err(error) = host
                            .compact_for_director_with_guard(
                                guard,
                                &session_id,
                                &swarm_title,
                                &swarm_goal,
                            )
                            .await
                        {
                            host.report_director_compaction_error(&session_id, &error);
                        }
                        return;
                    }
                }
                match events.recv().await {
                    Ok(TurnEvent::ChatBusy {
                        session_id: ended,
                        busy: false,
                    }) if ended == session_id => {}
                    Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => return,
                }
            }
        });
    }

    pub(crate) fn report_director_compaction_error(&self, session_id: &str, error: &anyhow::Error) {
        eprintln!("orx swarm: director compaction failed for {session_id}: {error:#}");
        match Store::open() {
            Ok(store) => {
                if let Err(pub_err) = self.publish_compaction_marker(
                    &store,
                    session_id,
                    None,
                    "error",
                    Some(format!("Could not prepare Director session: {error}")),
                    false,
                ) {
                    eprintln!(
                        "orx swarm: could not publish director compaction error for {session_id}: {pub_err:#}"
                    );
                }
            }
            Err(store_err) => {
                eprintln!(
                    "orx swarm: could not open store to publish director compaction error for {session_id}: {store_err:#}"
                );
            }
        }
    }

    async fn compact_for_director_with_guard(
        self: &Arc<Self>,
        guard: Reservation,
        session_id: &str,
        swarm_title: &str,
        swarm_goal: &str,
    ) -> Result<bool> {
        let fallback_timeout = {
            let settings = system::settings::read()?;
            Duration::from_secs(settings.compaction_timeouts()?.fallback)
        };
        let session = {
            let store = Store::open()?;
            match self.owners.chats.get_chat_session(&store, session_id)? {
                Some(session) => session,
                None => return Ok(false),
            }
        };
        let snapshot = self.observer().transcript(crate::Transcript::Recovery {
            session_id,
            current_turn_id: "",
        })?;
        let has_history = !snapshot.trim().is_empty();
        if !has_history && session.native_session_id.is_none() {
            return Ok(false);
        }

        agents::end_session(session_id, agents::contract::EndReason::Ended).await;
        {
            let store = Store::open()?;
            TurnsDb(&store).set_chat_session_native_id(self.owners, session_id, None)?;
            TurnsDb(&store).clear_chat_session_context_usage(session_id)?;
        }
        self.emit(TurnEvent::ChatUsage {
            session_id: session_id.to_string(),
            usage: None,
        });

        if !has_history {
            return Ok(true);
        }

        let (marker, delegator) = {
            let store = Store::open()?;
            let marker =
                self.publish_compaction_marker(&store, session_id, None, "running", None, false)?;
            (marker, self.delegator(&store, session_id))
        };

        let host = self.clone();
        let owned_session = session_id.to_string();
        let owned_marker = marker.clone();
        let title = swarm_title.to_string();
        let goal = swarm_goal.to_string();
        let mut turns = self.slots.lock().await;
        let handle = tokio::spawn(async move {
            host.run_director_compaction(
                owned_session,
                session,
                snapshot,
                owned_marker,
                DirectorCompactionOptions {
                    swarm_title: title,
                    swarm_goal: goal,
                    fallback_timeout,
                },
            )
            .await;
        });
        turns.insert(
            session_id.to_string(),
            TurnState::Active(ActiveTurn {
                handle,
                stop: None,
                message_id: marker.id.clone(),
                turn_id: format!("compact_{}", marker.id),
            }),
        );
        self.emit_busy(session_id, true, delegator);
        drop(turns);
        guard.defuse();
        Ok(true)
    }

    async fn run_director_compaction(
        self: Arc<Self>,
        session_id: String,
        session: StoredChatSession,
        snapshot: String,
        marker: WireMessage,
        options: DirectorCompactionOptions,
    ) {
        let DirectorCompactionOptions {
            swarm_title,
            swarm_goal,
            fallback_timeout,
        } = options;
        let summary = self
            .director_compaction_summary(
                &session,
                &snapshot,
                &swarm_title,
                &swarm_goal,
                fallback_timeout,
            )
            .await;
        if self.owns_compaction(&session_id, &marker.id).await {
            match Store::open() {
                Ok(store) => {
                    let settled = self
                        .apply_compaction(&store, &session_id, Some(summary))
                        .and_then(|()| self.observer().compacted(&store, &session_id))
                        .err();
                    if let Some(error) = &settled {
                        eprintln!(
                            "orx swarm: saving director compaction for {session_id}: {error:#}"
                        );
                    }
                    let reseeded = settled.is_none();
                    let (status, detail) = match settled {
                        Some(error) => ("error", Some(error.to_string())),
                        None => ("completed", None),
                    };
                    if self.owns_compaction(&session_id, &marker.id).await {
                        if let Err(error) = self.publish_compaction_marker(
                            &store,
                            &session_id,
                            Some(&marker),
                            status,
                            detail,
                            reseeded,
                        ) {
                            eprintln!(
                                "orx swarm: recording director compaction for {session_id}: {error:#}"
                            );
                        }
                    }
                }
                Err(error) => {
                    eprintln!(
                        "orx swarm: could not open store to finish director compaction for {session_id}: {error:#}"
                    );
                }
            }
        }
        self.finish_turn(&session_id, Some(&marker.id), true).await;
        self.observer()
            .notify(crate::Notice::DrainQueue(&session_id))
            .await;
    }

    async fn director_compaction_summary(
        &self,
        session: &StoredChatSession,
        snapshot: &str,
        swarm_title: &str,
        swarm_goal: &str,
        timeout: Duration,
    ) -> String {
        let summarized = match sink::session_harness(
            self.owners.chats,
            &session.harness,
            &session.id,
        ) {
            Some(harness)
                if !(harness.spec().caps.requires_model
                    && session
                        .model
                        .as_deref()
                        .is_none_or(|model| model.trim().is_empty())) =>
            {
                let prompt = format!(
                    "Swarm title: {swarm_title}\nSwarm goal: {swarm_goal}\n\n<orx-transcript>\n{snapshot}\n</orx-transcript>"
                );
                agents::one_shot(
                    harness.as_ref(),
                    agents::OneShot {
                        profile: session.profile_id.as_deref(),
                        system: DIRECTOR_COMPACT_SYSTEM_PROMPT,
                        prompt: &prompt,
                        quality: agents::OneShotQuality::Standard,
                        model: session.model.as_deref(),
                        timeout,
                    },
                )
                .await
                .ok()
                .map(|text| text.trim().to_string())
                .filter(|text| !text.is_empty())
            }
            _ => None,
        };
        let body = summarized.unwrap_or_else(|| snapshot.trim().to_string());
        format!(
            "<orx-compacted-context>\nThis planning chat was compacted and restarted as a fresh Director session for swarm \"{swarm_title}\". Your Director playbook and `orx-swarm-director` rules are active in your system instructions. Use this planning handoff as prior context; do not repeat completed pre-launch steps.\n\n{body}\n</orx-compacted-context>"
        )
    }

    async fn run_compaction(
        self: Arc<Self>,
        session_id: String,
        session: StoredChatSession,
        snapshot: String,
        marker: WireMessage,
    ) {
        let outcome = self
            .compaction_outcome(&session_id, &session, &snapshot)
            .await;
        if self.owns_compaction(&session_id, &marker.id).await {
            if let Ok(store) = Store::open() {
                let (reseeded, settled) = match outcome {
                    Ok(reseed) => {
                        let was_reseeded = reseed.is_some();
                        let err = self
                            .apply_compaction(&store, &session_id, reseed)
                            .and_then(|()| self.observer().compacted(&store, &session_id))
                            .err();
                        (was_reseeded && err.is_none(), err)
                    }
                    Err(error) => (false, Some(error)),
                };
                let (status, detail) = match &settled {
                    Some(error) => ("error", Some(error.to_string())),
                    None => ("completed", None),
                };
                if self.owns_compaction(&session_id, &marker.id).await {
                    let _ = self.publish_compaction_marker(
                        &store,
                        &session_id,
                        Some(&marker),
                        status,
                        detail,
                        reseeded,
                    );
                }
            }
        }
        self.finish_turn(&session_id, Some(&marker.id), true).await;
        self.observer()
            .notify(crate::Notice::DrainQueue(&session_id))
            .await;
    }

    async fn compaction_outcome(
        self: &Arc<Self>,
        session_id: &str,
        session: &StoredChatSession,
        snapshot: &str,
    ) -> Result<Option<String>> {
        let harness = sink::session_harness(self.owners.chats, &session.harness, session_id)
            .ok_or_else(|| agents::unknown_agent(&session.harness))?;
        if let Some(profile) = &session.profile_id {
            agents::profiles::home(profile, &session.harness)?;
        }
        let timeouts = system::settings::read()?.compaction_timeouts()?;
        let native_timeout = native_compaction_timeout(&timeouts, &session.harness);
        let fallback_timeout = Duration::from_secs(timeouts.fallback);
        let ctx = CompactCtx {
            profile: session.profile_id.clone(),
            host: self.clone(),
            session_id: session_id.to_string(),
            native_timeout,
            fallback_timeout,
            native_session_id: session
                .native_session_id
                .clone()
                .filter(|_| session.native_fork_at.is_none()),
            model: session.model.clone(),
            project: ::projects::get_local_project(&Store::open()?, &session.project_id)?
                .ok_or_else(|| anyhow!("project is gone"))?,
            permission_mode: session.permission_mode.as_deref().and_then(|mode| {
                agents::harness_options(&session.harness)
                    .and_then(|options| options.permission_mode(mode))
            }),
            plan_mode: session.plan_mode,
            service_tier: session.service_tier.clone(),
            reasoning_level: session.reasoning_level.clone(),
        };
        match sink::compact(harness.as_ref(), &ctx, &session.harness).await? {
            agents::CompactOutcome::Native => Ok(None),
            agents::CompactOutcome::Fallback => Ok(Some(
                self.compaction_summary(session, harness.as_ref(), snapshot, ctx.fallback_timeout)
                    .await?,
            )),
        }
    }

    pub(crate) fn apply_compaction(
        &self,
        store: &Store,
        session_id: &str,
        reseed: Option<String>,
    ) -> Result<()> {
        if let Some(summary) = reseed {
            TurnsDb(store).set_chat_session_bootstrap_context(session_id, Some(&summary))?;
            TurnsDb(store).set_chat_session_native_id(self.owners, session_id, None)?;
        }
        TurnsDb(store).clear_chat_session_context_usage(session_id)?;
        self.emit(TurnEvent::ChatUsage {
            session_id: session_id.to_string(),
            usage: None,
        });
        Ok(())
    }

    pub(crate) fn plan_resume_compaction(
        &self,
        store: &Store,
        session_id: &str,
        flag_wake: bool,
    ) -> Option<ResumeCompaction> {
        let session = self
            .owners
            .chats
            .get_chat_session(store, session_id)
            .ok()??;
        if session.archived {
            return None;
        }
        let usage = session
            .context_usage_json
            .as_ref()
            .and_then(|json| ContextUsage::deserialize(json).ok())?;
        let crowded = flag_wake
            && usage
                .context_window
                .filter(|window| *window > 0)
                .is_some_and(|window| {
                    usage.used_tokens as f64 >= WAKE_COMPACT_SHARE * window as f64
                });
        let cold = usage.used_tokens >= COLD_COMPACT_MIN_TOKENS
            && usage
                .cache_warmed_at
                .zip(usage.cache_ttl_secs)
                .is_some_and(|(at, ttl)| at + ttl as i64 * 1000 <= now_ms());
        if !crowded && !cold {
            return None;
        }
        let supported = sink::session_harness(self.owners.chats, &session.harness, session_id)
            .is_some_and(|harness| harness.spec().caps.compaction);
        let snapshot = self
            .observer()
            .transcript(crate::Transcript::Recovery {
                session_id,
                current_turn_id: "",
            })
            .unwrap_or_default();
        if !supported || snapshot.trim().is_empty() {
            return None;
        }
        Some(ResumeCompaction {
            session_id: session_id.to_string(),
            session,
            snapshot,
        })
    }

    pub(crate) async fn spawn_resume_compaction<F, Fut>(
        self: &Arc<Self>,
        plan: ResumeCompaction,
        guard: Reservation,
        resume: F,
    ) -> std::result::Result<(), Reservation>
    where
        F: FnOnce(Reservation) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let (marker, delegator) = {
            let Ok(store) = Store::open() else {
                return Err(guard);
            };
            let Ok(marker) = self.publish_compaction_marker(
                &store,
                &plan.session_id,
                None,
                "running",
                None,
                false,
            ) else {
                return Err(guard);
            };
            (marker, self.delegator(&store, &plan.session_id))
        };
        let mut turns = self.slots.lock().await;
        if !matches!(
            turns.get(&plan.session_id),
            Some(TurnState::Reserved { .. })
        ) {
            drop(turns);
            if let Ok(store) = Store::open() {
                let _ = self.publish_compaction_marker(
                    &store,
                    &plan.session_id,
                    Some(&marker),
                    "error",
                    Some("Compaction stopped".into()),
                    false,
                );
            }
            guard.defuse();
            return Ok(());
        }
        let host = self.clone();
        let session_id = plan.session_id.clone();
        let owned_marker = marker.clone();
        let handle = tokio::spawn(async move {
            let outcome = host
                .compaction_outcome(&session_id, &plan.session, &plan.snapshot)
                .await;
            if !host.owns_compaction(&session_id, &owned_marker.id).await {
                return;
            }
            if let Ok(store) = Store::open() {
                let (reseeded, settled) = match outcome {
                    Ok(reseed) => {
                        let was_reseeded = reseed.is_some();
                        let err = host.apply_compaction(&store, &session_id, reseed).err();
                        (was_reseeded && err.is_none(), err)
                    }
                    Err(error) => (false, Some(error)),
                };
                if let Some(error) = &settled {
                    eprintln!("orx up: compacting chat {session_id} before resuming it: {error:#}");
                }
                let (status, detail) = match settled {
                    Some(error) => ("error", Some(error.to_string())),
                    None => ("completed", None),
                };
                if host.owns_compaction(&session_id, &owned_marker.id).await {
                    if let Err(error) = host.publish_compaction_marker(
                        &store,
                        &session_id,
                        Some(&owned_marker),
                        status,
                        detail,
                        reseeded,
                    ) {
                        eprintln!("orx up: recording chat {session_id}'s compaction: {error:#}");
                    }
                }
            }
            let guard = {
                let mut turns = host.slots.lock().await;
                if !matches!(
                    turns.get(&session_id),
                    Some(TurnState::Active(active)) if active.message_id == owned_marker.id
                ) {
                    return;
                }
                turns.insert(session_id.clone(), TurnState::Reserved { turn_id: None });
                Reservation::adopt(&host, &session_id)
            };
            resume(guard).await;
        });
        turns.insert(
            plan.session_id.clone(),
            TurnState::Active(ActiveTurn {
                handle,
                stop: None,
                message_id: marker.id.clone(),
                turn_id: format!("compact_{}", marker.id),
            }),
        );
        self.emit_busy(&plan.session_id, true, delegator);
        drop(turns);
        guard.defuse();
        Ok(())
    }

    async fn owns_compaction(&self, session_id: &str, message_id: &str) -> bool {
        matches!(
            self.slots.lock().await.get(session_id),
            Some(TurnState::Active(active)) if active.message_id == message_id
        )
    }

    async fn compaction_summary(
        &self,
        session: &StoredChatSession,
        harness: &dyn agents::contract::Driver,
        snapshot: &str,
        timeout: Duration,
    ) -> Result<String> {
        if harness.spec().caps.requires_model
            && session
                .model
                .as_deref()
                .is_none_or(|model| model.trim().is_empty())
        {
            return Err(anyhow!(
                "Select an {} model before compacting this chat",
                harness.spec().name
            ));
        }
        let prompt = format!("<orx-transcript>\n{snapshot}\n</orx-transcript>");
        let summary = agents::one_shot(
            harness,
            agents::OneShot {
                profile: session.profile_id.as_deref(),
                system: COMPACT_SYSTEM_PROMPT,
                prompt: &prompt,
                quality: agents::OneShotQuality::Standard,
                model: session.model.as_deref(),
                timeout,
            },
        )
        .await
        .ok()
        .filter(|summary| !summary.trim().is_empty())
        .ok_or_else(|| anyhow!("{} could not summarize this chat", session.harness))?;
        Ok(format!(
            "<orx-compacted-context>\nThis chat was compacted. Use this summary of the conversation so far as prior context; do not repeat completed tool actions.\n\n{}\n</orx-compacted-context>",
            summary.trim()
        ))
    }

    fn publish_compaction_marker(
        &self,
        store: &Store,
        session_id: &str,
        previous: Option<&WireMessage>,
        status: &str,
        error: Option<String>,
        reseeded: bool,
    ) -> Result<WireMessage> {
        self.write_messages(store, |messages| {
            let mut message = match previous {
                Some(previous) => {
                    let stored = Turns::message(store, &previous.id)?
                        .ok_or_else(|| anyhow!("compaction message {} is gone", previous.id))?;
                    stored_to_wire(&stored)
                }
                None => WireMessage {
                    id: format!("msg_{}", uuid::Uuid::new_v4()),
                    role: "assistant".into(),
                    parts: Vec::new(),
                    created_at: now_ms(),
                    completed_at: None,
                    parent_id: None,
                },
            };
            let mut part = WirePart::tool(COMPACTED_TOOL, COMPACTED_TOOL, status, error);
            if reseeded && status == "completed" {
                if let Some(state) = part.state.as_mut() {
                    state.input = Some(json!({ "reseeded": true }));
                }
            }
            agents::transcript::upsert_preserving_children(&mut message.parts, part);
            message.completed_at = (status != "running").then(now_ms);
            messages.save(session_id, message)
        })
    }
}

pub struct ResumeCompaction {
    session_id: String,
    session: StoredChatSession,
    snapshot: String,
}

pub fn is_reseeded_compaction(message: &StoredChatMessage) -> bool {
    stored_to_wire(message).parts.iter().any(|part| {
        part.tool.as_deref() == Some(COMPACTED_TOOL)
            && part.state.as_ref().is_some_and(|state| {
                state.status == "completed"
                    && state
                        .input
                        .as_ref()
                        .and_then(|input| input.get("reseeded"))
                        .and_then(Value::as_bool)
                        == Some(true)
            })
    })
}

const WAKE_COMPACT_SHARE: f64 = 0.70;
const COLD_COMPACT_MIN_TOKENS: u64 = 200_000;

pub(crate) struct CompactCtx {
    pub profile: Option<String>,
    pub host: Arc<Turns>,
    pub session_id: String,
    pub native_timeout: Duration,
    pub fallback_timeout: Duration,
    pub native_session_id: Option<String>,
    pub model: Option<String>,
    pub project: store::LocalProject,
    pub permission_mode: Option<agents::PermissionMode>,
    pub plan_mode: bool,
    pub service_tier: Option<String>,
    pub reasoning_level: Option<String>,
}
