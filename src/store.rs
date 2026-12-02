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
#[cfg(test)]
pub(crate) use report::NOTES_KEPT;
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

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Makes the store look set up by another build, as every store an older orx wrote does,
    /// so the next open sets it up again.
    pub(crate) fn set_up_by_another_build(data_dir: &Path) {
        Connection::open(data_dir.join("orx.db"))
            .unwrap()
            .execute("DELETE FROM store_metadata WHERE key = 'schema'", [])
            .unwrap();
    }

    pub(super) fn engine_fixture() -> (PathBuf, Store) {
        let dir = std::env::temp_dir().join(format!("orx-engine-store-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let conn = Connection::open(dir.join("orx.db")).unwrap();
        conn.execute_batch(include_str!("../tests/fixtures/store-0.2.22.sql"))
            .unwrap();
        assert!(conn.prepare("SELECT contact FROM runs").is_err());
        drop(conn);
        let store = Store::open_at(dir.clone()).unwrap();
        (dir, store)
    }

    pub(super) fn project_with_run_artifacts(
        store: &Store,
        project: &str,
        run: &str,
        digest: &str,
    ) {
        let repo = store.data_dir.join(format!("repo-{project}"));
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(repo.join("keep"), "repository").unwrap();
        store.conn.execute(
            "INSERT INTO local_projects (id, name, slug, github_owner, github_repo, repo_path, created_at, updated_at)
             VALUES (?1, ?1, ?1, '', '', ?2, 1, 1)",
            params![project, repo.to_string_lossy()],
        ).unwrap();
        let descriptor = serde_json::json!({
            "kind": "local_job", "sourceDigest": digest,
            "jobId": repo, "sourcePath": repo.join("keep"),
        });
        store.conn.execute(
            "INSERT INTO runs (id, experiment_id, project_id, status, backend_json, created_at, updated_at)
             VALUES (?1, 'experiment', ?2, 'done', ?3, 1, 1)",
            params![run, project, descriptor.to_string()],
        ).unwrap();
        for path in [
            store
                .data_dir
                .join("local-runs")
                .join(run)
                .join("repo/output"),
            store.data_dir.join("run-logs").join(format!("{run}.log")),
            store
                .data_dir
                .join("submission-handles")
                .join(format!("{run}.json")),
            store
                .data_dir
                .join("source-snapshots")
                .join(format!("{digest}.tar")),
            store
                .data_dir
                .join("source-snapshots")
                .join(format!("{digest}.hf/payload")),
        ] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "artifact").unwrap();
        }
        std::fs::write(
            store
                .data_dir
                .join("submission-handles")
                .join(format!("{run}.json")),
            descriptor.to_string(),
        )
        .unwrap();
    }

    pub(super) fn shown_ids(store: &Store, chat: &str) -> Vec<String> {
        store
            .chat_shown_runs()
            .unwrap()
            .into_iter()
            .filter(|row| row.session_id == chat)
            .map(|row| row.run.id)
            .collect()
    }

    impl Store {
        pub(crate) fn conn_execute_for_tests(&self, sql: &str) {
            self.conn.execute(sql, []).unwrap();
        }

        /// A chat of `harness`.
        pub(crate) fn put_chat_session(&self, id: &str, harness: &str) {
            self.create_chat_session(&StoredChatSession {
                profile_id: None,
                id: id.into(),
                project_id: "project".into(),
                harness: harness.into(),
                native_session_id: None,
                native_fork_at: None,
                title: None,
                title_source: None,
                model: None,
                service_tier: None,
                permission_mode: None,
                plan_mode: false,
                plan_reset_pending: false,
                reasoning_level: None,
                archived: false,
                context_usage_json: None,
                bootstrap_context: None,
                goal: None,
                active_leaf_id: None,
                side_parent_session_id: None,
                side_parent_leaf_id: None,
                created_at: 1,
                updated_at: 1,
            })
            .unwrap();
        }

        /// A turn of `chat` in `state`, as the chat's own writer leaves it.
        pub(crate) fn put_chat_turn(&self, chat: &str, id: &str, state: &str, created_at: i64) {
            self.conn
                .execute(
                    "INSERT INTO chat_turns (id, session_id, assistant_message_id, client_turn_id,
                         request_hash, prepared_input, settings_json, state, delivery_state,
                         created_at, updated_at)
                     VALUES (?1, ?2, ?1, ?1, '', '', '{}', ?3, 'sent', ?4, ?4)",
                    params![id, chat, state, created_at],
                )
                .unwrap();
        }

        /// Moves a run to `status` as its lifecycle would, without the rest of a commit.
        pub(crate) fn set_run_status(&self, run_id: &str, status: &str) {
            self.conn
                .execute(
                    "UPDATE runs SET status = ?2, updated_at = updated_at + 1 WHERE id = ?1",
                    params![run_id, status],
                )
                .unwrap();
        }

        /// The rules a run was launched with, as `orx exp run` freezes them.
        pub(crate) fn set_run_monitor_config(&self, run_id: &str, config: Option<&str>) {
            self.conn
                .execute(
                    "UPDATE runs SET monitor_config_json = ?2 WHERE id = ?1",
                    params![run_id, config],
                )
                .unwrap();
        }

        /// As a newer orx might have stored it.
        pub(crate) fn put_run_monitor_state(&self, run_id: &str, state: &serde_json::Value) {
            self.conn
                .execute(
                    "INSERT OR REPLACE INTO run_monitor_state (run_id, state_json) VALUES (?1, ?2)",
                    params![run_id, state.to_string()],
                )
                .unwrap();
        }
    }

    pub(super) fn chat_turn_fixture(id: &str, client_turn_id: &str) -> StoredChatTurn {
        StoredChatTurn {
            id: id.into(),
            session_id: "chat_1".into(),
            user_message_id: Some(format!("msg_{id}")),
            assistant_message_id: format!("assistant_{id}"),
            client_turn_id: client_turn_id.into(),
            request_hash: "hash-a".into(),
            prepared_input: "prepared".into(),
            flag_input: None,
            settings_json: "{}".into(),
            state: "preparing".into(),
            delivery_state: "not_sent".into(),
            attempt_count: 0,
            next_retry_at: None,
            error_kind: None,
            error_message: None,
            recovery_action: None,
            recovered_by_turn_id: None,
            created_at: 2,
            updated_at: 2,
        }
    }

    pub(crate) fn local_project_fixture(id: &str) -> LocalProject {
        LocalProject {
            id: id.into(),
            name: id.into(),
            slug: id.into(),
            github_owner: String::new(),
            github_repo: String::new(),
            github_sync_enabled: false,
            baseline_branch: "main".into(),
            repo_path: std::env::temp_dir().join(id).to_string_lossy().into_owned(),
            run_command: None,
            paper_id: None,
            icon: None,
            proposal: None,
            created_at: 1,
            updated_at: 1,
        }
    }

    pub(crate) fn chat_session_fixture(id: &str) -> StoredChatSession {
        StoredChatSession {
            profile_id: None,
            id: id.into(),
            project_id: "proj_1".into(),
            harness: "claude-code".into(),
            native_session_id: None,
            native_fork_at: None,
            title: None,
            title_source: None,
            model: None,
            service_tier: None,
            permission_mode: None,
            plan_mode: false,
            plan_reset_pending: false,
            reasoning_level: None,
            archived: false,
            context_usage_json: None,
            bootstrap_context: None,
            goal: None,
            active_leaf_id: None,
            side_parent_session_id: None,
            side_parent_leaf_id: None,
            created_at: 1,
            updated_at: 1,
        }
    }

    pub(crate) fn run_fixture(id: &str, status: &str, chat_session_id: Option<&str>) -> StoredRun {
        StoredRun {
            id: id.into(),
            experiment_id: "exp_1".into(),
            project_id: "proj_1".into(),
            status: status.into(),
            backend_json: "{}".into(),
            command: "echo hi".into(),
            created_at: 1,
            updated_at: 1,
            ended_at: None,
            exit_code: None,
            commit_sha: None,
            result_markdown: None,
            cancel_requested: false,
            cancel_reason: None,
            chat_session_id: chat_session_id.map(str::to_string),
        }
    }

    pub(super) fn experiment_fixture(id: &str, chat_session_id: Option<&str>) -> LocalExperiment {
        LocalExperiment {
            id: id.into(),
            project_id: "proj_1".into(),
            parent_experiment_id: None,
            slug: format!("exp-{id}"),
            branch_name: format!("orx/exp-{id}"),
            title: None,
            description: None,
            run_command: "echo hi".into(),
            agent_status: "idle".into(),
            created_at: 1,
            updated_at: 1,
            chat_session_id: chat_session_id.map(str::to_string),
            archived: false,
        }
    }

    #[test]
    fn a_read_only_store_counts_runs_while_a_writer_holds_the_lock() {
        let dir = crate::local::git::TemporaryDirectory::new("orx-read-only-store").unwrap();
        let writer = Store::open_at(dir.path().to_path_buf()).unwrap();
        writer.conn.execute_batch("BEGIN IMMEDIATE").unwrap();

        let started = std::time::Instant::now();
        let reader = Store::open_read_only(dir.path().to_path_buf()).unwrap();
        assert_eq!(reader.count_active_runs().unwrap(), 0);
        assert!(started.elapsed() < BUSY_TIMEOUT);
    }

    #[test]
    fn begin_waits_for_concurrent_writer_instead_of_failing_on_upgrade() {
        let dir = crate::local::git::TemporaryDirectory::new("orx-begin-immediate").unwrap();
        let store = Store::open_at(dir.path().to_path_buf()).unwrap();
        store.put_chat_session("chat", "claude-code");
        let exec = "exec-1";
        store.begin_usage_execution(exec, "chat", "turn-1").unwrap();

        let holder = Store::open_at(dir.path().to_path_buf()).unwrap();
        let tx = holder.begin().unwrap();
        tx.execute(
            "UPDATE chat_sessions SET updated_at = updated_at + 1 WHERE id = 'chat'",
            [],
        )
        .unwrap();

        static GATE: std::sync::Mutex<
            Option<(std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>)>,
        > = std::sync::Mutex::new(None);
        let (busy_tx, busy_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        *GATE.lock().unwrap() = Some((busy_tx, release_rx));
        fn on_busy(_: i32) -> bool {
            let Some((busy_tx, release_rx)) = GATE.lock().unwrap().take() else {
                return false;
            };
            let _ = busy_tx.send(());
            release_rx.recv_timeout(BUSY_TIMEOUT).is_ok()
        }

        let dir_path = dir.path().to_path_buf();
        let waiter = std::thread::spawn(move || {
            let s = Store::open_at(dir_path).unwrap();
            s.conn.busy_handler(Some(on_busy)).unwrap();
            s.replace_native_usage_aggregate(
                exec,
                "native:",
                "claude-code",
                "scope",
                &[(
                    "opus".into(),
                    None,
                    TokenUsage {
                        input_tokens: Some(100),
                        output_tokens: Some(50),
                        ..Default::default()
                    },
                    None,
                )],
            )
        });

        busy_rx.recv_timeout(BUSY_TIMEOUT).expect(
            "BEGIN IMMEDIATE must hit SQLite's busy handler while holder owns the write lock",
        );
        tx.commit().unwrap();
        let _ = release_tx.send(());
        waiter.join().unwrap().unwrap();
    }
}
