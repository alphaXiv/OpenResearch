//! Local run store — orx's own truth for externally-executed runs.
//!
//! Mirrors the opencode model: state lives in a SQLite db beside the work
//! (`orx.db` under the data dir), and `orx up` exposes it over loopback
//! HTTP/SSE. Run logs are plain append-only files under `run-logs/<runId>.log`
//! so reading and appending them never contend on the db.
//!
//! Data dir: resolved by [`data_dir()`].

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

/// Binary size in IEC units, to three significant figures: `512 B`, `3.97 GiB`,
/// `64 MiB`. The dashboard's `fmtBytes` prints the same.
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

/// Heartbeats and claims older than this belong to an owner that is gone.
fn expired_before(ttl: std::time::Duration) -> i64 {
    now_ms() - crate::config::paced(ttl).as_millis() as i64
}

/// Lock wait budget for opening the store and for each later SQLite statement.
pub(crate) const BUSY_TIMEOUT: Duration = Duration::from_millis(5000);

pub(crate) fn is_db_locked(error: &crate::error::Error) -> bool {
    error
        .downcast_ref::<rusqlite::Error>()
        .and_then(rusqlite::Error::sqlite_error_code)
        == Some(rusqlite::ErrorCode::DatabaseBusy)
}

pub struct Store {
    conn: Connection,
    data_dir: PathBuf,
    data_dir_move_lock_path: PathBuf,
}

impl Store {
    /// Open (creating dirs/schema as needed). WAL so the supervise writers and
    /// the serve readers never block each other.
    pub fn open() -> Result<Self> {
        Self::open_at_with_move_lock(data_dir(), data_dir_move_lock_path(), BUSY_TIMEOUT)
    }

    /// Open a store rooted at an explicit directory, bypassing `data_dir()`
    /// resolution.
    pub fn open_at(dir: PathBuf) -> Result<Self> {
        let move_lock_path = dir.join(".orx-data-dir-move.lock");
        Self::open_at_with_move_lock(dir, move_lock_path, BUSY_TIMEOUT)
    }

    /// Opens the store for a command that only reads it. Where the store cannot be
    /// written, as in a sandboxed agent, it opens read-only and applies no schema;
    /// elsewhere it opens as `open` does, so a newer reader still finds its columns.
    pub fn open_for_reading() -> Result<Self> {
        Self::open_for_reading_within(BUSY_TIMEOUT)
    }

    /// Open like `open_for_reading`, but cap SQLite's lock wait — `orx exp wait`
    /// shrinks this to its deadline so one blocked open can't overshoot it.
    pub fn open_for_reading_within(busy_timeout: Duration) -> Result<Self> {
        let dir = data_dir();
        let db = dir.join("orx.db");
        let exists = db
            .try_exists()
            .with_context(|| format!("Could not read {}", db.display()))?;
        let writable =
            || Self::open_at_with_move_lock(data_dir(), data_dir_move_lock_path(), busy_timeout);
        if !exists {
            return writable();
        }
        // SQLite opens a file it may not write read-only.
        let conn = Connection::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
            .with_context(|| format!("Could not open {}", db.display()))?;
        if !conn.is_readonly(rusqlite::DatabaseName::Main)? {
            drop(conn);
            return writable();
        }
        conn.busy_timeout(busy_timeout)?;
        check_reader_floor(&conn)?;
        Ok(Self {
            conn,
            data_dir: dir,
            data_dir_move_lock_path: data_dir_move_lock_path(),
        })
    }

    /// Read the store without acquiring its WAL write lock, creating it first if it doesn't exist.
    pub(crate) fn open_read_only(dir: PathBuf) -> Result<Self> {
        let db = dir.join("orx.db");
        let exists = db
            .try_exists()
            .with_context(|| format!("Could not read {}", db.display()))?;
        if !exists {
            return Self::open_at_with_move_lock(dir, data_dir_move_lock_path(), BUSY_TIMEOUT);
        }
        let conn = Connection::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .with_context(|| format!("Could not open {}", db.display()))?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        check_reader_floor(&conn)?;
        Ok(Self {
            conn,
            data_dir: dir,
            data_dir_move_lock_path: data_dir_move_lock_path(),
        })
    }

    /// Short write transaction over this connection; rolls back when dropped
    /// without `commit()`. Finish it before I/O on any other connection.
    /// Immediate so read-then-write callers wait on `busy_timeout` instead of failing on upgrade.
    pub fn begin(&self) -> Result<rusqlite::Transaction<'_>> {
        self.begin_immediate()
    }

    /// `begin` that takes the write lock up front, so a check made inside it
    /// cannot be raced by another writer between the check and the insert.
    pub fn begin_immediate(&self) -> Result<rusqlite::Transaction<'_>> {
        Ok(rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?)
    }

    /// Coalesce the WAL back into the main `orx.db` file and truncate it, so a
    /// filesystem-level copy of `orx.db` alone captures all committed data.
    /// Best-effort — used before relocating the data dir. Errors are returned so
    /// the caller can decide, but a busy checkpoint is non-fatal (the WAL sidecar
    /// gets copied too when present).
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
