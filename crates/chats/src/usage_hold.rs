use crate::db::ChatStore;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::db::ChatsDb;
use crate::db::UsageLimit;
use crate::queue::QueuedMessage;
use crate::ChatEvent;
use crate::{session_json, Chats, RecoveryOverrides};
use agents::{failure_cause, FailureCause};
use store::{Store, StoredChatSession};
use system::error::{anyhow, Result};
use system::now_ms;
use turns::db::StoredChatTurn;

pub type Account<'a> = (&'a agents::Harness, Option<&'a str>);

pub(super) type Rejections = HashMap<(agents::Harness, Option<String>, Option<String>), Instant>;

impl QueuedMessage {
    pub(super) fn usage_target<'a>(
        &'a self,
        session: &'a StoredChatSession,
    ) -> (&'a agents::Harness, Option<&'a str>, Option<&'a str>) {
        match &self.agent {
            Some(agent) => (
                &agent.harness,
                agent.profile.as_deref(),
                agent.model.as_deref(),
            ),
            None => (
                &session.harness,
                session.profile_id.as_deref(),
                self.overrides.selected_model(session),
            ),
        }
    }

    pub(super) fn held(&self, store: &Store, session: &StoredChatSession) -> Result<bool> {
        let (harness, profile, model) = self.usage_target(session);
        if ChatsDb(store)
            .usage_limit(harness, profile, model)?
            .is_some()
            || ChatsDb(store).chat_limit_timer_stopped(&session.id)?
        {
            return Ok(true);
        }

        let Some(turn) =
            turns::Turns::latest_turn(store, &session.id)?.filter(waiting_for_recovery)
        else {
            return Ok(false);
        };
        let mut leaf = session.active_leaf_id.clone();
        while let Some(id) = leaf {
            if id == turn.assistant_message_id {
                return Ok(true);
            }
            let Some(marker) = turns::Turns::message(store, &id)? else {
                break;
            };
            if !turns::transcript::stored_to_wire(&marker)
                .parts
                .iter()
                .any(|part| part.tool.as_deref() == Some(crate::handoff::SWITCH_TOOL))
            {
                break;
            }
            leaf = marker.parent_id;
        }
        Ok(false)
    }
}

fn waiting_for_recovery(turn: &StoredChatTurn) -> bool {
    turn.state == "failed"
        && turn.recovered_by_turn_id.is_none()
        && turn.recovery_action.is_some()
        && failure_cause(
            turn.error_kind.as_deref().unwrap_or_default(),
            turn.error_message.as_deref().unwrap_or_default(),
        ) == Some(FailureCause::UsageLimit)
}

pub enum LimitChange<'a> {
    Clear {
        account: (&'a agents::Harness, Option<&'a str>),
        model: Option<&'a str>,
    },
    Reconcile {
        plan: &'a agents::usage::PlanUsage,
        started: Instant,
    },
}

impl Chats {
    pub(crate) fn hold_for_usage_limit(
        self: &Arc<Self>,
        account: Account<'_>,
        model: Option<&str>,
        reset_at: i64,
        since: i64,
    ) {
        let (harness, profile) = account;
        let mut rejections = self.usage_rejections.lock().unwrap();
        let recorded = Store::open().and_then(|store| {
            ChatsDb(&store).record_usage_limit(harness, profile, model, reset_at, since)
        });
        if let Ok(limit) = &recorded {
            let key = (
                limit.harness.clone(),
                limit.profile.clone(),
                limit.model.clone(),
            );
            rejections.insert(key, Instant::now());
        }
        drop(rejections);

        match recorded {
            Ok(limit) => {
                self.emit(turns::TurnEvent::UsageChanged {});
                self.wait_for_reset(limit);
            }
            Err(error) => eprintln!(
                "orx up: could not record that {harness} is out of usage until {reset_at}: {error:#}"
            ),
        }
    }

    fn reconcile_usage_limit(self: &Arc<Self>, plan: &agents::usage::PlanUsage, started: Instant) {
        let now = now_ms();
        let mut session = false;
        let mut weekly = None;
        for window in plan.windows.iter().filter(|window| window.model.is_none()) {
            if window.remaining_percent <= 0.0 {
                return;
            }
            let reset_at = window.resets_at.as_deref().and_then(system::parse_iso_ms);
            if reset_at.is_none_or(|at| at <= now) {
                return;
            }
            match window.minutes {
                Some(300) => session = true,
                Some(10080) => weekly = reset_at,
                _ => {}
            }
        }
        let Some(weekly) = weekly else {
            return;
        };

        let account = (&plan.harness, plan.profile.as_deref());
        let matching_deadline = (!session).then_some(weekly);
        if let Err(error) = self.lift(account, None, matching_deadline, Some(started)) {
            eprintln!(
                "orx up: could not clear {}'s usage limit after checking the plan: {error:#}",
                plan.harness
            );
        }
    }

    pub(crate) fn lift_usage_limit(
        self: &Arc<Self>,
        account: Account<'_>,
        model: Option<&str>,
        started: Option<Instant>,
    ) {
        let (harness, _) = account;
        if let Err(error) = self.lift(account, model, None, started) {
            eprintln!("orx up: could not clear {harness}'s usage limit: {error:#}");
        }
    }

    pub fn usage_limit(self: &Arc<Self>, change: LimitChange<'_>) -> Result<()> {
        match change {
            LimitChange::Clear { account, model } => self.lift(account, model, None, None),
            LimitChange::Reconcile { plan, started } => {
                self.reconcile_usage_limit(plan, started);
                Ok(())
            }
        }
    }

    fn lift(
        self: &Arc<Self>,
        account: Account<'_>,
        model: Option<&str>,
        reset_at: Option<i64>,
        started: Option<Instant>,
    ) -> Result<()> {
        let (harness, profile) = account;
        let key = (
            harness.clone(),
            profile.map(str::to_owned),
            model.map(str::to_owned),
        );
        let mut rejections = self.usage_rejections.lock().unwrap();
        if let (Some(started), Some(rejected)) = (started, rejections.get(&key)) {
            if *rejected >= started {
                return Ok(());
            }
        }
        let lifted =
            ChatsDb(&Store::open()?).clear_usage_limit(harness, profile, model, reset_at)?;
        if let Some(limit) = lifted {
            rejections.remove(&key);
            drop(rejections);
            self.emit(turns::TurnEvent::UsageChanged {});
            self.release_account(limit);
        }
        Ok(())
    }

    pub(crate) fn arm_usage_limits(self: &Arc<Self>) {
        match Store::open().and_then(|store| ChatsDb(&store).usage_limits()) {
            Ok(limits) => limits
                .into_iter()
                .for_each(|limit| self.wait_for_reset(limit)),
            Err(error) => eprintln!("orx up: could not read the accounts out of usage: {error:#}"),
        }
    }

    fn wait_for_reset(self: &Arc<Self>, limit: UsageLimit) {
        let host = self.clone();
        tokio::spawn(async move {
            // In slices, read against the wall clock: the monotonic one stops while the machine sleeps.
            loop {
                let left = limit.reset_at.saturating_sub(now_ms());
                if left <= 0 {
                    break;
                }
                let slice = Duration::from_millis(left.min(60_000) as u64);
                tokio::time::sleep(system::clock::paced(slice)).await;
            }
            if host.turns.state().exiting() {
                return;
            }
            if let Err(error) = host.lift(
                (&limit.harness, limit.profile.as_deref()),
                limit.model.as_deref(),
                Some(limit.reset_at),
                None,
            ) {
                eprintln!(
                    "orx up: could not clear {}'s usage limit: {error:#}",
                    limit.harness
                );
            }
        });
    }

    fn release_account(self: &Arc<Self>, limit: UsageLimit) {
        let sessions =
            match Store::open().and_then(|store| ChatsDb(&store).list_all_chat_sessions()) {
                Ok(sessions) => sessions,
                Err(error) => {
                    eprintln!(
                        "orx up: could not find the chats {} held for its usage limit: {error:#}",
                        limit.harness
                    );
                    return;
                }
            };
        let matches =
            |(harness, profile, model): (&agents::Harness, Option<&str>, Option<&str>)| {
                *harness == limit.harness
                    && profile == limit.profile.as_deref()
                    && (limit.model.is_none() || model == limit.model.as_deref())
            };
        for session in sessions.into_iter().filter(|session| !session.archived) {
            if matches((
                &session.harness,
                session.profile_id.as_deref(),
                session.model.as_deref(),
            )) {
                let host = self.clone();
                tokio::spawn(async move { host.release_chat(&session.id, limit.since).await });
                continue;
            }
            let wakes_queue = self
                .queued
                .lock()
                .unwrap()
                .get(&session.id)
                .and_then(VecDeque::front)
                .is_some_and(|next| matches(next.usage_target(&session)));
            if wakes_queue {
                self.kick_queue(session.id, Duration::ZERO);
            }
        }
    }

    async fn release_chat(self: &Arc<Self>, session_id: &str, since: i64) {
        let limited = Store::open().and_then(|store| {
            let Some(session) = store.get_chat_session(session_id)? else {
                return Ok(None);
            };
            if session.archived
                || ChatsDb(&store).chat_limit_timer_stopped(session_id)?
                || ChatsDb(&store)
                    .usage_limit(
                        &session.harness,
                        session.profile_id.as_deref(),
                        session.model.as_deref(),
                    )?
                    .is_some()
            {
                return Ok(None);
            }
            Ok(turns::Turns::latest_turn(&store, session_id)?
                .filter(|turn| session.active_leaf_id.as_ref() == Some(&turn.assistant_message_id)))
        });
        let turn = match limited {
            Ok(turn) => turn.filter(|turn| turn.updated_at >= since && waiting_for_recovery(turn)),
            Err(error) => {
                eprintln!("orx up: could not read chat {session_id}'s last turn: {error:#}");
                return;
            }
        };
        let recovery = turn.as_ref().and_then(|turn| {
            let action = turn.recovery_action.as_deref()?;
            Some((turn.id.as_str(), action))
        });
        match recovery {
            Some((turn_id, action)) => {
                if let Err(error) = self
                    .recover_turn(session_id, turn_id, action, RecoveryOverrides::default())
                    .await
                {
                    eprintln!(
                        "orx up: chat {session_id} could not {action} after its usage reset: {error:#}"
                    );
                }
            }
            None if self.drains_queue(session_id) => {
                self.kick_queue(session_id.to_string(), Duration::ZERO)
            }
            None => {}
        }
    }

    pub(super) fn holds_queue(&self, session_id: &str) -> bool {
        let held = || -> Result<bool> {
            let store = Store::open()?;
            let Some(session) = store.get_chat_session(session_id)? else {
                return Ok(false);
            };
            let queued = self.queued.lock().unwrap();
            let Some(next) = queued.get(session_id).and_then(VecDeque::front) else {
                return Ok(false);
            };
            Ok(self.is_paused(session_id) || next.held(&store, &session)?)
        };
        held().unwrap_or_else(|error| {
            eprintln!("orx up: could not tell whether chat {session_id} waits for a usage reset, so its queue waits: {error:#}");
            true
        })
    }

    pub(crate) async fn set_limit_timer(
        self: &Arc<Self>,
        session_id: &str,
        stopped: bool,
    ) -> Result<()> {
        let store = Store::open()?;
        let session = store
            .get_chat_session(session_id)?
            .ok_or_else(|| anyhow!("chat session not found"))?;
        ChatsDb(&store).set_chat_limit_timer_stopped(session_id, stopped)?;
        self.emit(ChatEvent::ChatSession {
            session: Box::new(session_json(
                &session,
                self.turns.state().occupied(session_id).await.is_some(),
            )),
        });
        if !stopped {
            self.release_chat(session_id, 0).await;
        }
        Ok(())
    }
}
