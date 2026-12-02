use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use super::wire::{message_json, ContextUsage, WireMessage, WirePart};
use super::{ActiveTurn, ChatHost, TurnGuard, TurnState};
use crate::error::{anyhow, Result};
use crate::store::{now_ms, Store, StoredChatMessage, StoredChatSession};

pub(super) const COMPACTED_TOOL: &str = "compacted";

pub(super) fn fail_running_compaction(parts: &mut [WirePart]) {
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

const COMPACT_SUMMARY_TIMEOUT: Duration = Duration::from_secs(180);

pub(in crate::local) const COMPACT_SYSTEM_PROMPT: &str = "You are compacting a coding chat so it can continue in a fresh session. \
Summarize the transcript below: what the user is trying to do, the decisions taken and why, the files and commands that matter, \
what is done, and what is still open. Keep specifics — paths, ids, names, numbers. Write the summary only.";

pub(super) struct ResumeCompaction {
    session_id: String,
    session: StoredChatSession,
    snapshot: String,
}

const WAKE_COMPACT_SHARE: f64 = 0.70;
const COLD_COMPACT_MIN_TOKENS: u64 = 200_000;

impl ChatHost {
    pub async fn compact_session(self: &Arc<Self>, session_id: &str) -> Result<WireMessage> {
        let Some(guard) = TurnGuard::claim(self, session_id, None).await else {
            return Err(anyhow!("session is busy — interrupt it first"));
        };
        let session = {
            let store = Store::open()?;
            store
                .get_chat_session(session_id)?
                .ok_or_else(|| anyhow!("chat session is gone"))?
        };
        let harness = crate::local::harness::session_harness(&session.harness, session_id)
            .ok_or_else(|| anyhow!("unknown agent `{}`", session.harness))?;
        if !harness.supports_compaction() {
            return Err(anyhow!("Compaction is not supported by {}", harness.name()));
        }
        if session.harness == "opencode"
            && session
                .model
                .as_deref()
                .is_none_or(|model| model.trim().is_empty())
            && (session.native_session_id.is_none()
                || self.opencode.resident_model(session_id).await.is_none())
        {
            return Err(anyhow!(
                "Select an OpenCode model before compacting this chat"
            ));
        }
        let snapshot = crate::local::harness::compaction_snapshot(session_id)?;
        if snapshot.trim().is_empty() {
            return Err(anyhow!("this chat has nothing to compact yet"));
        }
        let (marker, delegator) = {
            let store = Store::open()?;
            let marker =
                self.publish_compaction_marker(&store, session_id, None, "running", None)?;
            (marker, Self::delegator(&store, session_id))
        };

        let host = self.clone();
        let owned_session = session_id.to_string();
        let owned_marker = marker.clone();
        let mut turns = self.turns.lock().await;
        let handle = tokio::spawn(async move {
            host.run_compaction(owned_session, session, snapshot, owned_marker)
                .await;
        });
        turns.insert(
            session_id.to_string(),
            TurnState::Active(ActiveTurn {
                handle,
                message_id: marker.id.clone(),
                turn_id: format!("compact_{}", marker.id),
            }),
        );
        self.emit_busy(session_id, true, delegator);
        drop(turns);
        guard.defuse();
        Ok(marker)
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
                let settled = match outcome {
                    Ok(reseed) => self
                        .apply_compaction(&store, &session_id, reseed)
                        .and_then(|()| store.set_chat_session_archived(&session_id, false))
                        .err(),
                    Err(error) => Some(error),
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
                    );
                }
            }
        }
        self.finish_turn(&session_id, Some(&marker.id), true).await;
        self.drain_queue(&session_id).await;
    }

    async fn compaction_outcome(
        self: &Arc<Self>,
        session_id: &str,
        session: &StoredChatSession,
        snapshot: &str,
    ) -> Result<Option<String>> {
        let harness = crate::local::harness::session_harness(&session.harness, session_id)
            .ok_or_else(|| anyhow!("unknown agent `{}`", session.harness))?;
        if let Some(profile) = &session.profile_id {
            crate::local::agent_profiles::home(profile, &session.harness)?;
        }
        let ctx = crate::local::harness::CompactCtx {
            profile: session.profile_id.clone(),
            host: self.clone(),
            session_id: session_id.to_string(),
            native_session_id: session
                .native_session_id
                .clone()
                .filter(|_| session.native_fork_at.is_none()),
            model: session.model.clone(),
            project: Store::open()?
                .get_local_project(&session.project_id)?
                .ok_or_else(|| anyhow!("project is gone"))?,
            permission_mode: session.permission_mode.as_deref().and_then(|mode| {
                crate::local::harness::permission_mode_for(&session.harness, mode)
            }),
            plan_mode: session.plan_mode,
            service_tier: session.service_tier.clone(),
            reasoning_level: session.reasoning_level.clone(),
        };
        match harness.compact(&ctx).await? {
            crate::local::harness::CompactOutcome::Native => Ok(None),
            crate::local::harness::CompactOutcome::Fallback => Ok(Some(
                self.compaction_summary(session, harness.as_ref(), snapshot)
                    .await?,
            )),
        }
    }

    fn apply_compaction(
        &self,
        store: &Store,
        session_id: &str,
        reseed: Option<String>,
    ) -> Result<()> {
        if let Some(summary) = reseed {
            store.set_chat_session_bootstrap_context(session_id, Some(&summary))?;
            store.set_chat_session_native_id(session_id, None)?;
        }
        store.clear_chat_session_context_usage(session_id)?;
        self.emit(
            "chat.usage",
            json!({ "sessionId": session_id, "usage": serde_json::Value::Null }),
        );
        Ok(())
    }

    pub(super) fn plan_resume_compaction(
        &self,
        store: &Store,
        session_id: &str,
        flag_wake: bool,
    ) -> Option<ResumeCompaction> {
        let session = store.get_chat_session(session_id).ok()??;
        if session.archived {
            return None;
        }
        let usage = session
            .context_usage_json
            .as_deref()
            .and_then(|json| serde_json::from_str::<ContextUsage>(json).ok())?;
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
        let supported = crate::local::harness::session_harness(&session.harness, session_id)
            .is_some_and(|harness| harness.supports_compaction());
        let snapshot = crate::local::harness::compaction_snapshot(session_id).unwrap_or_default();
        if !supported || snapshot.trim().is_empty() {
            return None;
        }
        Some(ResumeCompaction {
            session_id: session_id.to_string(),
            session,
            snapshot,
        })
    }

    pub(super) async fn spawn_resume_compaction<F, Fut>(
        self: &Arc<Self>,
        plan: ResumeCompaction,
        guard: TurnGuard,
        resume: F,
    ) -> std::result::Result<(), TurnGuard>
    where
        F: FnOnce(Arc<Self>, TurnGuard) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let (marker, delegator) = {
            let Ok(store) = Store::open() else {
                return Err(guard);
            };
            let Ok(marker) =
                self.publish_compaction_marker(&store, &plan.session_id, None, "running", None)
            else {
                return Err(guard);
            };
            (marker, Self::delegator(&store, &plan.session_id))
        };
        let mut turns = self.turns.lock().await;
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
                let settled = match outcome {
                    Ok(reseed) => host.apply_compaction(&store, &session_id, reseed).err(),
                    Err(error) => Some(error),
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
                    ) {
                        eprintln!("orx up: recording chat {session_id}'s compaction: {error:#}");
                    }
                }
            }
            let guard = {
                let mut turns = host.turns.lock().await;
                if !matches!(
                    turns.get(&session_id),
                    Some(TurnState::Active(active)) if active.message_id == owned_marker.id
                ) {
                    return;
                }
                turns.insert(session_id.clone(), TurnState::Reserved { turn_id: None });
                TurnGuard::adopt(&host, &session_id)
            };
            resume(host, guard).await;
        });
        turns.insert(
            plan.session_id.clone(),
            TurnState::Active(ActiveTurn {
                handle,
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
            self.turns.lock().await.get(session_id),
            Some(TurnState::Active(active)) if active.message_id == message_id
        )
    }

    async fn compaction_summary(
        &self,
        session: &StoredChatSession,
        harness: &dyn crate::local::harness::Harness,
        snapshot: &str,
    ) -> Result<String> {
        if harness.id() == "opencode"
            && session
                .model
                .as_deref()
                .is_none_or(|model| model.trim().is_empty())
        {
            return Err(anyhow!(
                "Select an OpenCode model before compacting this chat"
            ));
        }
        let prompt = format!("<orx-transcript>\n{snapshot}\n</orx-transcript>");
        let summary = harness
            .one_shot(crate::local::harness::OneShot {
                profile: session.profile_id.as_deref(),
                system: COMPACT_SYSTEM_PROMPT,
                prompt: &prompt,
                quality: crate::local::harness::OneShotQuality::Standard,
                model: session.model.as_deref(),
                timeout: COMPACT_SUMMARY_TIMEOUT,
            })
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
    ) -> Result<WireMessage> {
        let mut message = match previous {
            Some(previous) => previous.clone(),
            None => WireMessage {
                id: format!("msg_{}", uuid::Uuid::new_v4()),
                role: "assistant".into(),
                parts: Vec::new(),
                created_at: now_ms(),
                completed_at: None,
                parent_id: None,
            },
        };
        message.parts = vec![WirePart::tool(
            COMPACTED_TOOL,
            COMPACTED_TOOL,
            status,
            error,
        )];
        message.completed_at = (status != "running").then(now_ms);
        let stored = StoredChatMessage {
            id: message.id.clone(),
            session_id: session_id.to_string(),
            role: "assistant".into(),
            parts_json: serde_json::to_string(&message.parts)?,
            created_at: message.created_at,
            completed_at: message.completed_at,
            parent_id: message.parent_id.clone(),
            base_native_session_id: None,
            result_native_session_id: None,
            result_native_message_id: None,
            native_harness: None,
        };
        if previous.is_some() {
            store.upsert_chat_message(&stored)?;
        } else {
            message.parent_id = store.upsert_chat_message_on_branch(&stored)?;
        }
        self.emit("chat.message", message_json(&message, session_id));
        Ok(message)
    }
}
