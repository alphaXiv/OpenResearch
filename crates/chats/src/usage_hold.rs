use crate::db::ChatStore;
use std::collections::{HashMap, HashSet, VecDeque};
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

const SESSION_WINDOW_MS: i64 = 5 * 60 * 60 * 1000;
const RETRY_AFTER: Duration = Duration::from_secs(5);
const RELEASE_ATTEMPTS: usize = 12;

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
        Ok(ChatsDb(store)
            .usage_limit(harness, profile, model)?
            .is_some()
            || ChatsDb(store).chat_limit_timer_stopped(&session.id)?
            || self.agent.is_none()
                && waits_behind_failure(store, session, FailureCause::UsageLimit)?)
    }
}

fn waits_behind_failure(
    store: &Store,
    session: &StoredChatSession,
    cause: FailureCause,
) -> Result<bool> {
    let Some(turn) = turns::Turns::latest_turn(store, &session.id)?
        .filter(|turn| waiting_for_recovery(turn, cause))
    else {
        return Ok(false);
    };
    let mut leaf = session.active_leaf_id.clone();
    while let Some(id) = leaf {
        if id == turn.assistant_message_id {
            return Ok(true);
        }
        if cause == FailureCause::SignIn {
            break;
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

fn waiting_for_recovery(turn: &StoredChatTurn, cause: FailureCause) -> bool {
    let message = match cause {
        FailureCause::SignIn => "",
        _ => turn.error_message.as_deref().unwrap_or_default(),
    };
    turn.state == "failed"
        && turn.recovered_by_turn_id.is_none()
        && turn.recovery_action.is_some()
        && failure_cause(turn.error_kind.as_deref().unwrap_or_default(), message) == Some(cause)
}

fn signed_out_session(session_id: &str) -> Result<Option<StoredChatSession>> {
    let store = Store::open()?;
    let Some(session) = store.get_chat_session(session_id)? else {
        return Ok(None);
    };
    if session.archived || !waits_behind_failure(&store, &session, FailureCause::SignIn)? {
        return Ok(None);
    }
    Ok(Some(session))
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
            let unused = window.resets_at.is_none() && window.remaining_percent >= 100.0;
            if !unused && reset_at.is_none_or(|at| at <= now) {
                return;
            }
            match window.minutes {
                Some(300) => session = true,
                Some(10080) => weekly = Some(reset_at),
                _ => {}
            }
        }
        let Some(weekly) = weekly else {
            return;
        };

        let account = (&plan.harness, plan.profile.as_deref());
        let lifted = Store::open().and_then(|store| {
            let Some(limit) = ChatsDb(&store).usage_limit(account.0, account.1, None)? else {
                return Ok(());
            };
            let outlasts_session = limit.reset_at > now + SESSION_WINDOW_MS;
            if session || outlasts_session || weekly == Some(limit.reset_at) {
                self.lift(account, None, Some(limit.reset_at), Some(started))?;
            }
            Ok(())
        });
        if let Err(error) = lifted {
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
            let host = self.clone();
            tokio::spawn(async move { host.release_account(limit).await });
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
            while !host.turns.state().exiting() {
                let Err(error) = host.lift(
                    (&limit.harness, limit.profile.as_deref()),
                    limit.model.as_deref(),
                    Some(limit.reset_at),
                    None,
                ) else {
                    return;
                };
                eprintln!(
                    "orx up: could not clear {}'s usage limit, so it tries again: {error:#}",
                    limit.harness
                );
                tokio::time::sleep(system::clock::paced(RETRY_AFTER)).await;
            }
        });
    }

    async fn release_account(self: Arc<Self>, limit: UsageLimit) {
        let sessions = loop {
            match Store::open().and_then(|store| ChatsDb(&store).list_all_chat_sessions()) {
                Ok(sessions) => break sessions,
                Err(error) => eprintln!(
                    "orx up: could not find the chats {} held for its usage limit, so it tries again: {error:#}",
                    limit.harness
                ),
            }
            tokio::time::sleep(system::clock::paced(RETRY_AFTER)).await;
            if self.turns.state().exiting() {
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
                tokio::spawn(self.clone().release_limited(session, limit.since));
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

    async fn release_limited(self: Arc<Self>, session: StoredChatSession, since: i64) {
        let account = (&session.harness, session.profile_id.as_deref());
        for _ in 0..RELEASE_ATTEMPTS {
            let released = self
                .release_chat(&session.id, account, FailureCause::UsageLimit, since)
                .await
                .and_then(|blocked| match blocked {
                    Some(limit) => ChatsDb(&Store::open()?).widen_usage_limit(&limit, since),
                    None => Ok(true),
                });
            match released {
                Ok(true) => return,
                Ok(false) => continue,
                Err(error) => eprintln!(
                    "orx up: could not resume chat {} once {} was available again: {error:#}",
                    session.id, session.harness
                ),
            }
            tokio::time::sleep(system::clock::paced(RETRY_AFTER)).await;
            if self.turns.state().exiting() {
                return;
            }
        }
        eprintln!(
            "orx up: chat {} waits for Try again: it could not be resumed",
            session.id
        );
    }

    pub(crate) async fn restore_sign_in_waits(self: &Arc<Self>) -> Result<()> {
        let mut active: HashSet<_> = self.queued.lock().unwrap().keys().cloned().collect();
        active.extend(self.waiting_on().await?.into_keys());
        for id in active {
            self.hold_for_sign_in(&id);
        }
        Ok(())
    }

    pub(super) fn hold_for_sign_in(self: &Arc<Self>, session_id: &str) -> bool {
        let session = match signed_out_session(session_id) {
            Ok(Some(session)) => session,
            Ok(None) => return false,
            Err(error) => {
                eprintln!("orx up: could not read chat {session_id}'s sign-in failure: {error:#}");
                return true;
            }
        };
        if self
            .sign_in_waits
            .lock()
            .unwrap()
            .insert(session.id.clone(), true)
            .is_some()
        {
            return true;
        }
        let host = self.clone();
        let session_id = session.id;
        tokio::spawn(async move {
            let interval = system::clock::paced(Duration::from_secs(5));
            loop {
                {
                    let mut waits = host.sign_in_waits.lock().unwrap();
                    let pending = waits
                        .get_mut(&session_id)
                        .expect("only this waiter removes its entry");
                    if !std::mem::take(pending) || host.turns.state().exiting() {
                        waits.remove(&session_id);
                        return;
                    }
                }

                while !host.turns.state().exiting() {
                    let session = match signed_out_session(&session_id) {
                        Ok(Some(session)) => session,
                        Ok(None) => break,
                        Err(error) => {
                            eprintln!("orx up: could not check chat {session_id}'s sign-in failure: {error:#}");
                            tokio::time::sleep(interval).await;
                            continue;
                        }
                    };
                    let account = (&session.harness, session.profile_id.as_deref());
                    if host.signed_in(account)
                        && host.turns.state().occupied(&session_id).await.is_none()
                        && !host.is_paused(&session_id)
                    {
                        if let Err(error) = host
                            .release_chat(&session_id, account, FailureCause::SignIn, 0)
                            .await
                        {
                            eprintln!("orx up: could not resume chat {session_id} after its sign-in: {error:#}");
                        }
                    }
                    tokio::time::sleep(interval).await;
                }
            }
        });
        true
    }

    pub(super) fn signed_in(&self, (harness, profile): Account<'_>) -> bool {
        self.harnesses
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|catalog| agents::catalog_entry(catalog, harness, profile))
            .is_some_and(|agent| {
                agent["authState"] == "ready"
                    && agent["authCheckFailed"] != true
                    && agent["catalogPending"] != true
            })
    }

    pub(super) fn waits_for_sign_in(&self, session_id: &str) -> bool {
        if !self.sign_in_waits.lock().unwrap().contains_key(session_id) {
            return false;
        }
        signed_out_session(session_id).map(|session| session.is_some()).unwrap_or_else(|error| {
            eprintln!("orx up: could not tell whether chat {session_id} waits for a sign-in, so it holds: {error:#}");
            true
        })
    }

    async fn release_chat(
        self: &Arc<Self>,
        session_id: &str,
        (harness, profile): Account<'_>,
        cause: FailureCause,
        since: i64,
    ) -> Result<Option<UsageLimit>> {
        let turn = {
            let store = Store::open()?;
            let Some(session) = store.get_chat_session(session_id)? else {
                return Ok(None);
            };
            if session.archived
                || (&session.harness, session.profile_id.as_deref()) != (harness, profile)
                || ChatsDb(&store).chat_limit_timer_stopped(session_id)?
            {
                return Ok(None);
            }
            if let Some(limit) =
                ChatsDb(&store).usage_limit(harness, profile, session.model.as_deref())?
            {
                return Ok(Some(limit));
            }
            let waiting = waits_behind_failure(&store, &session, cause)?;
            turns::Turns::latest_turn(&store, session_id)?.filter(|turn| {
                let switched = session.active_leaf_id.as_ref() != Some(&turn.assistant_message_id);
                waiting && (turn.updated_at >= since || switched && session.updated_at >= since)
            })
        };
        let recovery = turn.as_ref().and_then(|turn| {
            let action = turn.recovery_action.as_deref()?;
            Some((turn.id.as_str(), action))
        });
        match recovery {
            Some((turn_id, action)) => {
                self.recover_turn(session_id, turn_id, action, RecoveryOverrides::default())
                    .await?;
            }
            None if self.drains_queue(session_id) => {
                self.kick_queue(session_id.to_string(), Duration::ZERO)
            }
            None => {}
        }
        Ok(None)
    }

    pub(super) async fn resume_after_switch(self: Arc<Self>, session: StoredChatSession) {
        let account = (&session.harness, session.profile_id.as_deref());
        if let Err(error) = self
            .release_chat(&session.id, account, FailureCause::UsageLimit, 0)
            .await
        {
            eprintln!(
                "orx up: could not resume chat {} after it switched accounts: {error:#}",
                session.id
            );
        }
    }

    pub(super) fn waits_for_usage(&self, session_id: &str) -> Result<bool> {
        let store = Store::open()?;
        let Some(session) = store.get_chat_session(session_id)? else {
            return Ok(false);
        };
        Ok(ChatsDb(&store)
            .usage_limit(
                &session.harness,
                session.profile_id.as_deref(),
                session.model.as_deref(),
            )?
            .is_some()
            || ChatsDb(&store).chat_limit_timer_stopped(session_id)?
            || waits_behind_failure(&store, &session, FailureCause::UsageLimit)?
            || self.holds_queue(session_id))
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
            Ok(self.is_paused(session_id)
                || next.held(&store, &session)?
                || self.sign_in_waits.lock().unwrap().contains_key(session_id)
                    && waits_behind_failure(&store, &session, FailureCause::SignIn)?)
        };
        held().unwrap_or_else(|error| {
            eprintln!("orx up: could not tell whether chat {session_id} waits for its agent, so its queue waits: {error:#}");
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
            let account = (&session.harness, session.profile_id.as_deref());
            self.release_chat(session_id, account, FailureCause::UsageLimit, 0)
                .await?;
        }
        Ok(())
    }
}
