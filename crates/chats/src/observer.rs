use std::sync::Arc;

use crate::db::ChatsDb;
use crate::settings::stamp_turn_revisions;
use crate::{handoff, session_json_with, Chats};
use agents::contract::SessionHost;
use agents::transcript::SteerMessage;
use store::{LocalProject, Store, StoredChatSession};
use system::error::Result;
use turns::{
    Notice, QueueQuery, Release, SessionUpdate, SlotHolder, Transcript, TurnObserver,
    TurnOverrides, Usage,
};

#[async_trait::async_trait]
impl TurnObserver for Chats {
    async fn notify(self: Arc<Self>, notice: Notice<'_>) {
        match notice {
            Notice::SlotPassed {
                session_id,
                next,
                ended,
            } => {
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
            Notice::DrainQueue(session_id) => {
                Chats::drain_queue(&self, session_id).await;
            }
            Notice::LeasesLost => {
                if let Err(error) = self.reconcile_expired_turn_leases().await {
                    eprintln!(
                        "orx up: could not reconcile chat turns whose lease was lost: {error}"
                    );
                }
            }
            Notice::StoppedByUser(session_id) => {
                self.stop_delegates_of_stopped(session_id).await;
            }
            Notice::SignedOut(session_id) => {
                self.hold_for_sign_in(session_id);
            }
        }
    }

    fn usage(
        self: Arc<Self>,
        account: (&agents::Harness, Option<&str>),
        model: Option<&str>,
        usage: Usage,
    ) {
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

    fn turn_accepted(&self, turn_id: &str) {
        self.runs.flag_wake_accepted(turn_id);
    }

    fn queue_state(&self, session_id: &str, query: QueueQuery) -> bool {
        match query {
            QueueQuery::Drains => Chats::drains_queue(self, session_id),
            QueueQuery::Paused => {
                Chats::is_paused(self, session_id) || self.waits_for_sign_in(session_id)
            }
            QueueQuery::WaitingForSignIn => self.waits_for_sign_in(session_id),
            QueueQuery::Dispatching => self
                .queue_dispatch_in_flight
                .lock()
                .unwrap()
                .contains_key(session_id),
        }
    }

    fn refresh_queue(&self, session_id: &str) -> Result<()> {
        self.refresh_persisted_queue(session_id)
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
        Chats::hold_steers(self, session_id, steers)
    }

    fn release_steers(self: Arc<Self>, session_id: &str, which: Release<'_>) {
        match which {
            Release::One(steer_id) => Chats::release_steer(&self, session_id, steer_id),
            Release::All => Chats::release_steers(&self, session_id),
            Release::AllExcept(keep) => Chats::release_steers_except(&self, session_id, keep),
        }
    }

    fn forget_steer(&self, session_id: &str, steer_id: &str) {
        Chats::forget_steer(self, session_id, steer_id)
    }

    fn steer_consumed(&self, session_id: &str, steer_id: &str) {
        let _mutation = self.queue_persistence.lock().unwrap();
        if self.take_pending_steer(session_id, steer_id) {
            self.emit_queued(session_id);
        } else if let Err(error) =
            Store::open().and_then(|store| self.refresh_persisted_queue_locked(session_id, &store))
        {
            eprintln!("orx up: could not reload the queue of chat {session_id}: {error:#}");
        }
    }

    fn block_steer(&self, session_id: &str, steer_id: &str, reason: &str) -> bool {
        Chats::block_stop_steer(self, session_id, steer_id, reason)
    }

    fn session_events(
        self: Arc<Self>,
        session_id: &str,
        harness: &agents::Harness,
        project: Option<LocalProject>,
    ) -> Arc<dyn SessionHost> {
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
        Chats::emit_session(self, session).await;
    }

    fn transcript(&self, which: Transcript<'_>) -> Result<String> {
        let owners = self.owners;
        match which {
            Transcript::Turn {
                store,
                session,
                turn,
            } => handoff::turn_text(owners, store, session, turn),
            Transcript::Recovery {
                session_id,
                current_turn_id,
            } => handoff::recovery_snapshot(owners, session_id, current_turn_id),
        }
    }

    fn compacted(&self, store: &Store, session_id: &str) -> Result<()> {
        ChatsDb(store).set_chat_session_archived(session_id, false)
    }
}
