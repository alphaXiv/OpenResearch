use std::collections::HashSet;
use std::sync::Arc;

use crate::settings::stamp_turn_revisions;
use crate::{handoff, session_json_with, ChatHost};
use agents::contract::SessionEvents;
use agents::transcript::SteerMessage;
use store::{LocalProject, Store, StoredChatSession, StoredChatTurn};
use system::error::Result;
use turns::ctx::TurnOverrides;
use turns::slot::SlotHolder;
use turns::TurnObserver;

#[async_trait::async_trait]
impl TurnObserver for ChatHost {
    async fn turn_ended(self: Arc<Self>, session_id: &str, next: SlotHolder) {
        self.start_slot_holder(session_id, next).await;
        self.spawn_project_name_suggestion(session_id);
        if next == SlotHolder::None
            && self
                .project_moves_waiting
                .load(std::sync::atomic::Ordering::SeqCst)
        {
            let host = self.clone();
            tokio::spawn(async move { host.apply_project_moves().await });
        }
    }

    async fn slot_passed(self: Arc<Self>, session_id: &str, next: SlotHolder) {
        self.start_slot_holder(session_id, next).await;
    }

    async fn drain_queue(self: Arc<Self>, session_id: &str) {
        ChatHost::drain_queue(&self, session_id).await;
    }

    fn usage_limit(
        self: Arc<Self>,
        account: (&str, Option<&str>),
        model: Option<&str>,
        reset_at: i64,
        since: i64,
    ) {
        self.hold_for_usage_limit(account, model, reset_at, since);
    }

    fn usage_succeeded(
        self: Arc<Self>,
        account: (&str, Option<&str>),
        model: Option<&str>,
        started: std::time::Instant,
    ) {
        self.lift_usage_limit(account, None, Some(started));
        if model.is_some() {
            self.lift_usage_limit(account, model, Some(started));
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

    fn refresh_queue(&self, session_id: &str) -> bool {
        self.refresh_persisted_queue(session_id).is_ok()
    }

    fn drains_queue(&self, session_id: &str) -> bool {
        ChatHost::drains_queue(self, session_id)
    }

    fn is_paused(&self, session_id: &str) -> bool {
        ChatHost::is_paused(self, session_id)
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

    fn dispatching(&self, session_id: &str) -> bool {
        self.queue_dispatch_in_flight
            .lock()
            .unwrap()
            .contains_key(session_id)
    }

    fn steering_changed(&self, session_id: &str) {
        if self
            .queued
            .lock()
            .unwrap()
            .get(session_id)
            .is_some_and(|q| !q.is_empty())
        {
            self.emit_queued(session_id);
        }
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

    fn steer_pending(&self, session_id: &str, steer_id: &str) -> bool {
        ChatHost::steer_pending(self, session_id, steer_id)
    }

    fn forget_steer(&self, session_id: &str, steer_id: &str) -> bool {
        ChatHost::forget_steer(self, session_id, steer_id)
    }

    fn release_steer(self: Arc<Self>, session_id: &str, steer_id: &str) {
        ChatHost::release_steer(&self, session_id, steer_id);
    }

    fn release_steers(self: Arc<Self>, session_id: &str) {
        ChatHost::release_steers(&self, session_id);
    }

    fn release_steers_except(self: Arc<Self>, session_id: &str, keep: &HashSet<String>) {
        ChatHost::release_steers_except(&self, session_id, keep);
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

    fn session_json(
        &self,
        store: Option<&Store>,
        session: &StoredChatSession,
        busy: bool,
    ) -> crate::ChatSessionView {
        session_json_with(store, session, busy)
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
}
