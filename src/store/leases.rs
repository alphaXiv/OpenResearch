use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::data_dir::data_dir_move_lock_path;
use super::data_dir::open_lifecycle_lock_at;
use super::Store;
use crate::error::Result;

pub(crate) const CHAT_TURN_LEASE_TTL: Duration = Duration::from_secs(60);
const CHAT_SUBSCRIPTION_CLAIM_TTL: Duration = Duration::from_secs(60);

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

static LEASES: LazyLock<Mutex<HashMap<PathBuf, Leases>>> = LazyLock::new(Mutex::default);

fn expired(lease: &Lease, ttl: Duration) -> bool {
    lease.heartbeat.elapsed() > crate::config::paced(ttl)
}

fn expire_turn_leases(leases: &mut Leases, held: &[String]) {
    leases
        .turns
        .retain(|_, lease| !expired(lease, CHAT_TURN_LEASE_TTL) || held.contains(&lease.token));
}

fn leases_at<T>(data_dir: &Path, read: impl FnOnce(&mut Leases) -> T) -> T {
    let mut all = LEASES.lock().unwrap_or_else(PoisonError::into_inner);
    read(all.entry(data_dir.to_path_buf()).or_default())
}

impl Store {
    fn leases<T>(&self, read: impl FnOnce(&mut Leases) -> T) -> T {
        leases_at(&self.data_dir, read)
    }

    pub fn chat_turn_leased(&self, chat_session_id: &str) -> bool {
        self.leases(|leases| {
            leases
                .turns
                .get(chat_session_id)
                .is_some_and(|lease| !expired(lease, CHAT_TURN_LEASE_TTL))
        })
    }

    pub(super) fn leased_chats(&self, held: &[String]) -> Vec<String> {
        self.leases(|leases| {
            expire_turn_leases(leases, held);
            leases.turns.keys().cloned().collect()
        })
    }

    pub fn claim_chat_turn(
        &self,
        chat_session_id: &str,
        token: &str,
        held: &[String],
    ) -> Result<bool> {
        self.clear_stale_data_dir_move_lease()?;
        Ok(self.leases(|leases| {
            expire_turn_leases(leases, held);
            if leases.data_dir_move.is_some() || leases.turns.contains_key(chat_session_id) {
                return false;
            }
            leases.turns.insert(
                chat_session_id.to_owned(),
                Lease {
                    token: token.to_owned(),
                    heartbeat: Instant::now(),
                },
            );
            true
        }))
    }

    pub fn renew_chat_turn(&self, chat_session_id: &str, token: &str) -> bool {
        self.leases(|leases| match leases.turns.get_mut(chat_session_id) {
            Some(lease) if lease.token == token => {
                lease.heartbeat = Instant::now();
                true
            }
            _ => false,
        })
    }

    pub(super) fn drop_chat_turn_leases(&self, chats: &[String]) {
        self.leases(|leases| leases.turns.retain(|chat, _| !chats.contains(chat)))
    }

    pub fn release_chat_turn(data_dir: &Path, chat_session_id: &str, token: &str) {
        leases_at(data_dir, |leases| {
            if leases
                .turns
                .get(chat_session_id)
                .is_some_and(|lease| lease.token == token)
            {
                leases.turns.remove(chat_session_id);
            }
        })
    }

    pub fn claim_data_dir_move(&self, token: &str, held: &[String]) -> Result<bool> {
        self.clear_stale_data_dir_move_lease()?;
        Ok(self.leases(|leases| {
            expire_turn_leases(leases, held);
            if leases.data_dir_move.is_some() || !leases.turns.is_empty() {
                return false;
            }
            leases.data_dir_move = Some(token.to_owned());
            true
        }))
    }

    fn clear_stale_data_dir_move_lease(&self) -> Result<()> {
        let Some(token) = self.leases(|leases| leases.data_dir_move.clone()) else {
            return Ok(());
        };
        let lock = open_lifecycle_lock_at(&data_dir_move_lock_path())?;
        let released = match lock.try_read() {
            Ok(_guard) => {
                Self::release_data_dir_move(&self.data_dir, &token);
                Ok(())
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => Ok(()),
            Err(error) => Err(error.into()),
        };
        released
    }

    pub fn release_data_dir_move(data_dir: &Path, token: &str) {
        leases_at(data_dir, |leases| {
            if leases.data_dir_move.as_deref() == Some(token) {
                leases.data_dir_move = None;
            }
        })
    }

    pub(super) fn data_dir_move_claimed(&self) -> Result<bool> {
        self.clear_stale_data_dir_move_lease()?;
        Ok(self.data_dir_move_lease_exists())
    }

    fn data_dir_move_lease_exists(&self) -> bool {
        self.leases(|leases| leases.data_dir_move.is_some())
    }

    pub(super) fn hold_off_data_dir_move(&self) -> Result<Option<crate::file_lock::FileLock>> {
        if self.data_dir_move_claimed()? {
            return Ok(None);
        }
        let hold = open_lifecycle_lock_at(&data_dir_move_lock_path())?.into_inner();
        match hold.try_lock_shared() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => return Ok(None),
            Err(std::fs::TryLockError::Error(error)) => return Err(error.into()),
        }
        let hold = crate::file_lock::FileLock::new(hold);
        Ok((!self.data_dir_move_lease_exists()).then_some(hold))
    }

    pub(super) fn chat_subscription_claimed(&self, subscriber: &str, target: &str) -> bool {
        self.leases(|leases| {
            leases
                .subscriptions
                .get(&(subscriber.to_owned(), target.to_owned()))
                .is_some_and(|lease| !expired(lease, CHAT_SUBSCRIPTION_CLAIM_TTL))
        })
    }

    pub(super) fn claim_chat_subscription_lease(
        &self,
        subscriber: &str,
        target: &str,
    ) -> Option<String> {
        self.leases(|leases| {
            let key = (subscriber.to_owned(), target.to_owned());
            if leases
                .subscriptions
                .get(&key)
                .is_some_and(|lease| !expired(lease, CHAT_SUBSCRIPTION_CLAIM_TTL))
            {
                return None;
            }
            let token = uuid::Uuid::new_v4().to_string();
            leases.subscriptions.insert(
                key,
                Lease {
                    token: token.clone(),
                    heartbeat: Instant::now(),
                },
            );
            Some(token)
        })
    }

    pub(super) fn release_chat_subscription_lease(
        &self,
        subscriber: &str,
        target: &str,
        token: &str,
    ) -> bool {
        self.leases(|leases| {
            let key = (subscriber.to_owned(), target.to_owned());
            let held = leases
                .subscriptions
                .get(&key)
                .is_some_and(|lease| lease.token == token);
            if held {
                leases.subscriptions.remove(&key);
            }
            held
        })
    }
}
