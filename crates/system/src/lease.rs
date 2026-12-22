use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::error::{anyhow, Result};
use crate::lock::data_dir_move_lock_path;
use crate::lock::open_lifecycle_lock_at;

pub const CHAT_TURN_LEASE_TTL: Duration = Duration::from_secs(60);
const CHAT_SUBSCRIPTION_CLAIM_TTL: Duration = Duration::from_secs(60);

struct Held {
    token: String,
    heartbeat: Instant,
}

#[derive(Default)]
struct Table {
    turns: HashMap<String, Held>,
    data_dir_move: Option<String>,
    subscriptions: HashMap<(String, String), Held>,
}

fn expired(lease: &Held, ttl: Duration) -> bool {
    lease.heartbeat.elapsed() > crate::clock::paced(ttl)
}

fn expire_turn_leases(leases: &mut Table, held: &[String]) {
    leases
        .turns
        .retain(|_, lease| !expired(lease, CHAT_TURN_LEASE_TTL) || held.contains(&lease.token));
}

#[derive(Clone, Default)]
pub struct Leases(Arc<Mutex<HashMap<PathBuf, Table>>>);

impl Leases {
    pub fn at<'a>(&'a self, data_dir: &'a Path) -> DataDirLeases<'a> {
        DataDirLeases {
            table: self,
            data_dir,
        }
    }
}

pub struct DataDirLeases<'a> {
    table: &'a Leases,
    data_dir: &'a Path,
}

impl DataDirLeases<'_> {
    fn leases<T>(&self, read: impl FnOnce(&mut Table) -> T) -> Result<T> {
        let mut all = self
            .table
            .0
            .lock()
            .map_err(|_| anyhow!("internal: the chat lease table was poisoned by a panic"))?;
        Ok(read(all.entry(self.data_dir.to_path_buf()).or_default()))
    }

    pub fn chat_turn_leased(&self, chat_session_id: &str) -> Result<bool> {
        self.leases(|leases| {
            leases
                .turns
                .get(chat_session_id)
                .is_some_and(|lease| !expired(lease, CHAT_TURN_LEASE_TTL))
        })
    }

    pub fn leased_chats(&self, held: &[String]) -> Result<Vec<String>> {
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
        self.leases(|leases| {
            expire_turn_leases(leases, held);
            if leases.data_dir_move.is_some() || leases.turns.contains_key(chat_session_id) {
                return false;
            }
            leases.turns.insert(
                chat_session_id.to_owned(),
                Held {
                    token: token.to_owned(),
                    heartbeat: Instant::now(),
                },
            );
            true
        })
    }

    pub fn renew_chat_turn(&self, chat_session_id: &str, token: &str) -> Result<bool> {
        self.leases(|leases| match leases.turns.get_mut(chat_session_id) {
            Some(lease) if lease.token == token => {
                lease.heartbeat = Instant::now();
                true
            }
            _ => false,
        })
    }

    pub fn drop_chat_turn_leases(&self, chats: &[String]) -> Result<()> {
        self.leases(|leases| leases.turns.retain(|chat, _| !chats.contains(chat)))
    }

    pub fn release_chat_turn(&self, chat_session_id: &str, token: &str) -> Result<()> {
        self.leases(|leases| {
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
        self.leases(|leases| {
            expire_turn_leases(leases, held);
            if leases.data_dir_move.is_some() || !leases.turns.is_empty() {
                return false;
            }
            leases.data_dir_move = Some(token.to_owned());
            true
        })
    }

    fn clear_stale_data_dir_move_lease(&self) -> Result<()> {
        let Some(token) = self.leases(|leases| leases.data_dir_move.clone())? else {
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
        self.leases(|leases| {
            if leases.data_dir_move.as_deref() == Some(token) {
                leases.data_dir_move = None;
            }
        })
    }

    pub fn data_dir_move_claimed(&self) -> Result<bool> {
        self.clear_stale_data_dir_move_lease()?;
        self.data_dir_move_lease_exists()
    }

    fn data_dir_move_lease_exists(&self) -> Result<bool> {
        self.leases(|leases| leases.data_dir_move.is_some())
    }

    pub fn hold_off_data_dir_move(&self) -> Result<Option<crate::lock::FileLock>> {
        if self.data_dir_move_claimed()? {
            return Ok(None);
        }
        let hold = open_lifecycle_lock_at(&data_dir_move_lock_path())?.into_inner();
        match hold.try_lock_shared() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => return Ok(None),
            Err(std::fs::TryLockError::Error(error)) => return Err(error.into()),
        }
        let hold = crate::lock::FileLock::new(hold);
        Ok((!self.data_dir_move_lease_exists()?).then_some(hold))
    }

    pub fn chat_subscription_claimed(&self, subscriber: &str, target: &str) -> Result<bool> {
        self.leases(|leases| {
            leases
                .subscriptions
                .get(&(subscriber.to_owned(), target.to_owned()))
                .is_some_and(|lease| !expired(lease, CHAT_SUBSCRIPTION_CLAIM_TTL))
        })
    }

    pub fn claim_chat_subscription_lease(
        &self,
        subscriber: &str,
        target: &str,
    ) -> Result<Option<String>> {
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
                Held {
                    token: token.clone(),
                    heartbeat: Instant::now(),
                },
            );
            Some(token)
        })
    }

    pub fn release_chat_subscription_lease(
        &self,
        subscriber: &str,
        target: &str,
        token: &str,
    ) -> Result<bool> {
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
