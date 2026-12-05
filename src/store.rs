mod acp;
mod artifacts;
mod chat_turns;
mod chats;
mod collections;
mod costs;
mod data_dir;
mod engine;
mod env;
mod flags;
mod notices;
mod projects;
mod report;
mod run_monitor;
mod runs;
mod schema;
pub(crate) mod search;
mod swarm;
mod telemetry;
mod ui_state;
mod usage_limits;
mod watch;
pub(crate) use artifacts::*;
pub(crate) use chat_turns::*;
pub(crate) use chats::*;
pub(crate) use collections::*;
pub(crate) use costs::{BilledRun, Per, Quote};
pub(crate) use data_dir::*;
pub(crate) use engine::*;
pub(crate) use env::ProjectEnvVar;
pub(crate) use flags::{
    flag_ask_dedupe, Chosen, FlagChoice, FlagEvent, FlagNotice, NewFlag, Raise,
    FLAG_DELIVERY_UNCONFIRMED, WATCH_FLAG,
};
pub(crate) use notices::*;
pub(crate) use projects::*;
pub(crate) use report::{ChatReport, ReportOutcome, ReportTaken};
pub(crate) use runs::*;
use schema::*;
pub use swarm::{
    StoredSwarm, StoredSwarmMember, StoredSwarmPost, SwarmAgentConfig, SwarmConfig, SwarmPostMeta,
    SwarmProvider,
};
pub(crate) use telemetry::{Cost, InvocationIdentity, SampleCost, TokenUsage};
pub(crate) use ui_state::*;
pub(crate) use usage_limits::UsageLimit;
pub(crate) use watch::{LookResult, WatchCount, WatchLook, WatchLookRun};

use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::error::{anyhow, Context, Result};
use crate::local::model::{LocalExperiment, LocalProject};
use crate::workspace_state::{GlobalWorkspaceState, WorkspaceState};

pub fn human_bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut size = n as f64;
    let mut unit = 0;
    // 1023.5 rather than 1024, so a size that rounds up reads `1 MiB`, not `1024 KiB`.
    while size >= 1023.5 && unit < UNITS.len() - 1 {
        size /= 1024.0;
        unit += 1;
    }

    let digits = if unit == 0 || size >= 100.0 {
        0
    } else if size >= 10.0 {
        1
    } else {
        2
    };
    let number = format!("{size:.digits$}");
    let number = if digits > 0 {
        number.trim_end_matches('0').trim_end_matches('.')
    } else {
        &number
    };
    format!("{number} {}", UNITS[unit])
}

fn expired_before(ttl: std::time::Duration) -> i64 {
    now_ms() - crate::config::paced(ttl).as_millis() as i64
}

pub(crate) const BUSY_TIMEOUT: Duration = Duration::from_millis(5000);

pub(crate) fn is_db_locked(error: &crate::error::Error) -> bool {
    error
        .downcast_ref::<rusqlite::Error>()
        .and_then(rusqlite::Error::sqlite_error_code)
        == Some(rusqlite::ErrorCode::DatabaseBusy)
}

static OWNERS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub(crate) struct OwnerClaim(());

impl Drop for OwnerClaim {
    fn drop(&mut self) {
        OWNERS.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

#[must_use = "the process owns the store only while the claim is held"]
pub(crate) fn claim_owner() -> OwnerClaim {
    OWNERS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    OwnerClaim(())
}

pub(crate) fn is_owner() -> bool {
    OWNERS.load(std::sync::atomic::Ordering::SeqCst) > 0
}

fn require_owner() -> Result<()> {
    if is_owner() {
        return Ok(());
    }
    Err(anyhow!(
        "internal: only `orx up` opens the store; this command must ask it through the API"
    ))
}

pub struct Store {
    conn: Connection,
    data_dir: PathBuf,
}

impl Store {
    pub fn open() -> Result<Self> {
        Self::open_at(data_dir())
    }

    pub(crate) fn open_read_only(dir: PathBuf) -> Result<Self> {
        require_owner()?;
        let db = dir.join("orx.db");
        let exists = db
            .try_exists()
            .with_context(|| format!("Could not read {}", db.display()))?;
        if !exists {
            return Self::open_at(dir);
        }
        let conn = Connection::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .with_context(|| format!("Could not open {}", db.display()))?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        check_reader_floor(&conn)?;
        Ok(Self {
            conn,
            data_dir: dir,
        })
    }

    pub fn begin(&self) -> Result<rusqlite::Transaction<'_>> {
        self.begin_immediate()
    }

    pub fn begin_immediate(&self) -> Result<rusqlite::Transaction<'_>> {
        Ok(rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?)
    }

    pub fn checkpoint(&self) -> Result<()> {
        self.conn
            .pragma_update(None, "wal_checkpoint", "TRUNCATE")?;
        Ok(())
    }
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
