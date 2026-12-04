use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use diesel::prelude::*;

use super::schema::chat_sessions;
use super::{data_dir_move_lock_path, open_lifecycle_lock_at, Store};
use crate::error::{anyhow, Result};

pub(crate) const CHAT_TURN_LEASE_TTL: Duration = Duration::from_secs(60);
pub(super) const CHAT_SUBSCRIPTION_CLAIM_TTL: Duration = Duration::from_secs(60);

struct Lease {
    token: String,
    heartbeat: Instant,
}

#[derive(Default)]
struct Leases {
    turns: HashMap<String, Lease>,
    data_dir_move: Option<String>,
    subscriptions: HashMap<(String, String), Lease>,
}

static LEASES: Mutex<Option<HashMap<PathBuf, Leases>>> = Mutex::new(None);

struct Held<'a>(MutexGuard<'a, Option<HashMap<PathBuf, Leases>>>, PathBuf);

impl Held<'_> {
    fn get(&mut self) -> &mut Leases {
        self.0
            .get_or_insert_with(HashMap::new)
            .entry(self.1.clone())
            .or_default()
    }
}

fn expired(lease: &Lease, ttl: Duration) -> bool {
    lease.heartbeat.elapsed() > crate::config::paced(ttl)
}

impl Store {
    fn leases(&self) -> Result<Held<'static>> {
        let guard = LEASES
            .lock()
            .map_err(|_| anyhow!("internal: the chat lease table was poisoned by a panic"))?;
        Ok(Held(guard, self.data_dir.clone()))
    }

    fn expire_turn_leases(leases: &mut Leases, held: &[String]) {
        leases
            .turns
            .retain(|_, lease| !expired(lease, CHAT_TURN_LEASE_TTL) || held.contains(&lease.token));
    }

    pub fn chat_turn_leased(&self, chat_session_id: &str) -> Result<bool> {
        let mut leases = self.leases()?;
        Ok(leases
            .get()
            .turns
            .get(chat_session_id)
            .is_some_and(|lease| !expired(lease, CHAT_TURN_LEASE_TTL)))
    }

    pub(crate) fn leased_chats(&self, held: &[String]) -> Result<Vec<String>> {
        let mut leases = self.leases()?;
        let leases = leases.get();
        Self::expire_turn_leases(leases, held);
        Ok(leases.turns.keys().cloned().collect())
    }

    pub fn claim_chat_turn(
        &self,
        chat_session_id: &str,
        token: &str,
        held: &[String],
    ) -> Result<bool> {
        self.clear_stale_data_dir_move_lease()?;
        let leased: Vec<String> = self.leases()?.get().turns.keys().cloned().collect();
        let existing: Vec<String> = chat_sessions::table
            .filter(chat_sessions::id.eq_any(&leased))
            .select(chat_sessions::id)
            .load(&mut *self.conn())?;
        let mut leases = self.leases()?;
        let leases = leases.get();
        leases.turns.retain(|chat, _| existing.contains(chat));
        Self::expire_turn_leases(leases, held);
        if leases.data_dir_move.is_some() || leases.turns.contains_key(chat_session_id) {
            return Ok(false);
        }
        leases.turns.insert(
            chat_session_id.to_owned(),
            Lease {
                token: token.to_owned(),
                heartbeat: Instant::now(),
            },
        );
        Ok(true)
    }

    pub fn renew_chat_turn(&self, chat_session_id: &str, token: &str) -> Result<bool> {
        let mut leases = self.leases()?;
        match leases.get().turns.get_mut(chat_session_id) {
            Some(lease) if lease.token == token => {
                lease.heartbeat = Instant::now();
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    pub fn clear_chat_turn_leases(&self) -> Result<()> {
        self.leases()?.get().turns.clear();
        Ok(())
    }

    pub fn release_chat_turn(&self, chat_session_id: &str, token: &str) -> Result<()> {
        let mut leases = self.leases()?;
        let turns = &mut leases.get().turns;
        if turns
            .get(chat_session_id)
            .is_some_and(|lease| lease.token == token)
        {
            turns.remove(chat_session_id);
        }
        Ok(())
    }

    pub fn claim_data_dir_move(&self, token: &str, held: &[String]) -> Result<bool> {
        self.clear_stale_data_dir_move_lease()?;
        let mut leases = self.leases()?;
        let leases = leases.get();
        Self::expire_turn_leases(leases, held);
        if leases.data_dir_move.is_some() || !leases.turns.is_empty() {
            return Ok(false);
        }
        leases.data_dir_move = Some(token.to_owned());
        Ok(true)
    }

    pub(super) fn clear_stale_data_dir_move_lease(&self) -> Result<()> {
        let Some(token) = self.leases()?.get().data_dir_move.clone() else {
            return Ok(());
        };
        let lock = open_lifecycle_lock_at(&data_dir_move_lock_path())?;
        let released = match lock.try_read() {
            Ok(_guard) => self.release_data_dir_move(&token),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => Ok(()),
            Err(error) => Err(error.into()),
        };
        released
    }

    pub fn release_data_dir_move(&self, token: &str) -> Result<()> {
        let mut leases = self.leases()?;
        let leases = leases.get();
        if leases.data_dir_move.as_deref() == Some(token) {
            leases.data_dir_move = None;
        }
        Ok(())
    }

    pub(super) fn data_dir_move_claimed(&self) -> Result<bool> {
        self.clear_stale_data_dir_move_lease()?;
        self.data_dir_move_lease_exists()
    }

    pub(super) fn data_dir_move_lease_exists(&self) -> Result<bool> {
        Ok(self.leases()?.get().data_dir_move.is_some())
    }

    pub(super) fn chat_subscription_claimed(&self, subscriber: &str, target: &str) -> Result<bool> {
        let mut leases = self.leases()?;
        Ok(leases
            .get()
            .subscriptions
            .get(&(subscriber.to_owned(), target.to_owned()))
            .is_some_and(|lease| !expired(lease, CHAT_SUBSCRIPTION_CLAIM_TTL)))
    }

    pub(super) fn claim_chat_subscription_lease(
        &self,
        subscriber: &str,
        target: &str,
    ) -> Result<Option<String>> {
        let mut leases = self.leases()?;
        let subscriptions = &mut leases.get().subscriptions;
        let key = (subscriber.to_owned(), target.to_owned());
        if subscriptions
            .get(&key)
            .is_some_and(|lease| !expired(lease, CHAT_SUBSCRIPTION_CLAIM_TTL))
        {
            return Ok(None);
        }
        let token = uuid::Uuid::new_v4().to_string();
        subscriptions.insert(
            key,
            Lease {
                token: token.clone(),
                heartbeat: Instant::now(),
            },
        );
        Ok(Some(token))
    }

    pub(super) fn release_chat_subscription_lease(
        &self,
        subscriber: &str,
        target: &str,
        token: &str,
    ) -> Result<bool> {
        let mut leases = self.leases()?;
        let subscriptions = &mut leases.get().subscriptions;
        let key = (subscriber.to_owned(), target.to_owned());
        if subscriptions
            .get(&key)
            .is_some_and(|lease| lease.token == token)
        {
            subscriptions.remove(&key);
            return Ok(true);
        }
        Ok(false)
    }
}
