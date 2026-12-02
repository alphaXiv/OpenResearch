//! An account out of usage holds its chats: what they would send waits for the limit's reset,
//! then goes out on its own unless the user stopped that chat's timer.

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use super::{session_json, ChatHost, RecoveryOverrides};
use crate::error::{anyhow, Result};
use crate::local::harness::{failure_cause, FailureCause};
use crate::store::{now_ms, Store, UsageLimit};

/// An agent and the profile it signs in with; None is the user's own sign-in.
pub(crate) type Account<'a> = (&'a str, Option<&'a str>);

impl ChatHost {
    /// The account refused a turn at `since` on its usage limit: hold its chats until `reset_at`.
    pub(crate) fn hold_for_usage_limit(
        self: &Arc<Self>,
        account: Account<'_>,
        reset_at: i64,
        since: i64,
    ) {
        let (harness, profile) = account;
        let recorded = Store::open().and_then(|store| {
            store.record_usage_limit(harness, profile, reset_at, since)?;
            store.usage_limit(harness, profile)
        });
        match recorded {
            Ok(Some(limit)) => {
                self.emit_event("usage.changed", json!({}));
                self.wait_for_reset(limit);
            }
            Ok(None) => {}
            Err(error) => eprintln!(
                "orx up: could not record that {harness} is out of usage until {reset_at}: {error:#}"
            ),
        }
    }

    /// The account served a turn or spent a reset, so its limit is gone: send what it held.
    pub(crate) fn lift_usage_limit(self: &Arc<Self>, account: Account<'_>) {
        self.lift(account, None);
    }

    /// Clears the account's limit, only the one resetting at `reset_at` when given.
    fn lift(self: &Arc<Self>, account: Account<'_>, reset_at: Option<i64>) {
        let (harness, profile) = account;
        let lifted =
            Store::open().and_then(|store| store.clear_usage_limit(harness, profile, reset_at));
        match lifted {
            Ok(Some(limit)) => {
                self.emit_event("usage.changed", json!({}));
                self.release_account(limit);
            }
            Ok(None) => {}
            Err(error) => {
                eprintln!("orx up: could not clear {harness}'s usage limit: {error:#}")
            }
        }
    }

    /// Waits out every limit the last server left, sending at once what one already past holds.
    pub(crate) fn arm_usage_limits(self: &Arc<Self>) {
        match Store::open().and_then(|store| store.usage_limits()) {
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
                tokio::time::sleep(crate::config::paced(slice)).await;
            }
            // The next server sends what the limit held.
            if host.exiting.load(std::sync::atomic::Ordering::SeqCst) {
                return;
            }
            // A later refusal moved the reset and waits for it on its own.
            host.lift(
                (limit.harness.as_str(), limit.profile.as_deref()),
                Some(limit.reset_at),
            );
        });
    }

    /// Sends what each of the account's chats held since the limit began, skipping chats whose
    /// timer the user stopped.
    fn release_account(self: &Arc<Self>, limit: UsageLimit) {
        let sessions = Store::open().and_then(|store| {
            let mut held = Vec::new();
            for session in store.list_all_chat_sessions()? {
                if session.harness == limit.harness
                    && session.profile_id == limit.profile
                    && !session.archived
                    && !store.chat_limit_timer_stopped(&session.id)?
                {
                    held.push(session.id);
                }
            }
            Ok(held)
        });
        match sessions {
            Ok(sessions) => {
                for session_id in sessions {
                    let host = self.clone();
                    tokio::spawn(async move { host.release_chat(&session_id, limit.since).await });
                }
            }
            Err(error) => eprintln!(
                "orx up: could not find the chats {} held for its usage limit: {error:#}",
                limit.harness
            ),
        }
    }

    /// Continues the chat's last turn if a usage limit failed it after `since`, else sends its
    /// queue.
    async fn release_chat(self: &Arc<Self>, session_id: &str, since: i64) {
        let limited = Store::open().and_then(|store| store.latest_chat_turn(session_id));
        let turn = match limited {
            Ok(turn) => turn.filter(|turn| {
                turn.state == "failed"
                    && turn.recovered_by_turn_id.is_none()
                    && turn.updated_at >= since
                    && failure_cause(
                        turn.error_kind.as_deref().unwrap_or_default(),
                        turn.error_message.as_deref().unwrap_or_default(),
                    ) == Some(FailureCause::UsageLimit)
            }),
            Err(error) => {
                eprintln!("orx up: could not read chat {session_id}'s last turn: {error:#}");
                None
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
            None => self.kick_queue(session_id.to_string(), Duration::ZERO),
        }
    }

    /// Whether the chat's queue waits: its account is out of usage, or the user stopped its timer.
    pub(super) fn holds_queue(&self, session_id: &str) -> bool {
        let held = || -> Result<bool> {
            let store = Store::open()?;
            let Some(session) = store.get_chat_session(session_id)? else {
                return Ok(false);
            };
            Ok(store
                .usage_limit(&session.harness, session.profile_id.as_deref())?
                .is_some()
                || store.chat_limit_timer_stopped(session_id)?)
        };
        held().unwrap_or_else(|error| {
            eprintln!("orx up: could not tell whether chat {session_id} waits for a usage reset, so its queue waits: {error:#}");
            true
        })
    }

    /// Stops the chat's wait for its account's reset, or starts it again; started once the
    /// limit is gone, it sends what the chat held now.
    pub async fn set_limit_timer(self: &Arc<Self>, session_id: &str, stopped: bool) -> Result<()> {
        let store = Store::open()?;
        let session = store
            .get_chat_session(session_id)?
            .ok_or_else(|| anyhow!("chat session not found"))?;
        store.set_chat_limit_timer_stopped(session_id, stopped)?;
        self.emit(
            "chat.session",
            json!({ "session": session_json(&session, self.is_busy(session_id).await) }),
        );
        let limited = store
            .usage_limit(&session.harness, session.profile_id.as_deref())?
            .is_some();
        if !stopped && !limited {
            self.release_chat(session_id, 0).await;
        }
        Ok(())
    }
}
