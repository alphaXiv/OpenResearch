use std::sync::Arc;

use crate::settings::stamp_turn_revisions;
use crate::{handoff, session_json_with, ChatHost};
use agents::contract::SessionEvents;
use agents::transcript::SteerMessage;
use store::{LocalProject, Store, StoredChatSession};
use system::error::Result;
use turns::db::StoredChatTurn;
use turns::{QueueQuery, Release, SessionUpdate, SlotHolder, TurnObserver, TurnOverrides, Usage};

#[async_trait::async_trait]
impl TurnObserver for ChatHost {
    async fn slot_passed(self: Arc<Self>, session_id: &str, next: SlotHolder, ended: bool) {
        if !ended {
            self.start_slot_holder(session_id, next).await;
            return;
        }
        let none = matches!(next, SlotHolder::None);
        self.start_slot_holder(session_id, next).await;
        self.spawn_project_name_suggestion(session_id);
        if none
            && self
                .project_moves_waiting
                .load(std::sync::atomic::Ordering::SeqCst)
        {
            let host = self.clone();
            tokio::spawn(async move { host.apply_project_moves().await });
        }
    }

    async fn drain_queue(self: Arc<Self>, session_id: &str) {
        ChatHost::drain_queue(&self, session_id).await;
    }

    async fn leases_lost(self: Arc<Self>) {
        if let Err(error) = self.reconcile_expired_turn_leases().await {
            eprintln!("orx up: could not reconcile chat turns whose lease was lost: {error}");
        }
    }

    fn usage(self: Arc<Self>, account: (&str, Option<&str>), model: Option<&str>, usage: Usage) {
        match usage {
            Usage::Limited { reset_at, since } => {
                self.hold_for_usage_limit(account, model, reset_at, since);
            }
            Usage::Succeeded { started } => {
                self.lift_usage_limit(account, None, Some(started));
                if model.is_some() {
                    self.lift_usage_limit(account, model, Some(started));
                }
            }
        }
    }

    async fn stopped_by_user(self: Arc<Self>, session_id: &str) {
        self.stop_delegates_of_stopped(session_id).await;
    }

    fn reserved(&self, session_id: &str, overrides: &mut TurnOverrides) {
        let mut plan_changes = self.plan_changes.lock().unwrap();
        let mut permission_changes = self.permission_changes.lock().unwrap();
        stamp_turn_revisions(
            overrides,
            session_id,
            &mut plan_changes,
            &mut permission_changes,
        );
    }

    fn queue_state(&self, session_id: &str, query: QueueQuery) -> bool {
        match query {
            QueueQuery::Refresh => self.refresh_persisted_queue(session_id).is_ok(),
            QueueQuery::Drains => ChatHost::drains_queue(self, session_id),
            QueueQuery::Paused => ChatHost::is_paused(self, session_id),
            QueueQuery::Dispatching => self
                .queue_dispatch_in_flight
                .lock()
                .unwrap()
                .contains_key(session_id),
            QueueQuery::SteeringChanged => {
                if self
                    .queued
                    .lock()
                    .unwrap()
                    .get(session_id)
                    .is_some_and(|q| !q.is_empty())
                {
                    self.emit_queued(session_id);
                }
                false
            }
        }
    }

    fn queued_sessions(&self) -> Vec<String> {
        self.queued
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, queue)| !queue.is_empty())
            .map(|(session_id, _)| session_id.clone())
            .collect()
    }

    fn pending_steers(&self, session_id: &str) -> Vec<SteerMessage> {
        self.pending_steers
            .lock()
            .unwrap()
            .get(session_id)
            .cloned()
            .unwrap_or_default()
    }

    fn hold_steers(
        &self,
        session_id: &str,
        steers: Vec<SteerMessage>,
    ) -> Result<Vec<SteerMessage>> {
        ChatHost::hold_steers(self, session_id, steers)
    }

    fn forget_steer(&self, session_id: &str, steer_id: &str) -> bool {
        ChatHost::forget_steer(self, session_id, steer_id)
    }

    fn release_steers(self: Arc<Self>, session_id: &str, which: Release<'_>) {
        match which {
            Release::One(steer_id) => ChatHost::release_steer(&self, session_id, steer_id),
            Release::All => ChatHost::release_steers(&self, session_id),
            Release::AllExcept(keep) => ChatHost::release_steers_except(&self, session_id, keep),
        }
    }

    fn block_stop_steer(&self, session_id: &str, steer_id: &str, reason: &str) -> bool {
        ChatHost::block_stop_steer(self, session_id, steer_id, reason)
    }

    fn session_events(
        self: Arc<Self>,
        session_id: &str,
        harness: &str,
        project: Option<LocalProject>,
    ) -> Arc<dyn SessionEvents> {
        crate::events::session_events(&self, session_id, harness, project)
    }

    fn session_view(&self, store: Option<&Store>, session: &StoredChatSession) -> SessionUpdate {
        let mut view = session_json_with(store, session, false);
        let forward = self.forward.clone();
        Box::new(move |busy| {
            view.busy = busy;
            forward(crate::ChatEvent::ChatSession {
                session: Box::new(view),
            });
        })
    }

    async fn emit_session(&self, session: Option<StoredChatSession>) {
        ChatHost::emit_session(self, session).await;
    }

    fn turn_text(
        &self,
        store: &Store,
        session: &StoredChatSession,
        turn: &StoredChatTurn,
    ) -> Result<String> {
        handoff::turn_text(store, session, turn)
    }

    fn context_snapshot(&self, session_id: &str, current_turn_id: &str) -> Result<String> {
        handoff::recovery_snapshot(session_id, current_turn_id)
    }

    fn turn_accepted(&self, store: &Store, turn_id: &str) {
        match runs::db::RunsDb(store).flag_wake_runs_for_turn(turn_id) {
            Ok(runs) => runs
                .into_iter()
                .for_each(|run| self.hooks.flag_changed(run)),
            Err(error) => {
                eprintln!("orx up: could not refresh flags for turn {turn_id}: {error:#}")
            }
        }
    }
}
