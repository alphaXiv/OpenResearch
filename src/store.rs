mod acp;
mod costs;
mod env;
mod flags;
mod report;
pub(crate) mod search;
mod swarm;
mod telemetry;
mod usage_limits;
mod watch;
pub(crate) use costs::{BilledRun, Per, Quote};
pub(crate) use env::ProjectEnvVar;
pub(crate) use flags::{
    flag_ask_dedupe, Chosen, FlagChoice, FlagEvent, FlagNotice, NewFlag, Raise,
    FLAG_DELIVERY_UNCONFIRMED, WATCH_FLAG,
};
pub(crate) use report::{ChatReport, ReportOutcome, ReportTaken};
pub use swarm::{
    StoredSwarm, StoredSwarmMember, StoredSwarmPost, SwarmAgentConfig, SwarmConfig, SwarmPostMeta,
    SwarmProvider,
};
pub(crate) use telemetry::{Cost, InvocationIdentity, SampleCost, TokenUsage};
pub(crate) use usage_limits::UsageLimit;
pub(crate) use watch::{LookResult, WatchCount, WatchLook, WatchLookRun};

use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::error::{anyhow, Context, Result};
use crate::local::model::{LocalExperiment, LocalProject};
use crate::workspace_state::{GlobalWorkspaceState, WorkspaceState};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionExperiment {
    pub experiment: LocalExperiment,
    pub project_name: String,
    pub current_run: Option<StoredRun>,
}

pub fn data_dir() -> PathBuf {
    if let Some(dir) = data_dir_override() {
        return dir;
    }
    if let Some(dir) = crate::config::settings_data_dir() {
        return dir;
    }
    xdg_default_data_dir()
}

pub(crate) fn open_lifecycle_lock() -> Result<fd_lock::RwLock<std::fs::File>> {
    open_lifecycle_lock_in(&crate::config::config_dir())
}

/// The legacy `orx.lifecycle.lock` stays a hard link to this lock, so binaries that know only
/// that path contend on the same file.
pub(crate) fn open_lifecycle_lock_in(config_dir: &Path) -> Result<fd_lock::RwLock<std::fs::File>> {
    let path = lifecycle_lock_path_in(config_dir);
    let legacy = config_dir.join("orx.lifecycle.lock");
    if !path.exists() {
        drop(open_lifecycle_lock_at(&legacy)?);
        if std::fs::create_dir_all(path.parent().unwrap()).is_err() {
            return open_lifecycle_lock_at(&legacy);
        }
        match std::fs::hard_link(&legacy, &path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => return open_lifecycle_lock_at(&legacy),
        }
    }
    if !same_file::is_same_file(&legacy, &path)? {
        return Err(anyhow!(
            "Lifecycle lock paths differ; refusing to run without a shared lock"
        ));
    }
    open_lifecycle_lock_at(&path)
}

pub(crate) fn lifecycle_lock_path_in(config_dir: &Path) -> PathBuf {
    config_dir.join("locks/orx.lifecycle.lock")
}

pub(crate) fn open_lifecycle_lock_at(
    path: &std::path::Path,
) -> Result<fd_lock::RwLock<std::fs::File>> {
    if let Some(parent) = path.parent() {
        crate::paths::create_dir_all(parent)?;
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .with_context(|| format!("Could not open {}", path.display()))?;
    Ok(fd_lock::RwLock::new(file))
}

fn data_dir_move_lock_path() -> PathBuf {
    crate::config::config_dir().join("orx.data-dir-move.lock")
}

pub(crate) struct DataDirMoveLock {
    release: Option<std::sync::mpsc::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for DataDirMoveLock {
    fn drop(&mut self) {
        self.release.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn acquire_data_dir_lock(path: PathBuf, exclusive: bool) -> Result<DataDirMoveLock> {
    let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(1);
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let thread = std::thread::spawn(move || {
        let result = (|| -> Result<()> {
            let mut lock = open_lifecycle_lock_at(&path)?;
            let wait = || -> Result<()> {
                ready_tx
                    .send(Ok(()))
                    .map_err(|_| anyhow!("data-directory move lock receiver closed"))?;
                let _ = release_rx.recv();
                Ok(())
            };
            if exclusive {
                let _guard = lock.try_write()?;
                wait()
            } else {
                let _guard = lock.try_read()?;
                wait()
            }
        })();
        if let Err(error) = result {
            let _ = ready_tx.send(Err(error.to_string()));
        }
    });
    match ready_rx.recv() {
        Ok(Ok(())) => Ok(DataDirMoveLock {
            release: Some(release_tx),
            thread: Some(thread),
        }),
        Ok(Err(error)) => {
            let _ = thread.join();
            Err(anyhow!(error))
        }
        Err(_) => {
            let _ = thread.join();
            Err(anyhow!("data-directory move lock thread exited"))
        }
    }
}

pub(crate) fn acquire_data_dir_move_lock() -> Result<DataDirMoveLock> {
    acquire_data_dir_lock(data_dir_move_lock_path(), true)
}

pub(crate) fn acquire_data_dir_read_lock() -> Result<DataDirMoveLock> {
    acquire_data_dir_lock(data_dir_move_lock_path(), false)
}

fn data_dir_override() -> Option<PathBuf> {
    crate::config::env_path("ORX_DATA_DIR")
}

fn xdg_default_data_dir() -> PathBuf {
    let base = crate::config::env_path("XDG_DATA_HOME").unwrap_or_else(|| {
        crate::config::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".local")
            .join("share")
    });
    base.join("openresearch")
}

pub fn default_data_dir() -> PathBuf {
    if let Some(dir) = data_dir_override() {
        return dir;
    }
    xdg_default_data_dir()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DataDirSource {
    Env,
    Config,
    Xdg,
    Default,
}

pub fn data_dir_source() -> DataDirSource {
    if data_dir_override().is_some() {
        return DataDirSource::Env;
    }
    if crate::config::settings_data_dir().is_some() {
        return DataDirSource::Config;
    }
    if crate::config::env_path("XDG_DATA_HOME").is_some() {
        return DataDirSource::Xdg;
    }
    DataDirSource::Default
}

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

pub fn log_path(data_dir: &Path, run_id: &str) -> PathBuf {
    let safe: String = run_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    data_dir.join("run-logs").join(format!("{safe}.log"))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredRun {
    pub id: String,
    pub experiment_id: String,
    pub project_id: String,
    pub status: String,
    #[serde(serialize_with = "serialize_public_backend")]
    pub backend_json: String,
    pub command: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub ended_at: Option<i64>,
    pub exit_code: Option<i64>,
    pub commit_sha: Option<String>,
    pub result_markdown: Option<String>,
    pub cancel_requested: bool,
    pub cancel_reason: Option<String>,
    pub chat_session_id: Option<String>,
}

pub(crate) struct TerminalEvidence {
    tail: String,
    last_error: Option<String>,
    signals: String,
}

pub const TERMINAL: &str = "terminal";
pub const ATTENTION: &str = "attention";
pub(crate) const INCOMPLETE_SIGNAL_NOTICE: &str = "signal-collection-incomplete";
pub(crate) const SIGNAL_AVAILABILITY_PREFIX: &str = "\n\nSignal availability: ";
const SIGNAL_COLLECTION_FAILED: &str = "'s signal collection could not finish: ";
const READ_SAVED_OUTPUT: &str = ". Read any saved output with `orx logs ";
pub const RECOVERED: &str = "recovered";
pub const NOTIFY: &str = "notify";
const TERMINAL_LOG_BYTES: u64 = 4 * 1024;
const TERMINAL_LOG_SCAN: u64 = 64 * 1024;
const TERMINAL_LOG_LINES: usize = 40;

pub struct SubmittingRun<'a> {
    pub id: &'a str,
    pub experiment_id: &'a str,
    pub project_id: &'a str,
    pub metadata: &'a crate::jobs::BackendDescriptor,
    pub command: &'a str,
    pub created_at: i64,
    pub commit_sha: Option<&'a str>,
    pub chat_session_id: Option<&'a str>,
    pub spec_digest: &'a str,
    pub launch: &'a LaunchSpec,
    pub monitor_config: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LaunchSpec {
    pub kind: String,
    pub target: Option<String>,
    pub options: serde_json::Value,
}

pub type SeenRow = (String, i64);

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NotifyCursor {
    pub ident: orx_host_proto::FileIdent,
    pub offset: u64,
    pub generation: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StopBy {
    User,
    Agent,
    Rule,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StopContext {
    pub by: StopBy,
    #[serde(skip)]
    pub at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<serde_json::Value>,
}

impl StopContext {
    pub fn by(by: StopBy) -> Self {
        Self {
            by,
            at: 0,
            reason: None,
            rule: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Contact {
    Live,
    Unreachable { since: i64, cause: String },
    NeedsAuth { since: i64, cause: String },
    Unreconciled { since: i64, detail: String },
    Stopping { since: i64, count: usize },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SubmitterIdentity {
    pub pid: u32,
    pub starttime: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SubmissionFence {
    pub taken_at: i64,
    pub submitter: Option<SubmitterIdentity>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineRunState {
    pub started_at: Option<i64>,
    pub contact: Contact,
    pub cancel_unconfirmed: Option<Vec<u32>>,
    pub waiting_reason: Option<String>,
    pub spec_digest: Option<String>,
    pub submission_attempt: u32,
    pub submission_fence: Option<SubmissionFence>,
    pub cancel_accepted_at: Option<i64>,
    pub launch: Option<LaunchSpec>,
    pub notify_cursor: Option<NotifyCursor>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunNotice {
    pub id: i64,
    pub run_id: String,
    pub chat_session_id: String,
    pub kind: String,
    pub dedupe: String,
    pub body: String,
    pub created_at: i64,
    pub client_turn_id: String,
}

impl RunNotice {
    pub(crate) fn terminal_signal_details(run: &str, reason: &str) -> String {
        let reason = reason.trim_end_matches(['.', ' ']);
        format!("{reason}\n\nAny signals already read are kept{READ_SAVED_OUTPUT}{run}`.")
    }

    pub(crate) fn signal_collection_failed(run: &str, cause: &str, kept: bool) -> String {
        let kept = if kept {
            "The signals read before then are kept"
        } else {
            "No signals were kept"
        };
        format!(
            "[orx] Run `{run}`{SIGNAL_COLLECTION_FAILED}{cause}. {kept}{READ_SAVED_OUTPUT}{run}`."
        )
    }

    fn incomplete_signal_cause(&self) -> Option<&str> {
        if self.kind != ATTENTION || self.dedupe != INCOMPLETE_SIGNAL_NOTICE {
            return None;
        }
        let prefix = format!("[orx] Run `{}`{SIGNAL_COLLECTION_FAILED}", self.run_id);
        let (cause_and_kept, _) = self
            .body
            .strip_prefix(&prefix)?
            .rsplit_once(READ_SAVED_OUTPUT)?;
        cause_and_kept.rsplit_once(". ").map(|(cause, _)| cause)
    }

    pub(crate) fn is_flag_wake(&self) -> bool {
        matches!(
            NoticeOutbox::for_turn(&self.client_turn_id),
            NoticeOutbox::Flag
        )
    }
}

/// Flag wakes have a table of their own because older servers drain `run_notices` and would
/// deliver a wake they cannot read.
#[derive(Clone, Copy)]
enum NoticeOutbox {
    Run,
    Flag,
}

impl NoticeOutbox {
    fn table(self) -> &'static str {
        match self {
            Self::Run => "run_notices",
            Self::Flag => "flag_wakes",
        }
    }

    fn turn_prefix(self) -> &'static str {
        match self {
            Self::Run => "run-notice:",
            Self::Flag => "flag-wake:",
        }
    }

    fn for_turn(client_turn_id: &str) -> Self {
        if client_turn_id.starts_with(Self::Flag.turn_prefix()) {
            Self::Flag
        } else {
            Self::Run
        }
    }
}

pub fn public_backend(value: &str, launch: Option<&LaunchSpec>) -> Option<serde_json::Value> {
    let mut backend = serde_json::from_str::<serde_json::Value>(value).ok()?;
    let Some(fields) = backend.as_object_mut() else {
        return Some(backend);
    };
    if fields.get("kind").and_then(serde_json::Value::as_str) == Some("engine") {
        let descriptor = fields
            .get("handle")
            .and_then(|handle| handle.get("descriptor"))
            .and_then(serde_json::Value::as_object)
            .cloned();
        if let Some(descriptor) = descriptor {
            for (field, value) in descriptor {
                if field == "kind" || !fields.contains_key(&field) {
                    fields.insert(field, value);
                }
            }
        }
        if let Some(launch) = launch {
            let options = &launch.options;
            let directives = &options["directives"];
            let cpus = directives["cpus-per-task"]
                .as_str()
                .and_then(|cpus| cpus.parse::<u64>().ok());
            let derived = [
                ("kind", serde_json::json!(launch.kind)),
                ("namespace", serde_json::json!(launch.target)),
                ("flavor", options["flavor"].clone()),
                ("sshContainer", options["container"].clone()),
                ("context", options["context"].clone()),
                ("timeoutSecs", options["timeout_seconds"].clone()),
                ("cpusPerTask", serde_json::json!(cpus)),
                ("mem", directives["mem"].clone()),
            ];
            for (field, value) in derived {
                let open = fields.get(field).is_none_or(|was| was == "engine");
                if !value.is_null() && open {
                    fields.insert(field.into(), value);
                }
            }
        }
    }
    fields.remove("rentalLease");
    if let Some(descriptor) = fields
        .get_mut("handle")
        .and_then(|handle| handle.get_mut("descriptor"))
        .and_then(serde_json::Value::as_object_mut)
    {
        descriptor.remove("rentalLease");
    }
    Some(backend)
}

fn serialize_public_backend<S: serde::Serializer>(
    value: &str,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(
        &public_backend(value, None)
            .map(|value| value.to_string())
            .unwrap_or_default(),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunStatus {
    Starting,
    Running,
    Done,
    Failed,
    Cancelled,
    Lost,
}

impl RunStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Running => "running",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Lost => "lost",
        }
    }

    pub fn parse(status: &str) -> Option<Self> {
        Some(match status {
            "starting" => Self::Starting,
            "running" => Self::Running,
            "done" => Self::Done,
            "failed" => Self::Failed,
            "cancelled" => Self::Cancelled,
            "lost" => Self::Lost,
            _ => return None,
        })
    }

    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Done | Self::Failed | Self::Cancelled | Self::Lost
        )
    }

    fn can_transition_to(self, to: RunStatus) -> bool {
        use RunStatus::*;
        match self {
            Starting => true,
            Running => matches!(to, Running | Done | Failed | Cancelled | Lost),
            Done | Failed | Cancelled | Lost => false,
        }
    }
}

impl std::fmt::Display for RunStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum AfterQuit {
    Reports,
    Continues,
    NeedsApp,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PendingAgent {
    pub project_id: String,
    pub project: Option<String>,
    pub session_id: String,
    pub side_parent_id: Option<String>,
    pub harness: String,
    pub title: Option<String>,
    pub resumes_after_restart: bool,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PendingRun {
    pub project_id: String,
    pub project: Option<String>,
    pub experiment_id: String,
    pub run_id: String,
    pub session_id: Option<String>,
    pub name: String,
    pub backend: Option<String>,
    pub after_quit: AfterQuit,
}

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct PendingWork {
    pub agents: Vec<PendingAgent>,
    pub runs: Vec<PendingRun>,
}

impl PendingWork {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub fn blocks_quit(&self) -> bool {
        self.runs
            .iter()
            .any(|run| run.after_quit == AfterQuit::NeedsApp)
    }
}

pub fn is_terminal_status(status: &str) -> bool {
    RunStatus::parse(status).is_some_and(RunStatus::is_terminal)
}

#[derive(Debug, Clone)]
pub struct ProjectActivitySummary {
    pub project_id: String,
    pub total_agents: usize,
    pub running_experiments: usize,
    pub total_experiments: usize,
    pub last_message_at: Option<i64>,
    pub last_activity_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delegation {
    pub depth: u32,
    pub parent: Option<String>,
    pub may_delegate: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatSubscription {
    pub subscriber_session_id: String,
    pub target_session_id: String,
    pub paused: bool,
    pub told_prompt_id: Option<String>,
    pub outstanding: bool,
}

#[derive(Debug, Clone, Copy)]
pub enum ToldEvent<'a> {
    Turn(&'a str),
    Prompt(&'a str),
}

#[derive(Debug, Clone)]
pub struct ReadyChatSubscription {
    pub subscriber_session_id: String,
    pub target_session_id: String,
    pub turn_id: String,
    pub turn_state: String,
    pub assistant_message_id: String,
    subscribed_at: i64,
    told_turn_id: Option<String>,
}

const CHAT_SUBSCRIPTION_CLAIM_TTL: std::time::Duration = std::time::Duration::from_secs(60);

const LATEST_SUBSCRIBED_TURNS: &str = "subscribed AS (
    SELECT s.subscriber_session_id, s.target_session_id, s.paused, s.told_turn_id,
           s.told_prompt_id, s.claim_token, s.claimed_at, s.created_at,
           t.id AS turn_id, t.state,
           t.assistant_message_id, t.updated_at,
           t.state IN ('completed', 'failed', 'interrupted') AND NOT EXISTS (
               SELECT 1 FROM chat_queued_messages q
               WHERE q.session_id = s.target_session_id
           ) AS idle
    FROM chat_subscriptions s
    LEFT JOIN chat_turns t ON t.id = (
        SELECT id FROM chat_turns WHERE session_id = s.target_session_id
        ORDER BY created_at DESC, rowid DESC LIMIT 1
    )
),
latest AS (
    SELECT *, NOT (idle IS 1 AND told_turn_id IS turn_id) AS pending FROM subscribed
)";

pub(crate) const CHAT_TURN_LEASE_TTL: std::time::Duration = std::time::Duration::from_secs(60);

const RECOVERY_ACTION_SQL: &str =
    "CASE WHEN delivery_state IN ('not_sent', 'rejected') THEN 'retry' ELSE 'continue' END";

pub(crate) const QUIT_ERROR_KIND: &str = "server_quit";

const RESTART_RETRY_SQL: &str =
    "delivery_state IN ('not_sent', 'rejected') AND restart_retried = 0";

fn expire_turn_leases(conn: &Connection, held: &[String]) -> Result<()> {
    conn.execute(
        "DELETE FROM chat_turn_leases
         WHERE heartbeat_at < ?1 AND claim_token NOT IN (SELECT value FROM json_each(?2))",
        params![
            expired_before(CHAT_TURN_LEASE_TTL),
            serde_json::to_string(held)?
        ],
    )?;
    Ok(())
}

fn expired_before(ttl: std::time::Duration) -> i64 {
    now_ms() - crate::config::paced(ttl).as_millis() as i64
}

fn migrate_chat_spawns(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    let exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'chat_spawns')",
        [],
        |row| row.get(0),
    )?;
    if !exists {
        return Ok(());
    }
    let pending = {
        let mut statement = tx.prepare(
            "SELECT sp.session_id, sp.prompt, sp.requested_at FROM chat_spawns sp
             JOIN chat_sessions s ON s.id = sp.session_id
             WHERE sp.state IN ('pending', 'starting')
               AND NOT EXISTS (SELECT 1 FROM chat_turns t WHERE t.session_id = sp.session_id)
             ORDER BY sp.requested_at, sp.session_id",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()?
    };
    for (session_id, prompt, requested_at) in pending {
        let leased: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM chat_turn_leases WHERE chat_session_id = ?1 AND heartbeat_at > ?2)",
            params![session_id, expired_before(CHAT_TURN_LEASE_TTL)], |row| row.get(0),
        )?;
        if leased {
            return Err(anyhow!(
                "Stop the older OpenResearch process before migrating its pending agent chats."
            ));
        }
        let parts = {
            let mut statement = tx.prepare("SELECT role, parts_json FROM chat_messages WHERE session_id = ?1 ORDER BY created_at, rowid")?;
            let rows = statement.query_map(params![session_id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            rows.collect::<std::result::Result<Vec<_>, _>>()?
        };
        let brief_recorded = match parts.as_slice() {
            [] => false,
            [(role, parts)] if role == "user" => {
                let parts: Vec<crate::local::chat::WirePart> = serde_json::from_str(parts)?;
                let text = parts
                    .iter()
                    .filter(|part| part.kind == "text")
                    .filter_map(|part| part.text.as_deref())
                    .collect::<Vec<_>>()
                    .join("\n\n");
                if text.trim() != prompt.trim() {
                    continue;
                }
                true
            }
            _ => continue,
        };
        let message = crate::local::chat::legacy_opening_message(
            &session_id,
            prompt,
            requested_at,
            brief_recorded,
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO chat_queued_messages (id, session_id, client_turn_id, request_hash, payload_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![message.id, message.session_id, message.client_turn_id, message.request_hash, message.payload_json, message.created_at],
        )?;
    }
    tx.execute_batch("DROP TABLE chat_spawns")?;
    Ok(())
}

pub(crate) const BUSY_TIMEOUT: Duration = Duration::from_millis(5000);

const SCHEMA: i64 = match i64::from_str_radix(env!("ORX_STORE_SCHEMA"), 10) {
    Ok(schema) => schema,
    Err(_) => panic!("ORX_STORE_SCHEMA is not an integer"),
};

pub(crate) fn is_db_locked(error: &crate::error::Error) -> bool {
    error
        .downcast_ref::<rusqlite::Error>()
        .and_then(rusqlite::Error::sqlite_error_code)
        == Some(rusqlite::ErrorCode::DatabaseBusy)
}

pub(crate) const RUN_ARTIFACTS_WAIT: Duration = Duration::from_secs(60);
pub(crate) const RUN_ARTIFACTS_POLL: Duration = Duration::from_millis(250);
const ORPHAN_PASS_BUDGET: Duration = Duration::from_secs(5);
const FULL_RUNS_PER_PROJECT: i64 = 3;
const CHAT_ATTACHMENT_SETTLE: Duration = Duration::from_secs(24 * 60 * 60);
const NATIVE_SESSION_SETTLE: Duration = Duration::from_secs(24 * 60 * 60);
const SIGNAL_TEMP_SETTLE: Duration = Duration::from_secs(60 * 60);
const SLIMMED_RUN_PATHS: [&[&str]; 2] = [&["repo", ".venv"], &["repo", ".cache", "uv"]];

const SUBMISSION_HANDLE: (&str, &str) = ("submission-handles", ".json");
const SUPERVISOR_LOCK: (&str, &str) = ("run-logs", ".supervisor.lock");
const CANCEL_LOCK: (&str, &str) = ("run-logs", ".cancel.lock");
const SHARED_SSH_LOCK: (&str, &str) = ("run-logs", ".supervisor.shared-ssh.lock");
const TAIL_LOG: (&str, &str) = ("run-logs", ".tail.log");
const RUN_ARTIFACTS: [(&str, &str); 25] = [
    ("local-runs", ""),
    ("run-signals", ".json"),
    ("run-signals", ".config.json"),
    ("run-signals", ".status.json"),
    ("run-signals", ".lock"),
    ("run-signals", ".replay"),
    ("run-logs", ".log"),
    ("run-logs", ".spool.log"),
    ("run-logs", ".spool.json"),
    ("run-logs", ".spool.json.part"),
    ("run-logs", ".log.part"),
    ("run-logs", ".log.part.json"),
    TAIL_LOG,
    ("run-logs", ".tail.log.part"),
    ("run-logs", ".tail.log.part.json"),
    ("run-logs", ".ranges.json"),
    ("run-logs", ".cursor.json"),
    ("run-logs", ".pending.json"),
    ("run-logs", ".cursor.lock"),
    SHARED_SSH_LOCK,
    ("run-logs", ".supervisor.log"),
    ("run-logs", ".supervisor.log.1"),
    CANCEL_LOCK,
    SUBMISSION_HANDLE,
    SUPERVISOR_LOCK,
];

#[derive(Default)]
pub(crate) struct OrphanPass {
    pub more: bool,
    pub kept: Vec<(String, crate::error::Error)>,
}

enum OrphanFate {
    Reclaim,
    Keep { snapshot: Option<String> },
    KeepWithAllSnapshots,
}

pub(crate) struct RemoteCleanup {
    pub run_id: String,
    pub backend_json: String,
    pub deleted: bool,
}

const LOCAL_RUNS: &str = "CASE WHEN json_valid(backend_json) THEN
    json_extract(backend_json, '$.kind') IN ('local_job', 'tinker_job')
    OR json_extract(backend_json, '$.handle.type') IN ('Local', 'Tinker') END";
const REMOTE_RUNS: &str = "CASE WHEN json_valid(backend_json) THEN
    json_extract(backend_json, '$.kind') IN ('ssh_job', 'slurm_job')
    OR json_extract(backend_json, '$.handle.type') IN ('Ssh', 'Slurm') END";

fn remove_attachment(dir: &std::path::Path, file_name: &str) {
    let _ = std::fs::remove_file(crate::local::chat::attachment_path(dir, file_name));
    if let Some((folder, _)) = file_name.split_once('/') {
        let _ = std::fs::remove_dir(dir.join(folder));
    }
}

fn attachment_files(entry: std::fs::DirEntry) -> Vec<(String, std::path::PathBuf)> {
    let Ok(name) = entry.file_name().into_string() else {
        return Vec::new();
    };
    if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
        return vec![(name, entry.path())];
    }
    std::fs::read_dir(entry.path())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|file| {
            let file_name = file.file_name().into_string().ok()?;
            Some((format!("{name}/{file_name}"), file.path()))
        })
        .collect()
}

fn runs_past_newest(runs: &'static str) -> String {
    format!(
        "SELECT id, status FROM (
           SELECT id, status, ROW_NUMBER() OVER
             (PARTITION BY project_id ORDER BY created_at DESC, id DESC) AS position
           FROM runs
           WHERE {runs})
         WHERE position > {FULL_RUNS_PER_PROJECT}"
    )
}

fn remote_collections_settled(run_id: &'static str) -> String {
    format!(
        "NOT EXISTS (SELECT 1 FROM log_collections WHERE run_id = {run_id} AND done = 0)
        AND NOT EXISTS (SELECT 1 FROM signal_collections WHERE run_id = {run_id} AND done = 0)"
    )
}

fn remote_cleanup_eligibility() -> String {
    let settled = remote_collections_settled("remote_cleanups.run_id");
    format!(
        "NOT EXISTS (SELECT 1 FROM runs WHERE id = run_id AND
          (contact IS NOT NULL OR status IN ('submitting','starting','running')))
        AND {settled}
        AND (deleted = 1 OR run_id IN (SELECT id FROM ({})))",
        runs_past_newest(REMOTE_RUNS)
    )
}

fn queue_remote_cleanups(
    conn: &Connection,
    column: &'static str,
    value: &str,
    deleted: bool,
) -> Result<()> {
    conn.execute(
        &format!(
            "INSERT INTO remote_cleanups (run_id, backend_json, deleted, next_attempt_at)
             SELECT id, CASE WHEN json_extract(launch_spec, '$.options.container') IS NULL
                 THEN backend_json ELSE json_set(backend_json, '$.sshContainer',
                   json(json_extract(launch_spec, '$.options.container'))) END, ?2, ?3
             FROM runs WHERE {column} = ?1 AND {REMOTE_RUNS}
             ON CONFLICT(run_id) DO UPDATE SET backend_json = excluded.backend_json,
               deleted = MAX(deleted, excluded.deleted), attempts = 0,
               next_attempt_at = excluded.next_attempt_at"
        ),
        params![value, deleted, now_ms()],
    )?;
    Ok(())
}

fn validate_deleted_runs(runs: &[StoredRun]) -> Result<()> {
    for run in runs {
        if run.id.is_empty()
            || !run
                .id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(anyhow!("Invalid run id for artifact cleanup: {}", run.id));
        }
    }
    Ok(())
}

const LOG_COLLECTION_RETRY_MS: i64 = 60 * 1000;
const LOG_COLLECTION_MAX_RETRY_MS: i64 = 60 * 60 * 1000;
const LOG_COLLECTION_FAILED_AFTER: u32 = 7;
const REMOTE_CLEANUP_RETRY_MS: i64 = 5 * 60 * 1000;
const REMOTE_CLEANUP_MAX_RETRY_MS: i64 = 24 * 60 * 60 * 1000;
const SOURCE_SWEEP_DELAY_MS: i64 = (crate::jobs::ssh::cleanup::SOURCE_IDLE_MINUTES + 1) * 60 * 1000;

fn check_reader_floor(conn: &Connection) -> Result<()> {
    let has_floor: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'store_metadata')",
        [],
        |row| row.get(0),
    )?;
    if has_floor {
        let floor: Option<i64> = conn
            .query_row(
                "SELECT value FROM store_metadata WHERE key = 'min_reader_version'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(floor) = floor.filter(|floor| *floor > 1) {
            return Err(anyhow!("This database requires a newer OpenResearch reader (min_reader_version {floor}). Update orx before opening it."));
        }
    }
    Ok(())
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
    pub(crate) fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub(crate) fn relocate_project_paths(&self, paths: &[(String, String)]) -> Result<()> {
        let tx = self.begin()?;
        for (old, new) in paths {
            tx.execute(
                "UPDATE local_projects SET repo_path = ?2 WHERE repo_path = ?1",
                params![old, new],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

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

    pub fn open_at(dir: PathBuf) -> Result<Self> {
        require_owner()?;
        crate::paths::create_dir_all(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        }
        crate::paths::create_dir_all(&dir.join("run-logs"))?;
        let conn = Connection::open(dir.join("orx.db"))?;
        let opened_at = std::time::Instant::now();
        conn.busy_timeout(BUSY_TIMEOUT)?;
        check_reader_floor(&conn)?;
        // WAL conversion can return SQLITE_BUSY without invoking SQLite's busy handler.
        conn.busy_timeout(BUSY_TIMEOUT.saturating_sub(opened_at.elapsed()))?;
        let mut delay = Duration::from_millis(1);
        while let Err(error) = conn.pragma_update(None, "journal_mode", "WAL") {
            let remaining = BUSY_TIMEOUT.saturating_sub(opened_at.elapsed());
            if remaining.is_zero()
                || error.sqlite_error_code() != Some(rusqlite::ErrorCode::DatabaseBusy)
            {
                return Err(error).with_context(|| {
                    format!(
                        "Could not prepare the database at {}. Try again.",
                        dir.join("orx.db").display()
                    )
                });
            }
            std::thread::sleep(delay.min(remaining));
            conn.busy_timeout(BUSY_TIMEOUT.saturating_sub(opened_at.elapsed()))?;
            delay = (delay * 2).min(Duration::from_millis(50));
        }
        conn.busy_timeout(BUSY_TIMEOUT.saturating_sub(opened_at.elapsed()))?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        let has_metadata: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'store_metadata')",
            [],
            |row| row.get(0),
        )?;
        let set_up: bool = has_metadata
            && conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM store_metadata WHERE key = 'schema' AND value = ?1)
                    AND NOT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'chat_spawns')",
                params![SCHEMA],
                |row| row.get(0),
            )?;
        if set_up {
            conn.busy_timeout(BUSY_TIMEOUT)?;
            return Ok(Self {
                conn,
                data_dir: dir,
            });
        }
        let schema =
            rusqlite::Transaction::new_unchecked(&conn, rusqlite::TransactionBehavior::Immediate)?;
        schema.execute_batch(
            "CREATE TABLE IF NOT EXISTS store_metadata (
                key TEXT PRIMARY KEY,
                value INTEGER NOT NULL
            );
            INSERT OR IGNORE INTO store_metadata (key, value) VALUES ('min_reader_version', 1);
            CREATE TABLE IF NOT EXISTS runs (
                id           TEXT PRIMARY KEY,
                experiment_id TEXT NOT NULL,
                project_id   TEXT NOT NULL,
                status       TEXT NOT NULL,
                backend_json TEXT NOT NULL,
                command      TEXT NOT NULL DEFAULT '',
                created_at   INTEGER NOT NULL,
                updated_at   INTEGER NOT NULL,
                ended_at     INTEGER,
                exit_code    INTEGER
            );
            CREATE TABLE IF NOT EXISTS engine_host_auth (
                alias TEXT PRIMARY KEY,
                state_json TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS engine_hosts (
                alias TEXT NOT NULL,
                root TEXT NOT NULL,
                state_json TEXT NOT NULL,
                PRIMARY KEY(alias, root)
            );
            CREATE TABLE IF NOT EXISTS run_subscriptions (
                run_id TEXT NOT NULL,
                chat_session_id TEXT NOT NULL,
                created_at INTEGER NOT NULL,
                PRIMARY KEY(run_id, chat_session_id)
            );
            CREATE TABLE IF NOT EXISTS run_dismissals (
                chat_session_id TEXT NOT NULL,
                run_id TEXT NOT NULL,
                PRIMARY KEY(chat_session_id, run_id)
            );
            CREATE TABLE IF NOT EXISTS run_notices (
                id INTEGER PRIMARY KEY,
                run_id TEXT NOT NULL,
                chat_session_id TEXT NOT NULL,
                kind TEXT NOT NULL,
                dedupe TEXT NOT NULL,
                body TEXT NOT NULL,
                created_at INTEGER NOT NULL,
                client_turn_id TEXT,
                delivered_at INTEGER,
                delivery_failures INTEGER NOT NULL DEFAULT 0,
                first_failure_at INTEGER,
                next_delivery_at INTEGER,
                delivery_error TEXT,
                retired_at INTEGER,
                UNIQUE(run_id, chat_session_id, dedupe)
            );
            CREATE INDEX IF NOT EXISTS idx_run_notices_pending
                ON run_notices(chat_session_id, client_turn_id, id) WHERE delivered_at IS NULL;
            CREATE TABLE IF NOT EXISTS flag_wakes (
                id INTEGER PRIMARY KEY,
                run_id TEXT NOT NULL,
                chat_session_id TEXT NOT NULL,
                flag_id TEXT NOT NULL,
                dedupe TEXT NOT NULL,
                body TEXT NOT NULL,
                created_at INTEGER NOT NULL,
                client_turn_id TEXT,
                delivered_at INTEGER,
                delivery_failures INTEGER NOT NULL DEFAULT 0,
                first_failure_at INTEGER,
                next_delivery_at INTEGER,
                delivery_error TEXT,
                retired_at INTEGER,
                UNIQUE(run_id, chat_session_id, flag_id, dedupe)
            );
            CREATE INDEX IF NOT EXISTS idx_flag_wakes_pending
                ON flag_wakes(chat_session_id, client_turn_id, id)
                WHERE delivered_at IS NULL AND retired_at IS NULL;
            CREATE VIEW IF NOT EXISTS pending_chat_run_outbox AS
                SELECT id, run_id, chat_session_id, kind, dedupe, body, created_at,
                       client_turn_id, next_delivery_at, 0 AS is_flag
                FROM run_notices WHERE delivered_at IS NULL AND retired_at IS NULL
                UNION ALL
                SELECT id, run_id, chat_session_id, NULL, dedupe, body, created_at,
                       client_turn_id, next_delivery_at, 1
                FROM flag_wakes w WHERE delivered_at IS NULL AND retired_at IS NULL
                  AND w.dedupe NOT GLOB 'resume:*'
                  AND (w.client_turn_id IS NULL OR w.client_turn_id GLOB 'flag-wake:*')
                  AND (EXISTS (
                      SELECT 1 FROM chat_turns t WHERE t.session_id = w.chat_session_id
                        AND t.client_turn_id = w.client_turn_id
                  ) OR (NOT EXISTS (
                      SELECT 1 FROM run_notices n
                      WHERE n.run_id = w.run_id AND n.chat_session_id = w.chat_session_id
                        AND n.kind = 'terminal' AND n.delivered_at IS NULL AND n.retired_at IS NULL
                  ) AND NOT EXISTS (
                      SELECT 1 FROM legacy_watches l JOIN runs r ON r.id = l.run_id
                      WHERE l.run_id = w.run_id AND r.status IN ('done', 'failed', 'lost')
                  )));
            CREATE TABLE IF NOT EXISTS legacy_watches (
                run_id TEXT PRIMARY KEY,
                seen_status TEXT,
                seen_updated_at INTEGER
            );
            CREATE TABLE IF NOT EXISTS native_invocation_identities (
                harness TEXT NOT NULL,
                call_id TEXT NOT NULL,
                identity_json TEXT NOT NULL,
                PRIMARY KEY (harness, call_id)
            );
            CREATE TABLE IF NOT EXISTS run_telemetry (
                run_id TEXT PRIMARY KEY,
                identity_json TEXT,
                report_json TEXT
            );
            CREATE TABLE IF NOT EXISTS telemetry_pending_events (
                event_id TEXT PRIMARY KEY,
                payload_json TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS native_usage_totals (
                harness TEXT NOT NULL,
                native_scope TEXT NOT NULL,
                totals_json TEXT NOT NULL,
                PRIMARY KEY (harness, native_scope)
            );
            CREATE TABLE IF NOT EXISTS native_usage_baselines (
                execution_id TEXT NOT NULL,
                prefix TEXT NOT NULL,
                totals_json TEXT,
                PRIMARY KEY (execution_id, prefix)
            );
            CREATE TABLE IF NOT EXISTS chat_usage_executions (
                execution_id TEXT PRIMARY KEY,
                turn_id TEXT NOT NULL,
                harness TEXT NOT NULL,
                report_id TEXT NOT NULL,
                suppressed INTEGER NOT NULL,
                outcome TEXT
            );
            CREATE TABLE IF NOT EXISTS chat_usage_samples (
                execution_id TEXT NOT NULL,
                sample_id TEXT NOT NULL,
                harness TEXT NOT NULL,
                model TEXT,
                provider TEXT,
                usage_json TEXT NOT NULL,
                complete INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (execution_id, sample_id)
            );
            CREATE TABLE IF NOT EXISTS local_projects (
                id              TEXT PRIMARY KEY,
                name            TEXT NOT NULL,
                slug            TEXT NOT NULL UNIQUE,
                github_owner    TEXT NOT NULL,
                github_repo     TEXT NOT NULL,
                github_sync_enabled INTEGER NOT NULL DEFAULT 1,
                baseline_branch TEXT NOT NULL DEFAULT 'main',
                repo_path       TEXT NOT NULL,
                run_command     TEXT,
                paper_id        TEXT,
                created_at      INTEGER NOT NULL,
                updated_at      INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS local_experiments (
                id                   TEXT PRIMARY KEY,
                project_id           TEXT NOT NULL,
                parent_experiment_id TEXT,
                slug                 TEXT NOT NULL,
                branch_name          TEXT NOT NULL,
                title                TEXT,
                description          TEXT,
                run_command          TEXT NOT NULL,
                agent_status         TEXT NOT NULL DEFAULT 'idle',
                created_at           INTEGER NOT NULL,
                updated_at           INTEGER NOT NULL,
                chat_session_id      TEXT,
                archived             INTEGER NOT NULL DEFAULT 0,
                UNIQUE(project_id, slug)
            );
            DROP TABLE IF EXISTS local_reports;
            CREATE TABLE IF NOT EXISTS chat_sessions (
                id                TEXT PRIMARY KEY,
                project_id        TEXT NOT NULL,
                harness           TEXT NOT NULL,
                native_session_id TEXT,
                title             TEXT,
                title_source      TEXT,
                model             TEXT,
                service_tier      TEXT,
                permission_mode   TEXT,
                plan_mode         INTEGER NOT NULL DEFAULT 0,
                plan_reset_pending INTEGER NOT NULL DEFAULT 0,
                reasoning_level   TEXT,
                archived          INTEGER NOT NULL DEFAULT 0,
                context_usage_json TEXT,
                bootstrap_context TEXT,
                parent_session_id TEXT,
                created_at        INTEGER NOT NULL,
                updated_at        INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS chat_messages (
                id         TEXT PRIMARY KEY,
                session_id TEXT NOT NULL,
                role       TEXT NOT NULL,
                parts_json TEXT NOT NULL,
                created_at INTEGER NOT NULL,
                parent_id                TEXT,
                base_native_session_id   TEXT,
                result_native_session_id TEXT
            );
            CREATE INDEX IF NOT EXISTS idx_chat_messages_session
                ON chat_messages(session_id, created_at);
            CREATE TABLE IF NOT EXISTS chat_turns (
                id                   TEXT PRIMARY KEY,
                session_id           TEXT NOT NULL,
                user_message_id      TEXT,
                assistant_message_id TEXT NOT NULL,
                client_turn_id       TEXT NOT NULL,
                request_hash         TEXT NOT NULL,
                prepared_input       TEXT NOT NULL,
                settings_json        TEXT NOT NULL,
                state                TEXT NOT NULL,
                delivery_state       TEXT NOT NULL,
                attempt_count        INTEGER NOT NULL DEFAULT 0,
                next_retry_at        INTEGER,
                error_kind           TEXT,
                error_message        TEXT,
                recovery_action      TEXT,
                recovered_by_turn_id TEXT,
                created_at           INTEGER NOT NULL,
                updated_at           INTEGER NOT NULL,
                UNIQUE(session_id, client_turn_id)
            );
            CREATE INDEX IF NOT EXISTS idx_chat_turns_session
                ON chat_turns(session_id, created_at);
            CREATE TABLE IF NOT EXISTS chat_steer_receipts (
                session_id TEXT NOT NULL,
                client_turn_id TEXT NOT NULL,
                request_hash TEXT NOT NULL,
                delivered INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (session_id, client_turn_id)
            );
            CREATE TABLE IF NOT EXISTS chat_queued_messages (
                id             TEXT PRIMARY KEY,
                session_id     TEXT NOT NULL,
                client_turn_id TEXT NOT NULL,
                request_hash   TEXT NOT NULL,
                payload_json   TEXT NOT NULL,
                created_at     INTEGER NOT NULL,
                UNIQUE(session_id, client_turn_id)
            );
            CREATE INDEX IF NOT EXISTS idx_chat_queued_messages_session
                ON chat_queued_messages(session_id, created_at);
            CREATE TABLE IF NOT EXISTS usage_limits (
                harness     TEXT NOT NULL,
                profile     TEXT NOT NULL DEFAULT '',
                reset_at    INTEGER NOT NULL,
                since       INTEGER NOT NULL,
                PRIMARY KEY(harness, profile)
            );
            CREATE TABLE IF NOT EXISTS chat_limit_timer_stops (
                session_id TEXT PRIMARY KEY,
                stopped_at INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS chat_run_wakeups (
                run_id          TEXT NOT NULL,
                chat_session_id TEXT NOT NULL,
                requested_at    INTEGER NOT NULL,
                state           TEXT NOT NULL DEFAULT 'pending',
                claim_token     TEXT,
                claimed_at      INTEGER,
                delivered_at    INTEGER,
                monitoring_alerted INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY(run_id, chat_session_id)
            );
            CREATE INDEX IF NOT EXISTS idx_chat_run_wakeups_requested
                ON chat_run_wakeups(requested_at);
            CREATE TABLE IF NOT EXISTS chat_delegates (
                session_id        TEXT PRIMARY KEY,
                parent_session_id TEXT NOT NULL,
                may_delegate      INTEGER NOT NULL,
                created_at        INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS chat_subscriptions (
                subscriber_session_id TEXT NOT NULL,
                target_session_id     TEXT NOT NULL,
                created_at            INTEGER NOT NULL,
                paused                INTEGER NOT NULL DEFAULT 0,
                told_turn_id          TEXT,
                told_prompt_id        TEXT,
                claim_token           TEXT,
                claimed_at            INTEGER,
                PRIMARY KEY (subscriber_session_id, target_session_id)
            );
            CREATE INDEX IF NOT EXISTS idx_chat_subscriptions_target
                ON chat_subscriptions(target_session_id);
            CREATE TABLE IF NOT EXISTS chat_project_moves (
                session_id   TEXT PRIMARY KEY,
                name         TEXT NOT NULL,
                path         TEXT NOT NULL,
                requested_at INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS project_moves_in_flight (
                project_id TEXT PRIMARY KEY,
                state_json TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS chat_turn_leases (
                chat_session_id TEXT PRIMARY KEY,
                claim_token     TEXT NOT NULL,
                heartbeat_at    INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS chat_turn_checkpoints (
                turn_id    TEXT PRIMARY KEY,
                keep_id    TEXT NOT NULL,
                offset     INTEGER NOT NULL,
                state_json TEXT NOT NULL,
                updated_at INTEGER NOT NULL
            );
            CREATE TRIGGER IF NOT EXISTS chat_turn_checkpoints_end
            AFTER UPDATE OF state ON chat_turns
            WHEN NEW.state NOT IN ('preparing', 'retrying', 'running')
            BEGIN
                DELETE FROM chat_turn_checkpoints WHERE turn_id = NEW.id;
            END;
            CREATE TRIGGER IF NOT EXISTS chat_turn_checkpoints_gone
            AFTER DELETE ON chat_turns
            BEGIN
                DELETE FROM chat_turn_checkpoints WHERE turn_id = OLD.id;
            END;
            CREATE TABLE IF NOT EXISTS data_dir_move_lease (
                id           INTEGER PRIMARY KEY CHECK (id = 1),
                claim_token  TEXT NOT NULL,
                heartbeat_at INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS ssh_host_tests (
                host      TEXT PRIMARY KEY,
                reachable INTEGER NOT NULL,
                git_found INTEGER NOT NULL,
                tools_found INTEGER NOT NULL DEFAULT 0,
                missing_tools TEXT NOT NULL DEFAULT '',
                error     TEXT,
                tested_at INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS remote_cleanups (
                run_id          TEXT PRIMARY KEY,
                backend_json    TEXT NOT NULL,
                deleted         INTEGER NOT NULL,
                attempts        INTEGER NOT NULL DEFAULT 0,
                next_attempt_at INTEGER NOT NULL,
                last_error      TEXT
            );
            CREATE TABLE IF NOT EXISTS log_collections (
                run_id          TEXT PRIMARY KEY,
                collected       INTEGER NOT NULL DEFAULT 0,
                done            INTEGER NOT NULL DEFAULT 0,
                attempts        INTEGER NOT NULL DEFAULT 0,
                next_attempt_at INTEGER NOT NULL DEFAULT 0,
                last_error      TEXT
            );
            CREATE TABLE IF NOT EXISTS run_monitor_state (
                run_id TEXT PRIMARY KEY,
                state_json TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS run_monitor_events (
                run_id TEXT NOT NULL,
                seq INTEGER NOT NULL,
                kind TEXT NOT NULL,
                created_at INTEGER NOT NULL,
                body_json TEXT NOT NULL,
                PRIMARY KEY (run_id, seq)
            );
            CREATE TABLE IF NOT EXISTS watch_looks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                chat_session_id TEXT NOT NULL,
                kind TEXT NOT NULL,
                state TEXT NOT NULL,
                reason TEXT NOT NULL,
                created_at INTEGER NOT NULL,
                done_at INTEGER,
                summary_template TEXT,
                summary_text TEXT,
                usage_json TEXT,
                error TEXT
            );
            CREATE INDEX IF NOT EXISTS idx_watch_looks_chat ON watch_looks(chat_session_id, created_at);
            CREATE TABLE IF NOT EXISTS watch_look_runs (
                look_id INTEGER NOT NULL,
                run_id TEXT NOT NULL,
                key TEXT NOT NULL,
                role TEXT NOT NULL,
                result TEXT,
                template TEXT,
                text TEXT,
                whole REAL,
                basis_json TEXT,
                cursor_json TEXT,
                PRIMARY KEY(look_id, run_id)
            );
            CREATE INDEX IF NOT EXISTS idx_watch_look_runs_run ON watch_look_runs(run_id, look_id);
            CREATE TABLE IF NOT EXISTS watch_auth_refusals (
                harness TEXT NOT NULL,
                profile TEXT NOT NULL,
                revision TEXT NOT NULL,
                PRIMARY KEY (harness, profile)
            );
            CREATE TABLE IF NOT EXISTS chat_watch_models (
                chat_session_id TEXT PRIMARY KEY,
                route           TEXT
            );
            CREATE TABLE IF NOT EXISTS watch_counts (
                run_id TEXT NOT NULL,
                pattern TEXT NOT NULL,
                lines INTEGER NOT NULL,
                offset INTEGER NOT NULL,
                ident TEXT NOT NULL,
                PRIMARY KEY(run_id, pattern)
            );
            CREATE TABLE IF NOT EXISTS signal_collections (
                run_id TEXT PRIMARY KEY,
                done INTEGER NOT NULL DEFAULT 0,
                refold INTEGER NOT NULL DEFAULT 0,
                attempts INTEGER NOT NULL DEFAULT 0,
                next_attempt_at INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS remote_source_sweeps (
                host   TEXT NOT NULL,
                root   TEXT NOT NULL,
                due_at INTEGER NOT NULL,
                PRIMARY KEY (host, root)
            );
            CREATE TABLE IF NOT EXISTS overleaf_links (
                project_id TEXT NOT NULL,
                tex_path   TEXT NOT NULL,
                overleaf_project_id TEXT NOT NULL,
                host       TEXT NOT NULL,
                head       TEXT NOT NULL DEFAULT '',
                baseline   TEXT NOT NULL DEFAULT '{}',
                root       TEXT NOT NULL DEFAULT '',
                PRIMARY KEY (project_id, tex_path)
            );
            CREATE TABLE IF NOT EXISTS acp_sessions (
                session_id TEXT PRIMARY KEY REFERENCES chat_sessions(id) ON DELETE CASCADE,
                launch_json TEXT NOT NULL,
                configuration_json TEXT NOT NULL DEFAULT '[]'
            );
            CREATE TABLE IF NOT EXISTS project_env_vars (
                project_id  TEXT NOT NULL,
                key         TEXT NOT NULL,
                value       TEXT NOT NULL,
                description TEXT,
                created_at  INTEGER NOT NULL,
                PRIMARY KEY (project_id, key)
            );
            CREATE TABLE IF NOT EXISTS env_var_descriptions (
                key         TEXT PRIMARY KEY,
                description TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS chat_report_versions (
                id              INTEGER PRIMARY KEY AUTOINCREMENT,
                chat_session_id TEXT NOT NULL,
                written_at      INTEGER NOT NULL,
                body            TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_chat_report_versions_chat
                ON chat_report_versions(chat_session_id, id);
            CREATE TABLE IF NOT EXISTS chat_reports (
                chat_session_id TEXT PRIMARY KEY,
                enabled         INTEGER,
                confirmed_at    INTEGER,
                error           TEXT,
                error_at        INTEGER,
                due_at          INTEGER,
                turn_due_at     INTEGER
            );
            CREATE TABLE IF NOT EXISTS dismissed_announcements (
                id TEXT PRIMARY KEY
            );
            CREATE TABLE IF NOT EXISTS chat_report_notes (
                id              INTEGER PRIMARY KEY AUTOINCREMENT,
                chat_session_id TEXT NOT NULL,
                note            TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_chat_report_notes_chat
                ON chat_report_notes(chat_session_id, id);
            CREATE TABLE IF NOT EXISTS ui_state (
                id                       INTEGER PRIMARY KEY CHECK (id = 1),
                onboarding_completed     INTEGER NOT NULL DEFAULT 0,
                tour_completed           INTEGER NOT NULL DEFAULT 0,
                preferred_harness        TEXT,
                preferred_model          TEXT,
                preferred_service_tier   TEXT,
                preferred_permission_mode TEXT,
                preferred_reasoning_level TEXT
            );",
        )?;
        for ddl in [
            "ALTER TABLE native_invocation_identities ADD COLUMN session_id TEXT",
            "ALTER TABLE native_invocation_identities ADD COLUMN created_at INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE chat_usage_samples ADD COLUMN complete INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE runs ADD COLUMN commit_sha TEXT",
            "ALTER TABLE runs ADD COLUMN result_markdown TEXT",
            "ALTER TABLE runs ADD COLUMN cancel_requested INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE chat_reports ADD COLUMN read_version INTEGER",
            "ALTER TABLE runs ADD COLUMN chat_session_id TEXT",
            "ALTER TABLE chat_sessions ADD COLUMN permission_mode TEXT",
            "ALTER TABLE chat_sessions ADD COLUMN service_tier TEXT",
            "ALTER TABLE chat_sessions ADD COLUMN plan_mode INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE chat_sessions ADD COLUMN plan_reset_pending INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE chat_sessions ADD COLUMN reasoning_level TEXT",
            "ALTER TABLE chat_sessions ADD COLUMN archived INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE chat_sessions ADD COLUMN context_usage_json TEXT",
            "ALTER TABLE chat_sessions ADD COLUMN bootstrap_context TEXT",
            "ALTER TABLE chat_sessions ADD COLUMN title_source TEXT",
            "ALTER TABLE chat_sessions ADD COLUMN lit_sources_json TEXT",
            "ALTER TABLE local_projects ADD COLUMN paper_id TEXT",
            "ALTER TABLE local_projects ADD COLUMN github_sync_enabled INTEGER NOT NULL DEFAULT 1",
            "ALTER TABLE local_projects ADD COLUMN workspace_state_json TEXT",
            "ALTER TABLE local_projects ADD COLUMN icon_json TEXT",
            "ALTER TABLE local_projects ADD COLUMN settings_json TEXT",
            "ALTER TABLE local_projects ADD COLUMN proposal_id TEXT",
            "ALTER TABLE chat_project_moves ADD COLUMN proposal_id TEXT",
            "ALTER TABLE chat_project_moves ADD COLUMN scratch INTEGER",
            "ALTER TABLE local_experiments ADD COLUMN chat_session_id TEXT",
            "ALTER TABLE local_experiments ADD COLUMN archived INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE local_experiments ADD COLUMN run_monitor_json TEXT",
            "ALTER TABLE ssh_host_tests ADD COLUMN tools_found INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE ssh_host_tests ADD COLUMN missing_tools TEXT NOT NULL DEFAULT ''",
            "ALTER TABLE chat_run_wakeups ADD COLUMN state TEXT NOT NULL DEFAULT 'pending'",
            "ALTER TABLE chat_run_wakeups ADD COLUMN claim_token TEXT",
            "ALTER TABLE chat_run_wakeups ADD COLUMN claimed_at INTEGER",
            "ALTER TABLE chat_run_wakeups ADD COLUMN delivered_at INTEGER",
            "ALTER TABLE chat_run_wakeups ADD COLUMN monitoring_alerted INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE chat_run_wakeups ADD COLUMN engine_migrated INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE chat_messages ADD COLUMN parent_id TEXT",
            "ALTER TABLE chat_messages ADD COLUMN base_native_session_id TEXT",
            "ALTER TABLE chat_messages ADD COLUMN result_native_session_id TEXT",
            "ALTER TABLE chat_messages ADD COLUMN native_harness TEXT",
            "ALTER TABLE chat_messages ADD COLUMN result_native_message_id TEXT",
            "ALTER TABLE chat_sessions ADD COLUMN native_fork_at TEXT",
            "ALTER TABLE chat_sessions ADD COLUMN active_leaf_id TEXT",
            "ALTER TABLE chat_sessions ADD COLUMN parent_session_id TEXT",
            "ALTER TABLE chat_sessions ADD COLUMN goal TEXT",
            "ALTER TABLE chat_sessions ADD COLUMN autonomy TEXT",
            "ALTER TABLE chat_turns ADD COLUMN flag_input TEXT",
            "ALTER TABLE chat_sessions ADD COLUMN side_parent_session_id TEXT",
            "ALTER TABLE chat_sessions ADD COLUMN side_parent_leaf_id TEXT",
            "ALTER TABLE ui_state ADD COLUMN preferred_service_tier TEXT",
            "ALTER TABLE ui_state ADD COLUMN workspace_state_json TEXT",
            "ALTER TABLE ui_state ADD COLUMN preferred_autonomy TEXT",
            "ALTER TABLE ui_state ADD COLUMN nested_delegation INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE ui_state ADD COLUMN run_banner TEXT NOT NULL DEFAULT 'strip'",
            "ALTER TABLE ui_state ADD COLUMN run_watching INTEGER NOT NULL DEFAULT 1",
            "ALTER TABLE chat_messages ADD COLUMN completed_at INTEGER",
            "ALTER TABLE runs ADD COLUMN cancel_reason TEXT",
            "ALTER TABLE runs ADD COLUMN cancel_unconfirmed TEXT",
            "ALTER TABLE runs ADD COLUMN contact TEXT",
            "ALTER TABLE runs ADD COLUMN spec_digest TEXT",
            "ALTER TABLE runs ADD COLUMN submission_attempt INTEGER NOT NULL DEFAULT 1",
            "ALTER TABLE runs ADD COLUMN submission_fence TEXT",
            "ALTER TABLE runs ADD COLUMN cancel_accepted_at INTEGER",
            "ALTER TABLE runs ADD COLUMN launch_spec TEXT",
            "ALTER TABLE runs ADD COLUMN notify_cursor TEXT",
            "ALTER TABLE runs ADD COLUMN started_at INTEGER",
            "ALTER TABLE ui_state ADD COLUMN opencode_free_models INTEGER NOT NULL DEFAULT 1",
            "ALTER TABLE ui_state ADD COLUMN opencode_review_model TEXT",
            "ALTER TABLE chat_sessions ADD COLUMN profile_id TEXT",
            "ALTER TABLE ui_state ADD COLUMN preferred_profile TEXT",
            "ALTER TABLE ui_state ADD COLUMN favorite_models TEXT",
            "ALTER TABLE ui_state ADD COLUMN hidden_models TEXT",
            "ALTER TABLE ui_state ADD COLUMN hidden_agents TEXT",
            "ALTER TABLE ui_state ADD COLUMN model_section_order TEXT",
            "ALTER TABLE ui_state ADD COLUMN collapsed_model_sections TEXT",
            "ALTER TABLE ui_state ADD COLUMN model_sightings TEXT",
            "ALTER TABLE runs ADD COLUMN waiting_reason TEXT",
            "ALTER TABLE runs ADD COLUMN price_json TEXT",
            "ALTER TABLE runs ADD COLUMN billed_json TEXT",
            "ALTER TABLE runs ADD COLUMN monitor_config_json TEXT",
            "ALTER TABLE runs ADD COLUMN stop_context_json TEXT",
            "ALTER TABLE chat_usage_samples ADD COLUMN cost_micros INTEGER",
            "ALTER TABLE chat_usage_samples ADD COLUMN cost_currency TEXT",
            "ALTER TABLE chat_usage_samples ADD COLUMN recorded_at INTEGER",
            "ALTER TABLE ui_state ADD COLUMN seen_nudges TEXT",
            "ALTER TABLE ui_state ADD COLUMN created_at INTEGER",
            "ALTER TABLE chat_turns ADD COLUMN restart_retried INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE ui_state ADD COLUMN status_for_new_chats INTEGER NOT NULL DEFAULT 1",
            "ALTER TABLE ui_state ADD COLUMN machine_icon TEXT",
            "ALTER TABLE ui_state ADD COLUMN machine_names TEXT",
            "ALTER TABLE ui_state ADD COLUMN reply_suggestions INTEGER NOT NULL DEFAULT 1",
        ] {
            if let Err(error) = schema.execute(ddl, []) {
                if !matches!(
                    &error,
                    rusqlite::Error::SqliteFailure(_, Some(message))
                        if message.starts_with("duplicate column name:")
                ) {
                    return Err(error).with_context(|| format!("Could not apply database update {ddl}"));
                }
            }
        }
        schema.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_chat_usage_samples_recorded
                 ON chat_usage_samples(recorded_at);
             CREATE INDEX IF NOT EXISTS idx_chat_usage_executions_turn
                 ON chat_usage_executions(turn_id);
             CREATE TRIGGER IF NOT EXISTS delete_run_outbox AFTER DELETE ON runs BEGIN
                 DELETE FROM run_notices WHERE run_id = OLD.id;
                 DELETE FROM run_subscriptions WHERE run_id = OLD.id;
             END;
             CREATE TRIGGER IF NOT EXISTS delete_chat_outbox AFTER DELETE ON chat_sessions BEGIN
                 DELETE FROM run_notices WHERE chat_session_id = OLD.id;
                 DELETE FROM run_subscriptions WHERE chat_session_id = OLD.id;
             END;
             CREATE TRIGGER IF NOT EXISTS delete_run_flag_wakes AFTER DELETE ON runs BEGIN
                 DELETE FROM flag_wakes WHERE run_id = OLD.id;
             END;
             CREATE TRIGGER IF NOT EXISTS delete_chat_flag_wakes AFTER DELETE ON chat_sessions BEGIN
                 DELETE FROM flag_wakes WHERE chat_session_id = OLD.id;
             END;",
        )?;
        schema.execute_batch(
            "CREATE TRIGGER IF NOT EXISTS delete_run_dismissals AFTER DELETE ON runs BEGIN
                 DELETE FROM run_dismissals WHERE run_id = OLD.id;
             END;
             CREATE TRIGGER IF NOT EXISTS delete_chat_run_dismissals AFTER DELETE ON chat_sessions BEGIN
                 DELETE FROM run_dismissals WHERE chat_session_id = OLD.id;
             END;
             CREATE TRIGGER IF NOT EXISTS delete_chat_report AFTER DELETE ON chat_sessions BEGIN
                 DELETE FROM chat_reports WHERE chat_session_id = OLD.id;
                 DELETE FROM chat_report_versions WHERE chat_session_id = OLD.id;
                 DELETE FROM chat_report_notes WHERE chat_session_id = OLD.id;
             END;
             CREATE TRIGGER IF NOT EXISTS delete_chat_watch_model AFTER DELETE ON chat_sessions BEGIN
                 DELETE FROM chat_watch_models WHERE chat_session_id = OLD.id;
             END;",
        )?;
        schema.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_chat_messages_native_ids
             ON chat_messages(base_native_session_id, result_native_session_id, session_id);",
        )?;
        schema.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_chat_messages_prompts
             ON chat_messages(session_id) WHERE instr(parts_json, '\"prompt\"') > 0;",
        )?;
        schema.execute_batch(&format!(
            "CREATE INDEX IF NOT EXISTS idx_runs_unsettled ON runs(chat_session_id, id) WHERE {UNSETTLED_RUN};
             CREATE INDEX IF NOT EXISTS idx_runs_experiment ON runs(experiment_id, created_at);
             CREATE INDEX IF NOT EXISTS idx_runs_chat ON runs(chat_session_id, created_at);
             CREATE INDEX IF NOT EXISTS idx_run_notices_terminal ON run_notices(chat_session_id, delivered_at) WHERE kind = 'terminal' AND delivered_at IS NOT NULL;
             CREATE INDEX IF NOT EXISTS idx_chat_turns_completed ON chat_turns(session_id, updated_at) WHERE state = 'completed';
             CREATE INDEX IF NOT EXISTS idx_run_monitor_flags ON run_monitor_events(run_id) WHERE kind = 'flag';
             CREATE INDEX IF NOT EXISTS idx_chat_messages_user ON chat_messages(created_at) WHERE role = 'user';"
        ))?;
        schema.execute_batch("CREATE TRIGGER IF NOT EXISTS delete_signal_collection AFTER DELETE ON runs BEGIN DELETE FROM signal_collections WHERE run_id = OLD.id; END;")?;
        let cleanup_guard_installed: bool = schema.query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_schema
                            WHERE type = 'trigger' AND name = 'protect_remote_cleanup')",
            [],
            |row| row.get(0),
        )?;
        if !cleanup_guard_installed {
            let enqueue_settled = remote_collections_settled("NEW.run_id");
            let queued_settled = remote_collections_settled("remote_cleanups.run_id");
            // Released writers queue the log before publishing the terminal phase. Triggers, so a
            // writer that knows only `log_collections` still owes signals and cannot clean up first.
            schema.execute_batch(&format!(
                "CREATE TRIGGER IF NOT EXISTS queue_remote_signal_collection
                 AFTER INSERT ON log_collections WHEN NEW.done = 0 BEGIN
                     INSERT INTO signal_collections (run_id)
                     SELECT id FROM runs WHERE id = NEW.run_id AND {REMOTE_RUNS}
                     ON CONFLICT(run_id) DO NOTHING;
                 END;
                 CREATE TRIGGER protect_remote_cleanup
                 BEFORE INSERT ON remote_cleanups
                 WHEN NEW.deleted = 0 AND NOT ({enqueue_settled}) BEGIN
                     SELECT RAISE(IGNORE);
                 END;
                 INSERT INTO signal_collections (run_id)
                 SELECT runs.id FROM log_collections JOIN runs ON runs.id = log_collections.run_id
                 WHERE log_collections.done = 0 AND {REMOTE_RUNS}
                 ON CONFLICT(run_id) DO NOTHING;
                 DELETE FROM remote_cleanups WHERE deleted = 0 AND NOT ({queued_settled});"
            ))?;
        }
        schema.execute_batch("CREATE TRIGGER IF NOT EXISTS delete_run_monitor_state AFTER DELETE ON runs BEGIN DELETE FROM run_monitor_state WHERE run_id = OLD.id; END;")?;
        schema.execute_batch("CREATE TRIGGER IF NOT EXISTS delete_run_monitor_events AFTER DELETE ON runs BEGIN DELETE FROM run_monitor_events WHERE run_id = OLD.id; END;")?;
        schema.execute_batch("CREATE TRIGGER IF NOT EXISTS delete_run_watch_counts AFTER DELETE ON runs BEGIN DELETE FROM watch_counts WHERE run_id = OLD.id; END;")?;
        schema.execute_batch(
            "CREATE TRIGGER IF NOT EXISTS delete_run_watch_looks AFTER DELETE ON runs BEGIN
                 DELETE FROM watch_look_runs WHERE run_id = OLD.id;
             END;
             CREATE TRIGGER IF NOT EXISTS delete_chat_watch_looks AFTER DELETE ON chat_sessions BEGIN
                 DELETE FROM watch_look_runs WHERE look_id IN (SELECT id FROM watch_looks WHERE chat_session_id = OLD.id);
                 DELETE FROM watch_looks WHERE chat_session_id = OLD.id;
             END;
             CREATE TRIGGER IF NOT EXISTS delete_empty_watch_look AFTER DELETE ON watch_look_runs BEGIN
                 UPDATE watch_looks SET summary_template = NULL, summary_text = NULL WHERE id = OLD.look_id;
                 DELETE FROM watch_looks WHERE id = OLD.look_id
                   AND NOT EXISTS (SELECT 1 FROM watch_look_runs WHERE look_id = OLD.look_id);
             END;",
        )?;
        schema.execute_batch("CREATE TRIGGER IF NOT EXISTS delete_project_env_vars AFTER DELETE ON local_projects BEGIN DELETE FROM project_env_vars WHERE project_id = OLD.id; END;")?;
        // Released orx versions write a project's whole row from an earlier read; once a scratch
        // repository (`scratch/<id>` in any data directory) has moved out, such a write would point
        // the project back at a folder that is gone.
        schema.execute_batch(
            r"CREATE TRIGGER IF NOT EXISTS keep_promoted_repo_path
             BEFORE UPDATE OF repo_path ON local_projects
             WHEN substr(NEW.repo_path, -length(NEW.id) - 9) IN ('/scratch/' || NEW.id, '\scratch\' || NEW.id)
              AND substr(OLD.repo_path, -length(OLD.id) - 9) NOT IN ('/scratch/' || OLD.id, '\scratch\' || OLD.id)
             BEGIN
                 SELECT RAISE(ABORT, 'This project moved to its own folder while the change was being made. Run the command again to apply it there.');
             END;",
        )?;
        schema.execute_batch("CREATE TRIGGER IF NOT EXISTS delete_log_collection AFTER DELETE ON runs BEGIN DELETE FROM log_collections WHERE run_id = OLD.id; END;")?;
        schema.execute_batch("CREATE TRIGGER IF NOT EXISTS delete_chat_steer_receipts AFTER DELETE ON chat_sessions BEGIN DELETE FROM chat_steer_receipts WHERE session_id = OLD.id; END;")?;
        schema.execute_batch("CREATE TRIGGER IF NOT EXISTS delete_chat_project_move AFTER DELETE ON chat_sessions BEGIN DELETE FROM chat_project_moves WHERE session_id = OLD.id; END;")?;
        schema.execute_batch("CREATE TRIGGER IF NOT EXISTS delete_chat_invocation_identities AFTER DELETE ON chat_sessions BEGIN DELETE FROM native_invocation_identities WHERE session_id = OLD.id; END;")?;
        schema.execute_batch("CREATE TRIGGER IF NOT EXISTS delete_acp_session AFTER DELETE ON chat_sessions BEGIN DELETE FROM acp_sessions WHERE session_id = OLD.id; END;")?;
        schema.execute_batch("CREATE TRIGGER IF NOT EXISTS delete_chat_subscriptions AFTER DELETE ON chat_sessions BEGIN DELETE FROM chat_subscriptions WHERE subscriber_session_id = OLD.id OR target_session_id = OLD.id; END;")?;
        schema.execute_batch("CREATE TRIGGER IF NOT EXISTS delete_chat_delegates AFTER DELETE ON chat_sessions BEGIN DELETE FROM chat_delegates WHERE session_id = OLD.id OR parent_session_id = OLD.id; END;")?;
        schema.execute_batch(swarm::SWARM_SCHEMA_SQL)?;
        schema.execute(
            "DELETE FROM ssh_host_tests
             WHERE reachable = 1 AND tools_found = 0 AND missing_tools = ''",
            [],
        )?;
        migrate_chat_spawns(&schema)?;
        let schema_version: i64 = schema.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if schema_version < 1 {
            schema.execute(
                "UPDATE chat_messages AS m SET parent_id = (
                     SELECT p.id FROM chat_messages p
                     WHERE p.session_id = m.session_id
                       AND (p.created_at, p.rowid) < (m.created_at, m.rowid)
                     ORDER BY p.created_at DESC, p.rowid DESC LIMIT 1
                 ) WHERE m.parent_id IS NULL",
                [],
            )?;
            schema.execute(
                "UPDATE chat_sessions SET active_leaf_id = (
                     SELECT m.id FROM chat_messages m WHERE m.session_id = chat_sessions.id
                     ORDER BY m.created_at DESC, m.rowid DESC LIMIT 1
                 ) WHERE active_leaf_id IS NULL",
                [],
            )?;
            schema.execute(
                "UPDATE chat_messages SET result_native_session_id = (
                     SELECT s.native_session_id FROM chat_sessions s WHERE s.id = session_id
                 ) WHERE id IN (
                     SELECT active_leaf_id FROM chat_sessions WHERE active_leaf_id IS NOT NULL
                 )",
                [],
            )?;
            schema.pragma_update(None, "user_version", 1)?;
        }
        schema.execute_batch(include_str!("store/search.sql"))?;
        schema.execute(
            "DROP INDEX IF EXISTS uidx_local_experiments_project_baseline",
            [],
        )?;
        schema.execute(
            "UPDATE chat_sessions
             SET plan_mode = 1, permission_mode = 'ask'
             WHERE harness = 'codex' AND permission_mode = 'plan'",
            [],
        )?;
        schema.execute(
            "UPDATE chat_sessions
             SET plan_mode = 1, permission_mode = 'auto-approve'
             WHERE harness = 'opencode' AND permission_mode = 'plan'",
            [],
        )?;
        for (harness, old, new) in [
            ("claude-code", "ask", "manual"),
            ("claude-code", "default", "manual"),
            ("claude-code", "accept-edits", "acceptEdits"),
            ("claude-code", "bypass", "bypassPermissions"),
            ("codex", "auto", "approve-for-me"),
            ("codex", "bypass", "full-access"),
            ("codex", "accept-edits", "ask"),
            ("codex", "acceptEdits", "ask"),
            ("opencode", "default", "auto-approve"),
            ("opencode", "bypass", "auto-approve"),
            ("opencode", "ask", "auto-approve"),
            ("opencode", "accept-edits", "auto-approve"),
            ("opencode", "acceptEdits", "auto-approve"),
        ] {
            schema.execute(
                "UPDATE chat_sessions SET permission_mode = ?3
                 WHERE harness = ?1 AND permission_mode = ?2",
                params![harness, old, new],
            )?;
        }
        schema.execute(
            "UPDATE chat_sessions SET permission_mode = 'auto'
             WHERE harness = 'claude-code'
               AND (permission_mode IS NULL OR permission_mode NOT IN
                    ('manual', 'acceptEdits', 'plan', 'auto', 'bypassPermissions'))",
            [],
        )?;
        schema.execute(
            "UPDATE chat_sessions SET permission_mode = 'approve-for-me'
             WHERE harness = 'codex'
               AND (permission_mode IS NULL OR permission_mode NOT IN
                    ('ask', 'approve-for-me', 'full-access'))",
            [],
        )?;
        schema.execute(
            "UPDATE chat_sessions SET permission_mode = 'auto-approve'
             WHERE harness = 'opencode'
               AND (permission_mode IS NULL OR permission_mode NOT IN
                    ('manual', 'auto', 'auto-approve'))",
            [],
        )?;
        schema.execute(
            "INSERT OR IGNORE INTO ui_state (
                 id, onboarding_completed, tour_completed,
                 preferred_harness, preferred_model,
                 preferred_service_tier, preferred_permission_mode, preferred_reasoning_level,
                 created_at
             )
             SELECT 1,
                    EXISTS(SELECT 1 FROM local_projects),
                    EXISTS(SELECT 1 FROM local_projects),
                    harness, model, service_tier, permission_mode, reasoning_level,
                    ?1
             FROM (SELECT 1) seed
             LEFT JOIN chat_sessions ON chat_sessions.id = (
                 SELECT id FROM chat_sessions ORDER BY updated_at DESC LIMIT 1
             )",
            [now_ms()],
        )?;
        schema.execute(
            "UPDATE ui_state SET preferred_permission_mode = 'ask'
             WHERE preferred_harness = 'codex' AND preferred_permission_mode = 'plan'",
            [],
        )?;
        schema.execute(
            "UPDATE ui_state SET preferred_permission_mode = 'auto-approve'
             WHERE preferred_harness = 'opencode' AND preferred_permission_mode = 'plan'",
            [],
        )?;
        schema.execute(
            "UPDATE ui_state SET preferred_permission_mode = 'auto'
             WHERE preferred_harness = 'claude-code' AND preferred_permission_mode = 'plan'",
            [],
        )?;
        for (harness, old, new) in [
            ("claude-code", "ask", "manual"),
            ("claude-code", "default", "manual"),
            ("claude-code", "accept-edits", "acceptEdits"),
            ("claude-code", "bypass", "bypassPermissions"),
            ("codex", "auto", "approve-for-me"),
            ("codex", "bypass", "full-access"),
            ("opencode", "default", "auto-approve"),
            ("opencode", "bypass", "auto-approve"),
        ] {
            schema.execute(
                "UPDATE ui_state SET preferred_permission_mode = ?3
                 WHERE preferred_harness = ?1 AND preferred_permission_mode = ?2",
                params![harness, old, new],
            )?;
        }
        schema.execute(
            "UPDATE ui_state SET preferred_permission_mode = 'auto'
             WHERE preferred_harness = 'claude-code'
               AND preferred_permission_mode NOT IN
                   ('manual', 'acceptEdits', 'plan', 'auto', 'bypassPermissions')",
            [],
        )?;
        schema.execute(
            "UPDATE ui_state SET preferred_permission_mode = 'approve-for-me'
             WHERE preferred_harness = 'codex'
               AND preferred_permission_mode NOT IN ('ask', 'approve-for-me', 'full-access')",
            [],
        )?;
        schema.execute(
            "UPDATE ui_state SET preferred_permission_mode = 'auto-approve'
             WHERE preferred_harness = 'opencode'
               AND preferred_permission_mode NOT IN ('manual', 'auto', 'auto-approve')",
            [],
        )?;
        // NOTE: `reasoning_level` deliberately has NO migration for issue #123,
        // unlike the permission modes above. Rows written by older builds carry
        // an implicit effort (`high`), but every value the old builds wrote is
        // still a value the picker offers, so a blanket reset here would be
        // indistinguishable from — and would silently destroy — a level the user
        // just chose, on the very next open. That is the failure mode the NOTE
        // above warns about. Stale levels are reconciled where the information
        // to do it safely exists: `reconcileReasoning` in `ui/src/api.ts` drops
        // one the selected model doesn't offer, and each harness's mapper drops
        // it again before it can reach a CLI.
        schema.execute(
            "INSERT INTO store_metadata (key, value) VALUES ('schema', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![SCHEMA],
        )?;
        schema.commit()?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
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

    pub fn ui_state(&self) -> Result<StoredUiState> {
        Ok(self.conn.query_row(
            "SELECT onboarding_completed, tour_completed, preferred_harness,
                    preferred_model, preferred_service_tier,
                    preferred_permission_mode, preferred_reasoning_level, workspace_state_json,
                    nested_delegation, opencode_free_models, preferred_profile,
                    favorite_models, hidden_models, model_section_order,
                    collapsed_model_sections, model_sightings, hidden_agents,
                    run_banner, run_watching, seen_nudges,
                    opencode_review_model, created_at, status_for_new_chats, machine_icon,
                    machine_names, reply_suggestions
             FROM ui_state WHERE id = 1",
            [],
            |row| {
                let profile: Option<String> = row.get(10)?;
                let harness = row.get::<_, Option<String>>(2)?;
                let model = row.get::<_, Option<String>>(3)?;
                let service_tier = row.get::<_, Option<String>>(4)?;
                let permission_mode = row.get::<_, Option<String>>(5)?;
                let reasoning_level = row.get::<_, Option<String>>(6)?;
                let workspace_json = row.get::<_, Option<String>>(7)?;
                let list = |index| -> rusqlite::Result<Vec<String>> {
                    Ok(row
                        .get::<_, Option<String>>(index)?
                        .and_then(|json| serde_json::from_str(&json).ok())
                        .unwrap_or_default())
                };
                Ok(StoredUiState {
                    onboarding_completed: row.get(0)?,
                    tour_completed: row.get(1)?,
                    preferred_agent: harness.map(|harness| StoredAgentSelection {
                        profile,
                        harness,
                        model,
                        service_tier,
                        permission_mode,
                        reasoning_level,
                    }),
                    workspace: workspace_json
                        .as_deref()
                        .and_then(GlobalWorkspaceState::from_stored),
                    nested_delegation: row.get(8)?,
                    opencode_free_models: row.get(9)?,
                    opencode_review_model: row.get(20)?,
                    favorite_models: list(11)?,
                    hidden_models: list(12)?,
                    hidden_agents: list(16)?,
                    model_section_order: list(13)?,
                    collapsed_model_sections: list(14)?,
                    model_sightings: row
                        .get::<_, Option<String>>(15)?
                        .and_then(|json| serde_json::from_str(&json).ok()),
                    run_banner: RunBannerLevel::parse(&row.get::<_, String>(17)?)
                        .unwrap_or(RunBannerLevel::Strip),
                    run_watching: row.get(18)?,
                    seen_nudges: list(19)?,
                    created_at: row.get(21)?,
                    status_for_new_chats: row.get(22)?,
                    machine_icon: row
                        .get::<_, Option<String>>(23)?
                        .and_then(|json| serde_json::from_str(&json).ok()),
                    machine_names: row
                        .get::<_, Option<String>>(24)?
                        .and_then(|json| serde_json::from_str(&json).ok())
                        .unwrap_or_default(),
                    reply_suggestions: row.get(25)?,
                })
            },
        )?)
    }

    pub fn dismiss_announcement(&self, id: &str) -> Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO dismissed_announcements (id) VALUES (?1)",
            [id],
        )?;
        Ok(())
    }

    pub fn announcement_dismissed(&self, id: &str) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM dismissed_announcements WHERE id = ?1)",
            [id],
            |row| row.get(0),
        )?)
    }

    pub fn set_run_banner(&self, level: RunBannerLevel) -> Result<()> {
        self.conn.execute(
            "UPDATE ui_state SET run_banner = ?1 WHERE id = 1",
            [level.as_str()],
        )?;
        Ok(())
    }

    pub fn set_run_watching(&self, on: bool) -> Result<()> {
        self.conn
            .execute("UPDATE ui_state SET run_watching = ?1 WHERE id = 1", [on])?;
        Ok(())
    }

    pub fn set_machine_icon(&self, icon: Option<&serde_json::Value>) -> Result<()> {
        let json = icon.map(serde_json::to_string).transpose()?;
        self.conn.execute(
            "UPDATE ui_state SET machine_icon = ?1 WHERE id = 1",
            params![json],
        )?;
        Ok(())
    }

    pub fn set_reply_suggestions(&self, on: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE ui_state SET reply_suggestions = ?1 WHERE id = 1",
            [on],
        )?;
        Ok(())
    }

    pub fn set_status_for_new_chats(&self, on: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE ui_state SET status_for_new_chats = ?1 WHERE id = 1",
            [on],
        )?;
        Ok(())
    }

    pub fn set_onboarding_completed(&self, completed: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE ui_state SET onboarding_completed = ?1 WHERE id = 1",
            params![completed],
        )?;
        Ok(())
    }

    pub fn set_global_workspace_state(&self, workspace: &GlobalWorkspaceState) -> Result<()> {
        workspace.validate()?;
        self.conn.execute(
            "UPDATE ui_state SET workspace_state_json = ?1 WHERE id = 1",
            params![serde_json::to_string(workspace)?],
        )?;
        Ok(())
    }

    pub fn project_workspace_state(&self, id: &str) -> Result<Option<WorkspaceState>> {
        let json: Option<String> = self.conn.query_row(
            "SELECT workspace_state_json FROM local_projects WHERE id = ?1",
            params![id],
            |row| row.get(0),
        )?;
        Ok(json.as_deref().and_then(WorkspaceState::from_stored))
    }

    pub fn set_project_workspace_state(
        &self,
        id: &str,
        workspace: &WorkspaceState,
    ) -> Result<bool> {
        workspace.validate()?;
        Ok(self.conn.execute(
            "UPDATE local_projects SET workspace_state_json = ?2 WHERE id = ?1",
            params![id, serde_json::to_string(workspace)?],
        )? > 0)
    }

    pub fn chat_lit_sources(&self, id: &str) -> Result<Option<Vec<String>>> {
        let json: Option<String> = self
            .conn
            .query_row(
                "SELECT lit_sources_json FROM chat_sessions WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        json.map(|json| {
            serde_json::from_str(&json).with_context(|| {
                format!("The literature sources saved for chat {id} are unreadable.")
            })
        })
        .transpose()
    }

    pub fn set_chat_lit_sources(&self, id: &str, disabled: Option<&[String]>) -> Result<bool> {
        let json = disabled.map(serde_json::to_string).transpose()?;
        Ok(self.conn.execute(
            "UPDATE chat_sessions SET lit_sources_json = ?2 WHERE id = ?1",
            params![id, json],
        )? > 0)
    }

    pub fn project_settings(&self, id: &str) -> Result<ProjectSettings> {
        let json: Option<String> = self
            .conn
            .query_row(
                "SELECT settings_json FROM local_projects WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        json.map_or(Ok(ProjectSettings::default()), |json| {
            serde_json::from_str(&json)
                .with_context(|| format!("The settings saved for project {id} are unreadable."))
        })
    }

    pub fn update_project_settings(
        &self,
        id: &str,
        edit: impl FnOnce(&mut ProjectSettings),
    ) -> Result<ProjectSettings> {
        let tx = self.begin_immediate()?;
        if self.get_local_project(id)?.is_none() {
            return Err(anyhow!("Project {id} is not registered in the orx store."));
        }
        let mut settings = self.project_settings(id)?;
        edit(&mut settings);
        self.conn.execute(
            "UPDATE local_projects SET settings_json = ?2 WHERE id = ?1",
            params![id, serde_json::to_string(&settings)?],
        )?;
        tx.commit()?;
        Ok(settings)
    }

    pub fn set_tour_completed(&self, completed: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE ui_state SET tour_completed = ?1 WHERE id = 1",
            params![completed],
        )?;
        Ok(())
    }

    pub fn set_nested_delegation(&self, allowed: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE ui_state SET nested_delegation = ?1 WHERE id = 1",
            params![allowed],
        )?;
        Ok(())
    }

    pub fn set_ui_json(&self, column: &'static str, value: &impl Serialize) -> Result<()> {
        self.conn.execute(
            &format!("UPDATE ui_state SET {column} = ?1 WHERE id = 1"),
            params![serde_json::to_string(value)?],
        )?;
        Ok(())
    }

    pub fn set_opencode_review_model(&self, model: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE ui_state SET opencode_review_model = ?1 WHERE id = 1",
            params![model],
        )?;
        Ok(())
    }

    pub fn set_opencode_free_models(&self, offered: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE ui_state SET opencode_free_models = ?1 WHERE id = 1",
            params![offered],
        )?;
        Ok(())
    }

    pub fn set_preferred_agent(&self, selection: &StoredAgentSelection) -> Result<()> {
        self.conn.execute(
            "UPDATE ui_state
             SET preferred_harness = ?1, preferred_model = ?2,
                 preferred_service_tier = ?3,
                 preferred_permission_mode = ?4, preferred_reasoning_level = ?5, preferred_profile = ?6
             WHERE id = 1",
            params![
                selection.harness,
                selection.model,
                selection.service_tier,
                selection.permission_mode,
                selection.reasoning_level,
                selection.profile,
            ],
        )?;
        Ok(())
    }

    pub fn upsert_run(&self, run: &StoredRun) -> Result<()> {
        let status = RunStatus::parse(&run.status)
            .ok_or_else(|| anyhow!("Unknown run status: {}", run.status))?;
        let tx = self
            .conn
            .is_autocommit()
            .then(|| self.begin())
            .transpose()?;
        self.conn.execute(
            "INSERT INTO runs (id, experiment_id, project_id, status, backend_json, command,
                               created_at, updated_at, ended_at, exit_code,
                               commit_sha, result_markdown, cancel_requested,
                               chat_session_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
             ON CONFLICT(id) DO UPDATE SET
               backend_json = excluded.backend_json,
               commit_sha = excluded.commit_sha",
            params![
                run.id,
                run.experiment_id,
                run.project_id,
                run.status,
                run.backend_json,
                run.command,
                run.created_at,
                run.updated_at,
                run.ended_at,
                run.exit_code,
                run.commit_sha,
                run.result_markdown,
                run.cancel_requested,
                run.chat_session_id,
            ],
        )?;
        if self.update_status(&run.id, status, run.ended_at, run.exit_code)? {
            self.conn.execute(
                "UPDATE runs SET result_markdown = ?2, updated_at = ?3 WHERE id = ?1",
                params![run.id, run.result_markdown, run.updated_at],
            )?;
        }
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(())
    }

    pub fn update_status(
        &self,
        run_id: &str,
        status: RunStatus,
        ended_at: Option<i64>,
        exit_code: Option<i64>,
    ) -> Result<bool> {
        let tx = self
            .conn
            .is_autocommit()
            .then(|| self.begin())
            .transpose()?;
        let applied = self.conn.execute(
            "UPDATE runs SET status = ?2, updated_at = ?3, ended_at = COALESCE(?4, ended_at),
                             exit_code = COALESCE(?5, exit_code)
             WHERE id = ?1 AND ((status = 'starting' AND ?6) OR (status = 'running' AND ?7))",
            params![
                run_id,
                status.as_str(),
                now_ms(),
                ended_at,
                exit_code,
                RunStatus::Starting.can_transition_to(status),
                RunStatus::Running.can_transition_to(status),
            ],
        )?;
        if applied == 1 && status.is_terminal() {
            self.stage_run_terminal(run_id, status)?;
        }
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(applied == 1)
    }

    pub fn get_run(&self, run_id: &str) -> Result<Option<StoredRun>> {
        let run = self
            .conn
            .query_row(
                &format!("{SELECT_RUN} WHERE id = ?1"),
                params![run_id],
                row_to_run,
            )
            .optional()?;
        Ok(run)
    }

    pub fn latest_chat_run(&self, session_id: &str) -> Result<Option<StoredRun>> {
        Ok(self
            .conn
            .query_row(
                &format!("{SELECT_RUN} WHERE chat_session_id = ?1 ORDER BY created_at DESC, id DESC LIMIT 1"),
                params![session_id],
                row_to_run,
            )
            .optional()?)
    }

    pub fn list_runs(&self, limit: usize) -> Result<Vec<StoredRun>> {
        let mut stmt = self
            .conn
            .prepare(&format!("{SELECT_RUN} ORDER BY created_at DESC LIMIT ?1"))?;
        let rows = stmt.query_map(params![limit as i64], row_to_run)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub(crate) fn pending_work(&self, working: &[String]) -> Result<PendingWork> {
        let mut statement = self.conn.prepare(
            "SELECT s.project_id, p.name, s.id, s.side_parent_session_id, s.harness, NULLIF(TRIM(s.title), '')
             FROM chat_sessions s LEFT JOIN local_projects p ON p.id = s.project_id
             WHERE s.id IN (SELECT value FROM json_each(?1))
             ORDER BY s.updated_at DESC",
        )?;
        let agents = statement
            .query_map([serde_json::to_string(working)?], |row| {
                Ok(PendingAgent {
                    project_id: row.get(0)?,
                    project: row.get(1)?,
                    session_id: row.get(2)?,
                    side_parent_id: row.get(3)?,
                    harness: row.get(4)?,
                    title: row.get(5)?,
                    resumes_after_restart: false,
                })
            })?
            .collect::<std::result::Result<_, _>>()?;

        let mut statement = self.conn.prepare(
            "SELECT r.status, r.project_id, p.name, r.experiment_id, r.id,
                    COALESCE(r.chat_session_id, e.chat_session_id),
                    COALESCE(NULLIF(e.title, ''), e.slug, r.id),
                    COALESCE(json_extract(r.launch_spec, '$.kind'),
                             json_extract(r.backend_json, '$.handle.descriptor.kind'),
                             json_extract(r.backend_json, '$.kind')),
                    r.launch_spec IS NOT NULL
                        AND json_extract(r.backend_json, '$.handle.type') IS NOT 'Legacy',
                    (EXISTS(SELECT 1 FROM run_notices n WHERE n.run_id = r.id
                           AND n.delivered_at IS NULL AND n.retired_at IS NULL)
                     OR EXISTS(SELECT 1 FROM flag_wakes w WHERE w.run_id = r.id
                               AND w.delivered_at IS NULL AND w.retired_at IS NULL))
             FROM runs r
             LEFT JOIN local_experiments e ON e.id = r.experiment_id
             LEFT JOIN local_projects p ON p.id = r.project_id
             ORDER BY r.created_at",
        )?;
        let mut rows = statement.query([])?;
        let mut runs = Vec::new();
        while let Some(row) = rows.next()? {
            let status: String = row.get(0)?;
            let backend: Option<String> = row.get(7)?;
            let engine_owned: bool = row.get(8)?;
            let unreported: bool = row.get(9)?;
            let phase = crate::engine::Phase::parse(&status)
                .ok_or_else(|| anyhow!("Unknown run status: {status}"))?;
            let after_quit = match (phase.is_terminal(), backend.as_deref(), engine_owned) {
                (true, _, _) if unreported => AfterQuit::Reports,
                (true, _, _) => continue,
                (false, Some("local_job" | "tinker_job"), _)
                | (false, Some("vercel_job" | "openresearch_job"), true) => AfterQuit::NeedsApp,
                (false, _, _) => AfterQuit::Continues,
            };
            runs.push(PendingRun {
                project_id: row.get(1)?,
                project: row.get(2)?,
                experiment_id: row.get(3)?,
                run_id: row.get(4)?,
                session_id: row.get(5)?,
                name: row.get(6)?,
                backend,
                after_quit,
            });
        }
        Ok(PendingWork { agents, runs })
    }

    pub fn count_active_runs(&self) -> Result<usize> {
        let mut statement = self
            .conn
            .prepare("SELECT id FROM runs WHERE status IN ('submitting', 'starting', 'running')")?;
        let active = statement
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<std::result::Result<std::collections::HashSet<_>, _>>()?;
        let mut count = active.len();
        let entries = match std::fs::read_dir(self.data_dir.join("local-runs")) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(count),
            Err(_) => return Ok(count + 1),
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(_) => return Ok(count + 1),
            };
            if active.contains(entry.file_name().to_string_lossy().as_ref()) {
                continue;
            }
            if crate::jobs::localbox::orphaned_job_is_running(&entry.path()).unwrap_or(true) {
                count += 1;
            }
        }
        Ok(count)
    }

    pub fn list_engine_runs(&self) -> Result<Vec<StoredRun>> {
        let mut stmt = self.conn.prepare(&format!(
            "{SELECT_RUN} WHERE status IN ('submitting', 'starting', 'running') OR contact IS NOT NULL"
        ))?;
        let rows = stmt.query_map([], row_to_run)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn list_active_runs(&self) -> Result<Vec<StoredRun>> {
        let mut stmt = self.conn.prepare(&format!(
            "{SELECT_RUN} WHERE status IN ('starting', 'running') ORDER BY created_at DESC"
        ))?;
        let rows = stmt.query_map([], row_to_run)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn recent_runs_by_project(&self, project_id: &str, limit: usize) -> Result<Vec<StoredRun>> {
        let mut stmt = self.conn.prepare(&format!(
            "{SELECT_RUN} WHERE project_id = ?1 ORDER BY created_at DESC LIMIT ?2"
        ))?;
        let rows = stmt.query_map(params![project_id, limit as i64], row_to_run)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn list_runs_by_project(&self, project_id: &str) -> Result<Vec<StoredRun>> {
        let mut stmt = self.conn.prepare(&format!(
            "{SELECT_RUN} WHERE project_id = ?1 ORDER BY created_at DESC"
        ))?;
        let rows = stmt.query_map(params![project_id], row_to_run)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn list_runs_by_experiment(&self, experiment_id: &str) -> Result<Vec<StoredRun>> {
        let mut stmt = self.conn.prepare(&format!(
            "{SELECT_RUN} WHERE experiment_id = ?1 ORDER BY created_at DESC"
        ))?;
        let rows = stmt.query_map(params![experiment_id], row_to_run)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn latest_run_for_experiment(&self, experiment_id: &str) -> Result<Option<StoredRun>> {
        let run = self
            .conn
            .query_row(
                &format!("{SELECT_RUN} WHERE experiment_id = ?1 ORDER BY created_at DESC LIMIT 1"),
                params![experiment_id],
                row_to_run,
            )
            .optional()?;
        Ok(run)
    }

    pub fn chat_active_runs(&self) -> Result<Vec<(String, StoredRun)>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT * FROM (
                 SELECT chat_session_id AS chat, r.* FROM ({SELECT_RUN}) r
                 WHERE chat_session_id IS NOT NULL
                 UNION SELECT s.chat_session_id AS chat, r.* FROM run_subscriptions s
                 JOIN ({SELECT_RUN}) r ON r.id = s.run_id
             ) WHERE status IN ('submitting', 'starting', 'running')
             ORDER BY chat, id"
        ))?;
        let rows = stmt.query_map([], |row| {
            let chat: String = row.get(0)?;
            let run = row_to_run_at(row, 1)?;
            Ok((chat, run))
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn chat_shown_runs(&self) -> Result<Vec<StoredChatShownRun>> {
        let mut stmt = self.conn.prepare(&shown_runs_sql())?;
        let rows = stmt.query_map([], |row| {
            Ok(StoredChatShownRun {
                session_id: row.get(0)?,
                experiment_name: row.get(1)?,
                experiment_slug: row.get(2)?,
                run_no: row.get(3)?,
                run_count: row.get(4)?,
                run: row_to_run_at(row, 5)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn dismiss_chat_run(&mut self, session_id: &str, run_id: &str) -> Result<RunDismissal> {
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let state = tx.query_row(
            "SELECT status, contact, cancel_unconfirmed FROM runs r WHERE id = ?2
             AND EXISTS (SELECT 1 FROM chat_sessions WHERE id = ?1)
             AND (chat_session_id = ?1 OR EXISTS (
                 SELECT 1 FROM run_subscriptions s WHERE s.run_id = r.id AND s.chat_session_id = ?1))",
            params![session_id, run_id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?, row.get::<_, Option<String>>(2)?)),
        ).optional()?;
        let Some((status, contact, unconfirmed)) = state else {
            return Ok(RunDismissal::NotAssociated);
        };
        if !is_terminal_status(&status) {
            return Ok(RunDismissal::Refused(
                "This run is still active. Stop it before dismissing it.",
            ));
        }
        let Ok(contact) = contact
            .as_deref()
            .map(serde_json::from_str::<Contact>)
            .transpose()
        else {
            return Ok(RunDismissal::Refused(
                "This run's process state was written by a newer orx, so this one cannot tell whether its processes have stopped. Update orx before dismissing it.",
            ));
        };
        if matches!(contact, Some(Contact::Stopping { .. })) {
            return Ok(RunDismissal::Refused("This run has processes that are still stopping. Wait for them to stop before dismissing it."));
        }
        if unconfirmed.is_some() {
            return Ok(RunDismissal::Refused(
                "This run's stop is not confirmed. Check its processes before dismissing it.",
            ));
        }
        tx.execute(
            "INSERT INTO run_dismissals (chat_session_id, run_id) VALUES (?1, ?2)
             ON CONFLICT(chat_session_id, run_id) DO NOTHING",
            params![session_id, run_id],
        )?;
        tx.commit()?;
        Ok(RunDismissal::Dismissed)
    }

    pub fn record_chat_delegate(
        &self,
        child: &str,
        parent: &str,
        may_delegate: bool,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO chat_delegates (session_id, parent_session_id, may_delegate, created_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![child, parent, may_delegate, now_ms()],
        )?;
        Ok(())
    }

    pub fn remove_chat_delegate(&self, id: &str) -> Result<bool> {
        Ok(self
            .conn
            .execute("DELETE FROM chat_delegates WHERE session_id = ?1", [id])?
            == 1)
    }

    pub fn chat_delegates_of(&self, parent: &str) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT session_id FROM chat_delegates WHERE parent_session_id = ?1
             ORDER BY created_at, session_id",
        )?;
        let rows = stmt.query_map([parent], |row| row.get(0))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn delegation(&self, id: &str) -> Result<Delegation> {
        Ok(self.conn.query_row(
            "WITH RECURSIVE chain(id, depth) AS (
                 SELECT ?1, 0
                 UNION ALL
                 SELECT d.parent_session_id, chain.depth + 1 FROM chain
                 JOIN chat_delegates d ON d.session_id = chain.id
             )
             SELECT (SELECT MAX(depth) FROM chain), d.parent_session_id,
                    COALESCE(d.may_delegate, 1)
             FROM (SELECT 1) LEFT JOIN chat_delegates d ON d.session_id = ?1",
            params![id],
            |row| {
                Ok(Delegation {
                    depth: row.get(0)?,
                    parent: row.get(1)?,
                    may_delegate: row.get(2)?,
                })
            },
        )?)
    }

    pub fn subscribe_chat(
        &self,
        subscriber: &str,
        target: &str,
        told_turn_id: Option<&str>,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO chat_subscriptions
             (subscriber_session_id, target_session_id, told_turn_id, created_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![subscriber, target, told_turn_id, now_ms()],
        )?;
        Ok(())
    }

    pub fn pause_chat_subscription(&self, subscriber: &str, target: &str) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE chat_subscriptions SET paused = 1
             WHERE subscriber_session_id = ?1 AND target_session_id = ?2",
            params![subscriber, target],
        )? == 1)
    }

    pub fn unsubscribe_chat(&self, subscriber: &str, target: &str) -> Result<bool> {
        Ok(self.conn.execute(
            "DELETE FROM chat_subscriptions
             WHERE subscriber_session_id = ?1 AND target_session_id = ?2 AND paused = 0",
            params![subscriber, target],
        )? == 1)
    }

    pub fn list_chat_subscriptions(
        &self,
        subscriber: Option<&str>,
    ) -> Result<Vec<ChatSubscription>> {
        let mut stmt = self.conn.prepare(&format!(
            "WITH {LATEST_SUBSCRIBED_TURNS}
             SELECT subscriber_session_id, target_session_id, paused, told_prompt_id, pending
             FROM latest
             WHERE ?1 IS NULL OR subscriber_session_id = ?1
             ORDER BY created_at, target_session_id"
        ))?;
        let rows = stmt.query_map([subscriber], |row| {
            Ok(ChatSubscription {
                subscriber_session_id: row.get(0)?,
                target_session_id: row.get(1)?,
                paused: row.get(2)?,
                told_prompt_id: row.get(3)?,
                outstanding: row.get(4)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn list_ready_chat_subscriptions(&self) -> Result<Vec<ReadyChatSubscription>> {
        let mut stmt = self.conn.prepare(&format!(
            "WITH {LATEST_SUBSCRIBED_TURNS}
             SELECT subscriber_session_id, target_session_id, turn_id, state,
                    assistant_message_id, created_at, told_turn_id
             FROM latest l
             WHERE l.idle AND l.paused = 0
               AND l.told_turn_id IS NOT l.turn_id
               AND (l.claim_token IS NULL OR l.claimed_at < ?1)
               AND NOT EXISTS (
                   SELECT 1 FROM latest own
                   JOIN chat_delegates d ON d.session_id = own.target_session_id
                       AND d.parent_session_id = own.subscriber_session_id
                   WHERE own.subscriber_session_id = l.target_session_id
                     AND own.pending
               )
             ORDER BY l.updated_at"
        ))?;
        let rows = stmt.query_map([expired_before(CHAT_SUBSCRIPTION_CLAIM_TTL)], |row| {
            Ok(ReadyChatSubscription {
                subscriber_session_id: row.get(0)?,
                target_session_id: row.get(1)?,
                turn_id: row.get(2)?,
                turn_state: row.get(3)?,
                assistant_message_id: row.get(4)?,
                subscribed_at: row.get(5)?,
                told_turn_id: row.get(6)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn untold_chat_answers(&self, ready: &ReadyChatSubscription) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT e.assistant_message_id FROM chat_turns e
             JOIN chat_turns now ON now.id = ?2
             WHERE e.session_id = ?1 AND e.id != now.id
               AND e.state IN ('completed', 'failed', 'interrupted')
               AND e.updated_at >= ?3
               AND (e.created_at, e.rowid) < (now.created_at, now.rowid)
               AND NOT EXISTS (
                   SELECT 1 FROM chat_turns told WHERE told.id = ?4
                     AND (e.created_at, e.rowid) <= (told.created_at, told.rowid)
               )
             ORDER BY e.created_at, e.rowid",
        )?;
        let rows = stmt.query_map(
            params![
                ready.target_session_id,
                ready.turn_id,
                ready.subscribed_at,
                ready.told_turn_id
            ],
            |row| row.get(0),
        )?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn claim_chat_subscription(
        &self,
        subscriber: &str,
        target: &str,
        event: ToldEvent,
    ) -> Result<Option<String>> {
        let token = uuid::Uuid::new_v4().to_string();
        let (told, id, newer) = match event {
            ToldEvent::Turn(id) => (
                "told_turn_id",
                id,
                "AND NOT EXISTS (
                     SELECT 1 FROM chat_turns e JOIN chat_turns t ON t.id = told_turn_id
                     WHERE e.id = ?3 AND (e.created_at, e.rowid) <= (t.created_at, t.rowid)
                 )",
            ),
            ToldEvent::Prompt(id) => ("told_prompt_id", id, ""),
        };
        let claimed = self.conn.execute(
            &format!(
                "UPDATE chat_subscriptions SET claim_token = ?4, claimed_at = ?5
                 WHERE subscriber_session_id = ?1 AND target_session_id = ?2
                   AND {told} IS NOT ?3 {newer}
                   AND (claim_token IS NULL OR claimed_at < ?6)"
            ),
            params![
                subscriber,
                target,
                id,
                token,
                now_ms(),
                expired_before(CHAT_SUBSCRIPTION_CLAIM_TTL)
            ],
        )?;
        Ok((claimed == 1).then_some(token))
    }

    pub fn settle_chat_subscription(
        &self,
        subscriber: &str,
        target: &str,
        token: &str,
        told: Option<ToldEvent>,
    ) -> Result<bool> {
        let (turn, prompt) = match told {
            Some(ToldEvent::Turn(id)) => (Some(id), None),
            Some(ToldEvent::Prompt(id)) => (None, Some(id)),
            None => (None, None),
        };
        let settled = self.conn.execute(
            "UPDATE chat_subscriptions
             SET claim_token = NULL, claimed_at = NULL,
                 told_turn_id = COALESCE(?4, told_turn_id),
                 told_prompt_id = COALESCE(?5, told_prompt_id)
             WHERE subscriber_session_id = ?1 AND target_session_id = ?2 AND claim_token = ?3",
            params![subscriber, target, token, turn, prompt],
        )?;
        Ok(settled == 1)
    }

    pub fn chat_turn_leased(&self, chat_session_id: &str) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM chat_turn_leases WHERE chat_session_id = ?1 AND heartbeat_at >= ?2)",
            params![chat_session_id, expired_before(CHAT_TURN_LEASE_TTL)], |row| row.get(0),
        )?)
    }

    pub fn claim_chat_turn(
        &self,
        chat_session_id: &str,
        token: &str,
        held: &[String],
    ) -> Result<bool> {
        self.clear_stale_data_dir_move_lease()?;
        expire_turn_leases(&self.conn, held)?;
        self.conn.execute(
            "DELETE FROM chat_turn_leases
             WHERE NOT EXISTS (
                 SELECT 1 FROM chat_sessions
                 WHERE chat_sessions.id = chat_turn_leases.chat_session_id
             )",
            [],
        )?;
        let claimed = self.conn.execute(
            "INSERT OR IGNORE INTO chat_turn_leases
                 (chat_session_id, claim_token, heartbeat_at)
             SELECT ?1, ?2, ?3
             WHERE NOT EXISTS (SELECT 1 FROM data_dir_move_lease WHERE id = 1)",
            params![chat_session_id, token, now_ms()],
        )?;
        Ok(claimed == 1)
    }

    pub fn renew_chat_turn(&self, chat_session_id: &str, token: &str) -> Result<bool> {
        let renewed = self.conn.execute(
            "UPDATE chat_turn_leases SET heartbeat_at = ?3
             WHERE chat_session_id = ?1 AND claim_token = ?2",
            params![chat_session_id, token, now_ms()],
        )?;
        Ok(renewed == 1)
    }

    pub fn write_chat_turn_checkpoint(&self, checkpoint: TurnCheckpointWrite<'_>) -> Result<()> {
        write_turn_checkpoint(&self.conn, checkpoint)
    }

    pub fn chat_turn_checkpoint(&self, turn_id: &str) -> Result<Option<StoredTurnCheckpoint>> {
        Ok(self
            .conn
            .query_row(
                "SELECT keep_id, offset, state_json FROM chat_turn_checkpoints WHERE turn_id = ?1",
                params![turn_id],
                |row| {
                    Ok(StoredTurnCheckpoint {
                        keep_id: row.get(0)?,
                        offset: row.get::<_, i64>(1)? as u64,
                        state_json: row.get(2)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn clear_chat_turn_leases(&self) -> Result<()> {
        self.conn.execute("DELETE FROM chat_turn_leases", [])?;
        Ok(())
    }

    pub fn release_chat_turn(&self, chat_session_id: &str, token: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM chat_turn_leases
             WHERE chat_session_id = ?1 AND claim_token = ?2",
            params![chat_session_id, token],
        )?;
        Ok(())
    }

    pub fn claim_data_dir_move(&self, token: &str, held: &[String]) -> Result<bool> {
        expire_turn_leases(&self.conn, held)?;
        self.clear_stale_data_dir_move_lease()?;
        let claimed = self.conn.execute(
            "INSERT OR IGNORE INTO data_dir_move_lease (id, claim_token, heartbeat_at)
             SELECT 1, ?1, ?2
             WHERE NOT EXISTS (SELECT 1 FROM chat_turn_leases)",
            params![token, now_ms()],
        )?;
        Ok(claimed == 1)
    }

    fn clear_stale_data_dir_move_lease(&self) -> Result<()> {
        let token = self
            .conn
            .query_row(
                "SELECT claim_token FROM data_dir_move_lease WHERE id = 1",
                [],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        let Some(token) = token else {
            return Ok(());
        };
        let lock = open_lifecycle_lock_at(&data_dir_move_lock_path())?;
        match lock.try_read() {
            Ok(_guard) => {
                self.conn.execute(
                    "DELETE FROM data_dir_move_lease WHERE id = 1 AND claim_token = ?1",
                    params![token],
                )?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(error) => return Err(error.into()),
        }
        Ok(())
    }

    pub fn release_data_dir_move(&self, token: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM data_dir_move_lease WHERE id = 1 AND claim_token = ?1",
            params![token],
        )?;
        Ok(())
    }

    pub fn request_cancel(&self, run_id: &str, reason: &str) -> Result<bool> {
        let changed = self.conn.execute(
            "UPDATE runs SET cancel_requested = 1, cancel_reason = ?2, updated_at = ?3
             WHERE id = ?1 AND cancel_requested = 0 AND status IN ('starting', 'running')",
            params![run_id, reason, now_ms()],
        )?;
        Ok(changed == 1)
    }

    pub fn set_result_markdown(&self, run_id: &str, markdown: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE runs SET result_markdown = ?2, updated_at = ?3 WHERE id = ?1",
            params![run_id, markdown, now_ms()],
        )?;
        Ok(())
    }

    pub fn submission_handle(&self, run_id: &str) -> Result<Option<String>> {
        match std::fs::read_to_string(self.run_artifact_path(SUBMISSION_HANDLE, run_id)) {
            Ok(json) => Ok(Some(json)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    pub fn set_backend_json(&self, run_id: &str, backend_json: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE runs SET backend_json = ?2, updated_at = ?3 WHERE id = ?1",
            params![run_id, backend_json, now_ms()],
        )?;
        Ok(())
    }

    pub fn create_demo_snapshot(
        &self,
        project: &LocalProject,
        experiments: &[crate::local::model::LocalExperiment],
        run: &StoredRun,
        sessions: &[StoredChatSession],
        messages: &[StoredChatMessage],
    ) -> Result<bool> {
        let tx = self.begin()?;
        let inserted = tx.execute(
            &format!("INSERT OR IGNORE INTO local_projects ({PROJECT_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)"),
            params![
                project.id,
                project.name,
                project.slug,
                project.github_owner,
                project.github_repo,
                project.github_sync_enabled,
                project.baseline_branch,
                project.repo_path,
                project.run_command,
                project.paper_id,
                project.created_at,
                project.updated_at,
                project.icon.as_ref().map(std::string::ToString::to_string),
                project.proposal,
            ],
        )?;
        if inserted == 0 {
            tx.commit()?;
            return Ok(false);
        }
        for experiment in experiments {
            tx.execute(
                &format!("INSERT INTO local_experiments ({EXPERIMENT_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)"),
                params![
                    experiment.id,
                    experiment.project_id,
                    experiment.parent_experiment_id,
                    experiment.slug,
                    experiment.branch_name,
                    experiment.title,
                    experiment.description,
                    experiment.run_command,
                    experiment.agent_status,
                    experiment.created_at,
                    experiment.updated_at,
                    experiment.chat_session_id,
                    experiment.archived,
                ],
            )?;
        }
        tx.execute(
            "INSERT INTO runs (id, experiment_id, project_id, status, backend_json, command,
                               created_at, updated_at, ended_at, exit_code, commit_sha,
                               result_markdown, cancel_requested, chat_session_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                run.id,
                run.experiment_id,
                run.project_id,
                run.status,
                run.backend_json,
                run.command,
                run.created_at,
                run.updated_at,
                run.ended_at,
                run.exit_code,
                run.commit_sha,
                run.result_markdown,
                run.cancel_requested,
                run.chat_session_id,
            ],
        )?;
        for session in sessions {
            tx.execute(
                "INSERT INTO chat_sessions (id, project_id, harness, native_session_id, title,
                                            title_source, model, service_tier, permission_mode, plan_mode,
                                            plan_reset_pending, reasoning_level,
                                            archived, context_usage_json, bootstrap_context,
                                            active_leaf_id, created_at, updated_at, side_parent_session_id, side_parent_leaf_id, profile_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)",
                params![
                    session.id,
                    session.project_id,
                    session.harness,
                    session.native_session_id,
                    session.title,
                    session.title_source,
                    session.model,
                    session.service_tier,
                    session.permission_mode,
                    session.plan_mode,
                    session.plan_reset_pending,
                    session.reasoning_level,
                    session.archived,
                    session.context_usage_json,
                    session.bootstrap_context,
                    session.active_leaf_id,
                    session.created_at,
                    session.updated_at,
                    session.side_parent_session_id,
                    session.side_parent_leaf_id,
                    session.profile_id,
                ],
            )?;
            if let Some(state) = self.acp_launch_for_session(session)? {
                self.save_acp_session_state(&session.id, &state)?;
            }
        }
        for message in messages {
            tx.execute(
                "INSERT INTO chat_messages (id, session_id, role, parts_json, created_at,
                                            parent_id, base_native_session_id,
                                            result_native_session_id, completed_at, native_harness)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9,
                         COALESCE(?10, (SELECT harness FROM chat_sessions WHERE id = ?2
                             AND (?7 IS NOT NULL OR ?8 IS NOT NULL))))",
                params![
                    message.id,
                    message.session_id,
                    message.role,
                    message.parts_json,
                    message.created_at,
                    message.parent_id,
                    message.base_native_session_id,
                    message.result_native_session_id,
                    message.completed_at,
                    message.native_harness,
                ],
            )?;
        }
        tx.commit()?;
        Ok(true)
    }

    pub fn create_local_project(&self, p: &LocalProject) -> Result<()> {
        insert_local_project(&self.conn, p)
    }

    fn has_column(&self, table: &str, column: &str) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2)",
            params![table, column],
            |row| row.get(0),
        )?)
    }

    fn project_cols(&self) -> Result<String> {
        Ok(if self.has_column("local_projects", "proposal_id")? {
            PROJECT_COLS.to_string()
        } else {
            PROJECT_COLS.replace("proposal_id", "NULL AS proposal_id")
        })
    }

    pub fn get_local_project(&self, id: &str) -> Result<Option<LocalProject>> {
        let p = self
            .conn
            .query_row(
                &format!(
                    "SELECT {} FROM local_projects WHERE id = ?1",
                    self.project_cols()?
                ),
                params![id],
                LocalProject::from_row,
            )
            .optional()?;
        Ok(p)
    }

    #[allow(dead_code)]
    pub fn get_local_project_by_slug(&self, slug: &str) -> Result<Option<LocalProject>> {
        let p = self
            .conn
            .query_row(
                &format!(
                    "SELECT {} FROM local_projects WHERE slug = ?1",
                    self.project_cols()?
                ),
                params![slug],
                LocalProject::from_row,
            )
            .optional()?;
        Ok(p)
    }

    pub fn list_local_projects(&self) -> Result<Vec<LocalProject>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {} FROM local_projects ORDER BY updated_at DESC",
            self.project_cols()?
        ))?;
        let rows = stmt.query_map([], LocalProject::from_row)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub(crate) fn run_artifacts_lock(&self) -> Result<fd_lock::RwLock<std::fs::File>> {
        open_lifecycle_lock_at(&self.data_dir.join("run-artifacts.lock"))
    }

    fn run_artifact_path(&self, (root, suffix): (&str, &str), run_id: &str) -> PathBuf {
        self.data_dir.join(root).join(format!("{run_id}{suffix}"))
    }

    fn validate_run_artifact_roots(&self) -> Result<()> {
        for name in RUN_ARTIFACTS
            .iter()
            .map(|(root, _)| *root)
            .chain(["source-snapshots"])
        {
            let path = self.data_dir.join(name);
            match std::fs::metadata(&path) {
                Ok(metadata) if !metadata.file_type().is_dir() => {
                    return Err(anyhow!(
                        "Refusing artifact cleanup through {}",
                        path.display()
                    ));
                }
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }

    fn remove_run_artifacts(&self, run_id: &str) -> Result<()> {
        for entry in artifact_entries(&self.data_dir.join("run-logs"))? {
            if entry.file_name().to_str().and_then(log_generation_run_id) == Some(run_id) {
                remove_run_artifact(&entry.path())?;
            }
        }
        for entry in artifact_entries(&self.data_dir.join("run-signals"))? {
            if entry
                .file_name()
                .to_str()
                .and_then(signal_generation_run_id)
                == Some(run_id)
            {
                remove_run_artifact(&entry.path())?;
            }
        }
        for artifact in RUN_ARTIFACTS {
            remove_run_artifact(&self.run_artifact_path(artifact, run_id))?;
        }
        Ok(())
    }

    pub(crate) fn cleanup_orphaned_run_artifacts(&self) -> Result<OrphanPass> {
        let mut lock = self.run_artifacts_lock()?;
        let _guard = match lock.try_write() {
            Ok(guard) => guard,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                return Ok(OrphanPass::default())
            }
            Err(error) => return Err(error.into()),
        };
        if self.data_dir_move_claimed()? {
            return Ok(OrphanPass::default());
        }
        let started = std::time::Instant::now();
        let mut pass = self.cleanup_run_artifacts_locked(None)?;
        if !pass.more {
            self.slim_finished_runs_locked(started, &mut pass)?;
        }
        Ok(pass)
    }

    fn slim_finished_runs_locked(
        &self,
        started: std::time::Instant,
        pass: &mut OrphanPass,
    ) -> Result<()> {
        let mut statement = self.conn.prepare(&runs_past_newest(LOCAL_RUNS))?;
        let runs = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let mut remaining = runs.len();
        for (id, status) in runs {
            remaining -= 1;
            if !is_terminal_status(&status) || uuid::Uuid::parse_str(&id).is_err() {
                continue;
            }
            match self.slim_run(&id) {
                Ok(false) => continue,
                Ok(true) => {}
                Err(error) => pass.kept.push((id, error)),
            }
            if remaining > 0 && started.elapsed() >= ORPHAN_PASS_BUDGET {
                pass.more = true;
                return Ok(());
            }
        }
        Ok(())
    }

    fn slim_run(&self, id: &str) -> Result<bool> {
        let root = self.data_dir.join("local-runs");
        let mut targets = Vec::new();
        for parts in SLIMMED_RUN_PATHS {
            targets.extend(real_path_under(
                &root,
                std::iter::once(id).chain(parts.iter().copied()),
            )?);
        }
        if targets.is_empty() {
            return Ok(false);
        }
        if crate::jobs::localbox::orphaned_job_is_running(&root.join(id))?
            || self.supervisor_is_held(id)?
        {
            return Ok(false);
        }
        for target in &targets {
            remove_run_artifact(target)?;
        }
        Ok(true)
    }

    fn cleanup_run_artifacts_locked(
        &self,
        deleting_runs: Option<&std::collections::HashSet<String>>,
    ) -> Result<OrphanPass> {
        let started = std::time::Instant::now();
        let mut pass = OrphanPass::default();
        self.validate_run_artifact_roots()?;
        let mut retained_runs = std::collections::HashSet::new();
        let mut retained_snapshots = std::collections::HashSet::new();
        let mut deleted_runs = std::collections::HashSet::new();
        let mut retain_all_snapshots = false;
        let mut statement = self.conn.prepare("SELECT id, backend_json FROM runs")?;
        for row in statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })? {
            let (id, json) = row?;
            if deleting_runs.is_some_and(|ids| ids.contains(&id)) {
                deleted_runs.insert(id);
                continue;
            }
            retained_runs.insert(id);
            match crate::jobs::BackendDescriptor::parse(&json) {
                Ok(descriptor) => retained_snapshots.extend(descriptor.source_digest),
                Err(_) => retain_all_snapshots = true,
            }
        }
        let mut candidates = deleted_runs.clone();
        for (root, suffix) in RUN_ARTIFACTS {
            for entry in artifact_entries(&self.data_dir.join(root))? {
                let name = entry.file_name();
                let Some(name) = name.to_str() else {
                    continue;
                };
                let id = match root {
                    "run-logs" if suffix == ".log" => {
                        log_generation_run_id(name).or_else(|| name.strip_suffix(suffix))
                    }
                    "run-signals" => {
                        let generation = signal_generation_run_id(name);
                        if suffix == ".json" && deleting_runs.is_none() {
                            let status_temporary = name
                                .strip_prefix(".openresearch-")
                                .and_then(|name| name.strip_suffix(".tmp"))
                                .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok());
                            let run_temporary = name.contains(".tmp-")
                                && generation.is_some_and(|id| uuid::Uuid::parse_str(id).is_ok());
                            if status_temporary || run_temporary {
                                let path = entry.path();
                                let metadata = match entry.metadata() {
                                    Ok(metadata) => metadata,
                                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                                        continue
                                    }
                                    Err(error) => {
                                        return Err(error).with_context(|| {
                                            format!(
                                                "Inspect temporary signal file {}",
                                                path.display()
                                            )
                                        })
                                    }
                                };
                                if metadata.is_file()
                                    && metadata
                                        .modified()?
                                        .elapsed()
                                        .is_ok_and(|age| age >= SIGNAL_TEMP_SETTLE)
                                {
                                    remove_run_artifact(&path)?;
                                }
                            }
                        }
                        generation.or_else(|| name.strip_suffix(suffix))
                    }
                    _ => name.strip_suffix(suffix),
                };
                let Some(id) = id else {
                    continue;
                };
                if uuid::Uuid::parse_str(id).is_ok() && !retained_runs.contains(id) {
                    candidates.insert(id.to_string());
                }
            }
        }
        let mut reclaimable = Vec::new();
        for id in &candidates {
            let deleting = deleted_runs.contains(id);
            let fate = match self.orphan_fate(id, deleting) {
                Ok(fate) => fate,
                Err(error) if deleting => return Err(error),
                Err(error) => {
                    pass.kept.push((id.clone(), error));
                    OrphanFate::KeepWithAllSnapshots
                }
            };
            match fate {
                OrphanFate::Reclaim if deleting || deleting_runs.is_none() => reclaimable.push(id),
                OrphanFate::Reclaim => {}
                OrphanFate::Keep { snapshot } => retained_snapshots.extend(snapshot),
                OrphanFate::KeepWithAllSnapshots => retain_all_snapshots = true,
            }
        }
        let mut remaining = reclaimable.len();
        for id in reclaimable {
            match self.remove_run_artifacts(id) {
                Ok(()) => {}
                Err(error) if deleted_runs.contains(id) => return Err(error),
                Err(error) => pass.kept.push((id.clone(), error)),
            }
            remaining -= 1;
            if deleting_runs.is_none() && remaining > 0 && started.elapsed() >= ORPHAN_PASS_BUDGET {
                pass.more = true;
                return Ok(pass);
            }
        }
        if !retain_all_snapshots {
            for entry in artifact_entries(&self.data_dir.join("source-snapshots"))? {
                let name = entry.file_name();
                let Some((digest, extension)) =
                    name.to_str().and_then(|name| name.rsplit_once('.'))
                else {
                    continue;
                };
                if digest.len() == 64
                    && digest.bytes().all(|c| c.is_ascii_hexdigit())
                    && matches!(extension, "tar" | "hf" | "zip")
                    && !retained_snapshots.contains(digest)
                {
                    remove_run_artifact(&entry.path())?;
                }
            }
        }
        Ok(pass)
    }

    fn orphan_fate(&self, id: &str, deleting: bool) -> Result<OrphanFate> {
        let live = |reason: &str| {
            if deleting {
                Err(anyhow!(
                    "Run {id} {reason}; retry the deletion once it stops."
                ))
            } else {
                Ok(OrphanFate::KeepWithAllSnapshots)
            }
        };
        let mut fate = OrphanFate::Reclaim;
        if !deleting {
            match std::fs::read_to_string(self.run_artifact_path(SUBMISSION_HANDLE, id)) {
                Ok(json) => {
                    let descriptor = crate::jobs::BackendDescriptor::parse(&json)?;
                    if !matches!(descriptor.kind.as_str(), "local_job" | "tinker_job") {
                        fate = OrphanFate::Keep {
                            snapshot: descriptor.source_digest,
                        };
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        let dir = self.data_dir.join("local-runs").join(id);
        if dir.exists() && crate::jobs::localbox::orphaned_job_is_running(&dir)? {
            return live("still has running processes");
        }
        let forgetting_kill = deleting && self.conn.query_row(
            &format!("SELECT EXISTS(SELECT 1 FROM runs WHERE id = ?1 AND contact IS NOT NULL AND {REMOTE_RUNS})"),
            [id],
            |row| row.get::<_, bool>(0),
        )?;
        if !forgetting_kill && self.supervisor_is_held(id)? {
            return live("still has a supervisor");
        }
        Ok(fate)
    }

    fn supervisor_is_held(&self, id: &str) -> Result<bool> {
        let path = self.run_artifact_path(SUPERVISOR_LOCK, id);
        match std::fs::symlink_metadata(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.into()),
            Ok(_) => {}
        }
        let mut supervisor = open_lifecycle_lock_at(&path)?;
        let probe = supervisor.try_write().map(drop);
        match probe {
            Ok(()) => Ok(false),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => Ok(true),
            Err(error) => Err(error.into()),
        }
    }

    fn cleanup_deleted_run_artifacts(&self, runs: &[StoredRun], noun: &str) -> Result<()> {
        if runs.is_empty() {
            return Ok(());
        }
        if runs
            .iter()
            .any(|run| !crate::local::is_terminal(&run.status))
        {
            return Err(anyhow!(
                "Cannot delete this {noun} while its runs are still in flight."
            ));
        }
        validate_deleted_runs(runs)?;
        let ids = runs.iter().map(|run| run.id.clone()).collect();
        self.cleanup_run_artifacts_locked(Some(&ids))?;
        Ok(())
    }

    pub(crate) fn with_run_artifacts_shared<T>(&self, f: impl FnOnce() -> Result<T>) -> Result<T> {
        let lock = self.run_artifacts_lock()?;
        let deadline = std::time::Instant::now() + RUN_ARTIFACTS_WAIT;
        let _guard = loop {
            match lock.try_read() {
                Ok(guard) => break guard,
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        && std::time::Instant::now() < deadline =>
                {
                    std::thread::sleep(RUN_ARTIFACTS_POLL);
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    return Err(anyhow!(
                        "A deletion or artifact cleanup is in progress; retry shortly."
                    ))
                }
                Err(error) => return Err(error.into()),
            }
        };
        f()
    }

    fn while_deleting(&self, noun: &str, delete: impl FnOnce() -> Result<()>) -> Result<()> {
        let mut lock = self.run_artifacts_lock()?;
        let deadline = std::time::Instant::now() + RUN_ARTIFACTS_WAIT;
        let _guard = loop {
            match lock.try_write() {
                Ok(guard) => break guard,
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        && std::time::Instant::now() < deadline =>
                {
                    std::thread::sleep(RUN_ARTIFACTS_POLL);
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    return Err(anyhow!("Run artifacts are busy; retry {noun} deletion."))
                }
                Err(error) => return Err(error.into()),
            }
        };
        if self.data_dir_move_claimed()? {
            return Err(anyhow!(
                "The data directory is being moved; retry {noun} deletion afterwards."
            ));
        }
        delete()
    }

    pub fn delete_local_experiment(
        &self,
        id: &str,
        before_rows: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        self.while_deleting("experiment", || {
            self.delete_local_experiment_locked(id, before_rows)
        })
    }

    fn delete_local_experiment_locked(
        &self,
        id: &str,
        before_rows: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        if self.get_local_experiment(id)?.is_none() {
            return Err(anyhow!("Experiment {id} not found."));
        }
        let children: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM local_experiments WHERE parent_experiment_id = ?1",
            params![id],
            |row| row.get(0),
        )?;
        if children > 0 {
            return Err(anyhow!(
                "Experiment {id} has {children} child experiment(s); delete them or move them with `orx exp move` first."
            ));
        }
        let runs = self.list_runs_by_experiment(id)?;
        if runs
            .iter()
            .any(|run| !crate::local::is_terminal(&run.status))
        {
            return Err(anyhow!(
                "Cannot delete this experiment while its runs are still in flight."
            ));
        }
        validate_deleted_runs(&runs)?;
        self.validate_run_artifact_roots()?;
        for run in &runs {
            self.orphan_fate(&run.id, true)?;
        }
        before_rows()?;
        self.cleanup_deleted_run_artifacts(&runs, "experiment")?;
        let tx = self.begin()?;
        queue_remote_cleanups(&tx, "experiment_id", id, true)?;
        tx.execute("DELETE FROM runs WHERE experiment_id = ?1", params![id])?;
        tx.execute("DELETE FROM local_experiments WHERE id = ?1", params![id])?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn queue_signal_collection(&self, run_id: &str) -> Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO signal_collections (run_id) VALUES (?1)",
            [run_id],
        )?;
        Ok(())
    }

    pub(crate) fn finish_signal_collection(&self, run_id: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO signal_collections (run_id, done) VALUES (?1, 1)
             ON CONFLICT(run_id) DO UPDATE SET done = 1",
            [run_id],
        )?;
        Ok(())
    }

    pub(crate) fn signal_collection_pending(&self, run_id: &str) -> Result<bool> {
        Ok(self.signal_collection_retry_at(run_id)?.is_some())
    }

    pub(crate) fn run_monitor_json(&self, experiment: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT run_monitor_json FROM local_experiments WHERE id = ?1",
                [experiment],
                |r| r.get(0),
            )
            .optional()?
            .flatten())
    }

    pub(crate) fn run_patterns(&self, run: &str) -> Result<orx_signals::Config> {
        let settings: Option<(String, Option<String>)> = self
            .conn
            .query_row(
                "SELECT r.experiment_id, e.run_monitor_json FROM runs r
                 LEFT JOIN local_experiments e ON e.id = r.experiment_id WHERE r.id = ?1",
                [run],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        match settings {
            Some((experiment, raw)) => {
                crate::engine::view::stored_patterns(&experiment, raw.as_deref())
            }
            None => Ok(orx_signals::Config::default()),
        }
    }

    pub(crate) fn patch_run_monitor_json(
        &self,
        experiment: &str,
        expected: &str,
        patch: impl FnOnce(Option<&str>) -> Result<String>,
    ) -> Result<Option<String>> {
        let tx = self.begin_immediate()?;
        let current = self.run_monitor_json(experiment)?;
        if crate::engine::view::etag(current.as_deref()) != expected {
            return Ok(None);
        }
        let next = patch(current.as_deref())?;
        tx.execute(
            "UPDATE local_experiments SET run_monitor_json = ?2, updated_at = MAX(updated_at + 1, ?3) WHERE id = ?1",
            params![experiment, next, now_ms()],
        )?;
        let desired = crate::engine::view::stored_patterns(experiment, Some(&next))?;
        if !crate::engine::view::stored_patterns(experiment, current.as_deref())
            .is_ok_and(|old| old == desired)
        {
            tx.execute(
                "INSERT INTO signal_collections (run_id, done, refold)
                 SELECT id, 1, 1 FROM runs WHERE experiment_id = ?1
                   AND status IN ('done', 'failed', 'cancelled', 'lost')
                   AND json_type(CASE WHEN json_valid(backend_json) THEN backend_json END, '$.jobId') = 'text'
                 ON CONFLICT(run_id) DO UPDATE SET refold = 1, attempts = 0, next_attempt_at = 0",
                [experiment],
            )?;
        }
        tx.commit()?;
        Ok(Some(next))
    }

    pub(crate) fn signal_refold_ready(&self, run: &str) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM signal_collections WHERE run_id = ?1 AND refold = 1)
             AND NOT EXISTS(SELECT 1 FROM log_collections
                 WHERE run_id = ?1 AND done = 0 AND next_attempt_at <= ?2)",
            params![run, now_ms()],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn finish_signal_refold(
        &self,
        run: &str,
        config: &orx_signals::Config,
    ) -> Result<()> {
        let tx = self.begin_immediate()?;
        if self.run_patterns(run)? == *config {
            tx.execute(
                "UPDATE signal_collections SET refold = 0 WHERE run_id = ?1",
                [run],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn run_monitor_state(&self, run_id: &str) -> Result<Option<serde_json::Value>> {
        let text: Option<String> = self
            .conn
            .query_row(
                "SELECT state_json FROM run_monitor_state WHERE run_id = ?1",
                [run_id],
                |r| r.get(0),
            )
            .optional()?;
        text.map(|text| {
            serde_json::from_str(&text)
                .map_err(|e| anyhow!("Run {run_id}'s monitor state is unreadable: {e}"))
        })
        .transpose()
    }

    pub(crate) fn set_run_monitor_published(
        &self,
        run_id: &str,
        published: &serde_json::Value,
    ) -> Result<bool> {
        let tx = self.begin_immediate()?;
        let mut state = match self.run_monitor_state(run_id)? {
            Some(serde_json::Value::Object(state)) => state,
            _ => serde_json::Map::new(),
        };
        let rev = state
            .get("published")
            .and_then(|pointer| pointer["summary"]["rev"].as_u64())
            .unwrap_or_default();
        let predecessor = published["summary"]["rev"]
            .as_u64()
            .and_then(|rev| rev.checked_sub(1));
        if predecessor != Some(rev) {
            return Ok(false);
        }

        state.insert("published".into(), published.clone());
        tx.execute(
            "INSERT INTO run_monitor_state (run_id, state_json) VALUES (?1, ?2)
             ON CONFLICT(run_id) DO UPDATE SET state_json = excluded.state_json",
            params![run_id, serde_json::Value::Object(state).to_string()],
        )?;
        tx.commit()?;
        Ok(true)
    }

    pub(crate) fn signal_collection_retry_at(&self, run_id: &str) -> Result<Option<i64>> {
        Ok(self
            .conn
            .query_row(
                "SELECT next_attempt_at FROM signal_collections WHERE run_id=?1 AND (done=0 OR refold=1)",
                [run_id],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub(crate) fn pending_signal_collections(
        &self,
        due: bool,
        limit: usize,
    ) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT run_id FROM signal_collections
             WHERE (done = 0 OR refold = 1) AND (?1 = 0 OR (next_attempt_at <= ?2 AND (refold = 1 OR NOT EXISTS (
                 SELECT 1 FROM log_collections l WHERE l.run_id = signal_collections.run_id
                 AND l.done = 0 AND l.collected = 0
             ))))
             ORDER BY next_attempt_at LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![due, now_ms(), limit as i64], |r| r.get(0))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub(crate) fn retry_signal_collections_now(&self, run_id: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE signal_collections SET next_attempt_at = 0
             WHERE (done = 0 OR refold = 1) AND (?1 IS NULL OR run_id = ?1)",
            [run_id],
        )?;
        Ok(())
    }

    pub(crate) fn defer_signal_collection(&self, run_id: &str) -> Result<bool> {
        let attempts: u32 = self.conn.query_row(
            "UPDATE signal_collections SET attempts = attempts + 1,
             next_attempt_at = ?2 + MIN(?3 * (1 << MIN(attempts, 10)), ?4)
             WHERE run_id = ?1 RETURNING attempts",
            params![
                run_id,
                now_ms(),
                LOG_COLLECTION_RETRY_MS,
                LOG_COLLECTION_MAX_RETRY_MS
            ],
            |r| r.get(0),
        )?;
        Ok(attempts >= LOG_COLLECTION_FAILED_AFTER)
    }

    pub(crate) fn queue_log_collection(&self, run_id: &str) -> Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO log_collections (run_id, next_attempt_at) VALUES (?1, ?2)",
            params![run_id, now_ms()],
        )?;
        Ok(())
    }

    pub(crate) fn log_output_collected(&self, run_id: &str) -> Result<bool> {
        Ok(self
            .conn
            .query_row(
                "SELECT collected FROM log_collections WHERE run_id = ?1",
                [run_id],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(false))
    }

    pub(crate) fn checkpoint_log_collection(&self, run_id: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE log_collections SET collected = 1 WHERE run_id = ?1",
            [run_id],
        )?;
        Ok(())
    }

    pub(crate) fn finish_log_collection(&self, run_id: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO log_collections (run_id, done, collected) VALUES (?1, 1, 1)
             ON CONFLICT(run_id) DO UPDATE SET done = 1, collected = 1, last_error = NULL",
            params![run_id],
        )?;
        Ok(())
    }

    pub(crate) fn log_collection_pending(&self, run_id: &str) -> Result<bool> {
        Ok(self.log_collection(run_id)?.is_some())
    }

    pub(crate) fn log_collection(&self, run_id: &str) -> Result<Option<(bool, Option<String>)>> {
        Ok(self
            .conn
            .query_row(
                "SELECT attempts >= ?2, last_error FROM log_collections
                 WHERE run_id = ?1 AND done = 0",
                params![run_id, LOG_COLLECTION_FAILED_AFTER],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }

    pub(crate) fn due_log_collections(&self, limit: usize) -> Result<Vec<String>> {
        let mut statement = self.conn.prepare(
            "SELECT run_id FROM log_collections WHERE done = 0 AND next_attempt_at <= ?1
             ORDER BY next_attempt_at LIMIT ?2",
        )?;
        let rows = statement.query_map(params![now_ms(), limit as i64], |row| row.get(0))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub(crate) fn pending_log_collections(&self) -> Result<Vec<String>> {
        let mut statement = self
            .conn
            .prepare("SELECT run_id FROM log_collections WHERE done = 0")?;
        let rows = statement.query_map([], |row| row.get(0))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub(crate) fn retry_log_collections_now(&self, run_id: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE log_collections SET next_attempt_at = 0
             WHERE done = 0 AND (?1 IS NULL OR run_id = ?1)",
            [run_id],
        )?;
        Ok(())
    }

    pub(crate) fn defer_log_collection(&self, run_id: &str, error: &str) -> Result<bool> {
        let attempts: u32 = self.conn.query_row(
            "UPDATE log_collections SET attempts = attempts + 1, last_error = ?2,
               next_attempt_at = ?3 + MIN(?4 * (1 << MIN(attempts, 10)), ?5)
             WHERE run_id = ?1 RETURNING attempts",
            params![
                run_id,
                error,
                now_ms(),
                LOG_COLLECTION_RETRY_MS,
                LOG_COLLECTION_MAX_RETRY_MS
            ],
            |row| row.get(0),
        )?;
        Ok(attempts == LOG_COLLECTION_FAILED_AFTER)
    }

    pub(crate) fn queue_finished_remote_cleanup(&self, run_id: &str) -> Result<()> {
        queue_remote_cleanups(&self.conn, "id", run_id, false)
    }

    pub(crate) fn due_remote_cleanups(&self, limit: usize) -> Result<Vec<RemoteCleanup>> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT run_id, backend_json, deleted FROM remote_cleanups
             WHERE next_attempt_at <= ?1 AND {}
             ORDER BY next_attempt_at LIMIT ?2",
            remote_cleanup_eligibility()
        ))?;
        let rows = statement.query_map(params![now_ms(), limit as i64], |row| {
            Ok(RemoteCleanup {
                run_id: row.get(0)?,
                backend_json: row.get(1)?,
                deleted: row.get(2)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub(crate) fn remote_cleanup_eligible(&self, run_id: &str, deleted: bool) -> Result<bool> {
        Ok(self.conn.query_row(&format!(
            "SELECT EXISTS(SELECT 1 FROM remote_cleanups WHERE run_id = ?1 AND deleted = ?2 AND {})",
            remote_cleanup_eligibility()), params![run_id, deleted], |row| row.get(0))?)
    }

    pub(crate) fn finish_remote_cleanup(&self, run_id: &str, deleted: bool) -> Result<()> {
        self.conn.execute(
            "DELETE FROM remote_cleanups WHERE run_id = ?1 AND deleted = ?2",
            params![run_id, deleted],
        )?;
        Ok(())
    }

    pub(crate) fn defer_remote_cleanup(
        &self,
        run_id: &str,
        deleted: bool,
        error: &str,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE remote_cleanups SET attempts = attempts + 1, last_error = ?3,
               next_attempt_at = ?4 + MIN(?5 * (1 << MIN(attempts, 10)), ?6)
             WHERE run_id = ?1 AND deleted = ?2",
            params![
                run_id,
                deleted,
                error,
                now_ms(),
                REMOTE_CLEANUP_RETRY_MS,
                REMOTE_CLEANUP_MAX_RETRY_MS
            ],
        )?;
        Ok(())
    }

    pub(crate) fn schedule_source_sweep(&self, host: &str, root: Option<&str>) -> Result<()> {
        self.conn.execute(
            "INSERT INTO remote_source_sweeps (host, root, due_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(host, root) DO UPDATE SET due_at = excluded.due_at",
            params![
                host,
                root.unwrap_or_default(),
                now_ms() + SOURCE_SWEEP_DELAY_MS
            ],
        )?;
        Ok(())
    }

    pub(crate) fn due_source_sweeps(&self) -> Result<Vec<(String, Option<String>)>> {
        let mut statement = self
            .conn
            .prepare("SELECT host, root FROM remote_source_sweeps WHERE due_at <= ?1")?;
        let rows = statement.query_map(params![now_ms()], |row| {
            let root: String = row.get(1)?;
            Ok((row.get(0)?, Some(root).filter(|root| !root.is_empty())))
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub(crate) fn finish_source_sweep(&self, host: &str, root: Option<&str>) -> Result<()> {
        self.conn.execute(
            "DELETE FROM remote_source_sweeps WHERE host = ?1 AND root = ?2",
            params![host, root.unwrap_or_default()],
        )?;
        Ok(())
    }

    fn data_dir_move_claimed(&self) -> Result<bool> {
        self.clear_stale_data_dir_move_lease()?;
        self.data_dir_move_lease_exists()
    }

    fn data_dir_move_lease_exists(&self) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM data_dir_move_lease WHERE id = 1)",
            [],
            |row| row.get(0),
        )?)
    }

    pub fn delete_local_project_with(
        &self,
        id: &str,
        native_purge: Option<impl FnOnce() -> Result<()>>,
    ) -> Result<()> {
        self.while_deleting("project", || {
            self.delete_local_project_locked(id, native_purge)
        })
    }

    fn delete_local_project_locked(
        &self,
        id: &str,
        native_purge: Option<impl FnOnce() -> Result<()>>,
    ) -> Result<()> {
        let _native_deletion = native_purge
            .is_some()
            .then(|| self.lock_native_deletion())
            .transpose()?;
        self.cleanup_deleted_run_artifacts(&self.list_runs_by_project(id)?, "project")?;
        if let Some(purge) = native_purge {
            purge()?;
        }
        // A deferred read-to-write upgrade can skip SQLite's busy timeout.
        let tx = self.begin_immediate()?;
        let attachments = self
            .chat_attachment_names_where(
                "m.session_id IN (SELECT id FROM chat_sessions WHERE project_id = ?1)",
                [id],
            )
            .unwrap_or_default();
        tx.execute(
            "DELETE FROM overleaf_links WHERE project_id = ?1",
            params![id],
        )?;
        tx.execute(
            "DELETE FROM chat_queued_messages WHERE session_id IN
               (SELECT id FROM chat_sessions WHERE project_id = ?1)",
            params![id],
        )?;
        tx.execute(
            "DELETE FROM chat_turns WHERE session_id IN
               (SELECT id FROM chat_sessions WHERE project_id = ?1)",
            params![id],
        )?;
        tx.execute(
            "DELETE FROM chat_messages WHERE session_id IN
               (SELECT id FROM chat_sessions WHERE project_id = ?1)",
            params![id],
        )?;
        tx.execute(
            "DELETE FROM chat_sessions WHERE project_id = ?1",
            params![id],
        )?;
        queue_remote_cleanups(&tx, "project_id", id, true)?;
        tx.execute("DELETE FROM runs WHERE project_id = ?1", params![id])?;
        tx.execute(
            "DELETE FROM local_experiments WHERE project_id = ?1",
            params![id],
        )?;
        tx.execute("DELETE FROM local_projects WHERE id = ?1", params![id])?;
        tx.commit()?;
        self.remove_unreferenced_chat_attachments(attachments);
        Ok(())
    }

    pub fn promote_local_project(&self, p: &LocalProject) -> Result<()> {
        let changed = self.conn.execute(
            "UPDATE local_projects SET name = ?2, repo_path = ?3, created_at = ?4, updated_at = ?5,
                    proposal_id = ?6
             WHERE id = ?1",
            params![
                p.id,
                p.name,
                p.repo_path,
                p.created_at,
                p.updated_at,
                p.proposal
            ],
        )?;
        if changed == 0 {
            return Err(anyhow!("Project {} was not found.", p.id));
        }
        Ok(())
    }

    pub fn touch_local_project(&self, id: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE local_projects SET updated_at = ?2 WHERE id = ?1",
            params![id, now_ms()],
        )?;
        Ok(())
    }

    pub fn edit_local_project(
        &self,
        id: &str,
        name: Option<&str>,
        run_command: Option<Option<&str>>,
        icon: Option<Option<&serde_json::Value>>,
    ) -> Result<()> {
        let changed = self.conn.execute(
            "UPDATE local_projects SET name = COALESCE(?2, name),
                    run_command = CASE WHEN ?3 THEN ?4 ELSE run_command END,
                    icon_json = CASE WHEN ?5 THEN ?6 ELSE icon_json END,
                    updated_at = ?7
             WHERE id = ?1",
            params![
                id,
                name,
                run_command.is_some(),
                run_command.flatten(),
                icon.is_some(),
                icon.flatten().map(std::string::ToString::to_string),
                now_ms(),
            ],
        )?;
        project_found(id, changed)
    }

    pub fn set_project_baseline_branch(&self, id: &str, branch: &str) -> Result<()> {
        let changed = self.conn.execute(
            "UPDATE local_projects SET baseline_branch = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, branch, now_ms()],
        )?;
        project_found(id, changed)
    }

    pub fn set_project_github_repository(&self, id: &str, owner: &str, repo: &str) -> Result<()> {
        let changed = self.conn.execute(
            "UPDATE local_projects SET github_owner = ?2, github_repo = ?3,
                    github_sync_enabled = 0, updated_at = ?4
             WHERE id = ?1",
            params![id, owner, repo, now_ms()],
        )?;
        project_found(id, changed)
    }

    pub fn set_project_github_sync(&self, id: &str, enabled: bool) -> Result<()> {
        let changed = self.conn.execute(
            "UPDATE local_projects SET github_sync_enabled = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, enabled, now_ms()],
        )?;
        project_found(id, changed)
    }

    pub fn create_local_experiment(&self, e: &LocalExperiment) -> Result<()> {
        self.conn.execute(
            &format!(
                "INSERT INTO local_experiments ({EXPERIMENT_COLS}, run_monitor_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13,
                         (SELECT run_monitor_json FROM local_experiments WHERE id = ?3))"
            ),
            params![
                e.id,
                e.project_id,
                e.parent_experiment_id,
                e.slug,
                e.branch_name,
                e.title,
                e.description,
                e.run_command,
                e.agent_status,
                e.created_at,
                e.updated_at,
                e.chat_session_id,
                e.archived,
            ],
        )?;
        Ok(())
    }

    pub fn get_local_experiment(&self, id: &str) -> Result<Option<LocalExperiment>> {
        let e = self
            .conn
            .query_row(
                &format!("SELECT {EXPERIMENT_COLS} FROM local_experiments WHERE id = ?1"),
                params![id],
                LocalExperiment::from_row,
            )
            .optional()?;
        Ok(e)
    }

    pub fn list_experiments_by_project(&self, project_id: &str) -> Result<Vec<LocalExperiment>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {EXPERIMENT_COLS} FROM local_experiments WHERE project_id = ?1 ORDER BY created_at ASC"
        ))?;
        let rows = stmt.query_map(params![project_id], LocalExperiment::from_row)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn list_experiments_by_chat_session(
        &self,
        session_id: &str,
    ) -> Result<Vec<SessionExperiment>> {
        let mut stmt = self.conn.prepare(&format!(
            "WITH related AS (
                 SELECT id AS related_id FROM local_experiments WHERE chat_session_id = ?1
                 UNION SELECT experiment_id FROM runs WHERE chat_session_id = ?1
                 UNION SELECT runs.experiment_id FROM chat_run_wakeups w
                       JOIN runs ON runs.id = w.run_id WHERE w.chat_session_id = ?1
                 UNION SELECT runs.experiment_id FROM run_subscriptions s
                       JOIN runs ON runs.id = s.run_id WHERE s.chat_session_id = ?1
             ), headline AS (
                 SELECT experiment_id AS current_experiment_id, id AS current_run_id, status AS current_status,
                        created_at AS current_created_at, ended_at AS current_ended_at,
                        ROW_NUMBER() OVER (
                            PARTITION BY experiment_id
                            ORDER BY status IN ('submitting', 'starting', 'running') DESC, created_at DESC, id DESC
                        ) AS current_rank
                 FROM runs WHERE experiment_id IN (SELECT related_id FROM related)
             )
             SELECT {EXPERIMENT_COLS}, project_name, current_run_id
             FROM local_experiments e
             JOIN related ON related_id = e.id
             JOIN (SELECT id AS owner_id, name AS project_name FROM local_projects)
                  ON owner_id = e.project_id
             LEFT JOIN headline ON current_experiment_id = e.id AND current_rank = 1
             ORDER BY COALESCE(current_status IN ('submitting', 'starting', 'running'), 0) DESC,
                      e.archived ASC,
                      COALESCE(current_ended_at, current_created_at, e.created_at) DESC,
                      e.id ASC"
        ))?;
        let rows = stmt.query_map(params![session_id], |row| {
            Ok((
                LocalExperiment::from_row(row)?,
                row.get::<_, String>(13)?,
                row.get::<_, Option<String>>(14)?,
            ))
        })?;
        let rows = rows.collect::<std::result::Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|(experiment, project_name, run_id)| {
                let current_run = run_id.map(|id| self.get_run(&id)).transpose()?.flatten();
                Ok(SessionExperiment {
                    experiment,
                    project_name,
                    current_run,
                })
            })
            .collect()
    }

    pub fn update_local_experiment(&self, e: &LocalExperiment) -> Result<()> {
        self.conn.execute(
            "UPDATE local_experiments SET slug = ?2, branch_name = ?3,
                    title = ?4, description = ?5, run_command = ?6, agent_status = ?7, updated_at = ?8
             WHERE id = ?1",
            params![
                e.id, e.slug, e.branch_name,
                e.title, e.description, e.run_command, e.agent_status, now_ms(),
            ],
        )?;
        Ok(())
    }

    pub fn set_experiment_parent(&self, id: &str, parent: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE local_experiments SET parent_experiment_id = ?2, updated_at = MAX(updated_at + 1, ?3) WHERE id = ?1",
            params![id, parent, now_ms()],
        )?;
        Ok(())
    }

    pub fn set_experiments_archived(
        &mut self,
        ids: &[String],
        archived: bool,
    ) -> Result<Vec<String>> {
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let mut changed = Vec::new();
        for id in ids {
            let rows = tx.execute(
                "UPDATE local_experiments SET archived = ?2, updated_at = MAX(updated_at + 1, ?3) WHERE id = ?1 AND archived != ?2",
                params![id, archived, now_ms()],
            )?;
            if rows > 0 {
                changed.push(id.clone());
            }
        }
        tx.commit()?;
        Ok(changed)
    }

    pub fn create_chat_session(&self, s: &StoredChatSession) -> Result<()> {
        let acp_state = self.acp_launch_for_session(s)?;
        let transaction = if acp_state.is_some() && self.conn.is_autocommit() {
            Some(self.begin_immediate()?)
        } else {
            None
        };
        self.conn.execute(
            "INSERT INTO chat_sessions (id, project_id, harness, native_session_id, title, title_source, model,
                                        service_tier, permission_mode, plan_mode, plan_reset_pending, reasoning_level, archived, bootstrap_context,
                                        active_leaf_id, created_at, updated_at,
                                        side_parent_session_id, side_parent_leaf_id, profile_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)",
            params![
                s.id,
                s.project_id,
                s.harness,
                s.native_session_id,
                s.title,
                s.title_source,
                s.model,
                s.service_tier,
                s.permission_mode,
                s.plan_mode,
                s.plan_reset_pending,
                s.reasoning_level,
                s.archived,
                s.bootstrap_context,
                s.active_leaf_id,
                s.created_at,
                s.updated_at,
                s.side_parent_session_id,
                s.side_parent_leaf_id,
                s.profile_id,
            ],
        )?;
        if let Some(state) = acp_state {
            self.save_acp_session_state(&s.id, &state)?;
        }
        if let Some(transaction) = transaction {
            transaction.commit()?;
        }
        Ok(())
    }

    pub fn get_chat_session(&self, id: &str) -> Result<Option<StoredChatSession>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {CHAT_SESSION_COLS} FROM chat_sessions WHERE id = ?1"
        ))?;
        let mut rows = stmt.query_map(params![id], row_to_chat_session)?;
        Ok(rows.next().transpose()?)
    }

    pub fn get_sidebar_chat_session(&self, id: &str) -> Result<Option<StoredChatSession>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {CHAT_SESSION_COLS} FROM chat_sessions WHERE id = ?1 AND {TOP_LEVEL_CHATS}"
        ))?;
        let mut rows = stmt.query_map(params![id], row_to_chat_session)?;
        Ok(rows.next().transpose()?)
    }

    pub fn chat_session_awaiting_input(&self, session_id: &str, busy: bool) -> Result<bool> {
        Ok(self
            .conn
            .query_row(AWAITING_INPUT_SQL, params![session_id, busy], |row| {
                row.get(0)
            })?)
    }

    pub fn list_chat_sessions_by_project(
        &self,
        project_id: &str,
    ) -> Result<Vec<StoredChatSession>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {CHAT_SESSION_COLS} FROM chat_sessions WHERE project_id = ?1
             ORDER BY updated_at DESC"
        ))?;
        let rows = stmt.query_map(params![project_id], row_to_chat_session)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn chat_session_ids_for_agent(
        &self,
        harness: &str,
        executable: &str,
    ) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT c.id FROM chat_sessions c LEFT JOIN acp_sessions a ON a.session_id = c.id
             WHERE c.harness IN (?1, ?2)
                OR (c.harness LIKE 'acp:%' AND json_extract(a.launch_json, '$.executable') = ?2)",
        )?;
        let rows = stmt.query_map(params![harness, executable], |row| row.get(0))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn list_all_chat_sessions(&self) -> Result<Vec<StoredChatSession>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {CHAT_SESSION_COLS} FROM chat_sessions WHERE {TOP_LEVEL_CHATS}
             ORDER BY updated_at DESC LIMIT 500"
        ))?;
        let rows = stmt.query_map([], row_to_chat_session)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn list_sidebar_chat_sessions(
        &self,
        archived: Option<bool>,
        before: Option<(i64, &str)>,
    ) -> Result<Vec<StoredChatSession>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {CHAT_SESSION_COLS} FROM chat_sessions
             WHERE {TOP_LEVEL_CHATS} AND (?1 IS NULL OR archived = ?1)
               AND (?2 IS NULL OR updated_at < ?2 OR (updated_at = ?2 AND id < ?3))
             ORDER BY updated_at DESC, id DESC LIMIT 51"
        ))?;
        let rows = stmt.query_map(
            params![
                archived,
                before.map(|cursor| cursor.0),
                before.map(|cursor| cursor.1)
            ],
            row_to_chat_session,
        )?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn count_sidebar_chat_sessions(&self, archived: Option<bool>) -> Result<i64> {
        Ok(self.conn.query_row(
            &format!(
                "SELECT COUNT(*) FROM chat_sessions
                 WHERE {TOP_LEVEL_CHATS} AND (?1 IS NULL OR archived = ?1)"
            ),
            params![archived],
            |row| row.get(0),
        )?)
    }

    pub fn sidebar_chat_sessions_at_work(
        &self,
        archived: Option<bool>,
        live: &[&str],
    ) -> Result<Vec<StoredChatSession>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {CHAT_SESSION_COLS} FROM chat_sessions
             WHERE {TOP_LEVEL_CHATS} AND (?1 IS NULL OR archived = ?1)
               AND (id IN (
                 SELECT chat_session_id FROM runs
                 WHERE status IN ('submitting', 'starting', 'running')
                 UNION SELECT s.chat_session_id FROM run_subscriptions s
                 JOIN runs r ON r.id = s.run_id
                 WHERE r.status IN ('submitting', 'starting', 'running')
                 UNION SELECT session_id FROM swarms
                 WHERE status = 'running'
               ) OR id IN (SELECT value FROM json_each(?2)))
             ORDER BY updated_at DESC, id DESC"
        ))?;
        let live = serde_json::to_string(live)?;
        let rows = stmt.query_map(params![archived, live], row_to_chat_session)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn side_chats_of(&self, parent_id: &str) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id FROM chat_sessions WHERE side_parent_session_id = ?1")?;
        let rows = stmt.query_map(params![parent_id], |row| row.get(0))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn chat_worktree_owner(&self, id: &str) -> Result<String> {
        Ok(self.conn.query_row(
            "WITH RECURSIVE chain(id, depth) AS (
                 SELECT ?1, 0
                 UNION ALL
                 SELECT parent.id, chain.depth + 1 FROM chain
                 JOIN chat_sessions side ON side.id = chain.id
                 JOIN chat_sessions parent ON parent.id = side.side_parent_session_id
             )
             SELECT id FROM chain ORDER BY depth DESC LIMIT 1",
            params![id],
            |row| row.get(0),
        )?)
    }

    pub fn list_chat_session_project_ids(&self) -> Result<Vec<(String, String)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, project_id FROM chat_sessions")?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn chat_agents_used(&self) -> Result<Vec<(String, Option<String>)>> {
        let mut stmt = self.conn.prepare(
            "SELECT harness, profile_id FROM chat_sessions AS s
             WHERE native_session_id IS NOT NULL
                OR EXISTS (SELECT 1 FROM chat_turns WHERE session_id = s.id)
             UNION
             SELECT m.native_harness, NULL FROM chat_messages AS m
             JOIN chat_sessions AS s ON s.id = m.session_id
             WHERE m.native_harness IS NOT NULL AND m.native_harness != s.harness",
        )?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn list_project_activity_summaries(&self) -> Result<Vec<ProjectActivitySummary>> {
        let mut stmt = self.conn.prepare(
            &format!(
                "WITH agent_counts AS (
                 SELECT project_id, COUNT(*) AS total_agents
                 FROM chat_sessions
                 WHERE {TOP_LEVEL_CHATS}
                 GROUP BY project_id
             ),
             experiment_counts AS (
                 SELECT project_id, COUNT(*) AS total_experiments
                 FROM local_experiments
                 GROUP BY project_id
             ),
             running_experiment_counts AS (
                 SELECT runs.project_id, COUNT(DISTINCT runs.experiment_id) AS running_experiments
                 FROM runs
                 JOIN local_experiments
                   ON local_experiments.id = runs.experiment_id
                  AND local_experiments.project_id = runs.project_id
                 WHERE runs.status IN ('starting', 'running')
                 GROUP BY runs.project_id
             ),
             latest_messages AS (
                 SELECT chat_sessions.project_id, MAX(chat_messages.created_at) AS last_message_at
                 FROM chat_messages
                 JOIN chat_sessions ON chat_sessions.id = chat_messages.session_id
                 WHERE chat_messages.role IN ('user', 'assistant')
                 GROUP BY chat_sessions.project_id
             )
             , latest_activity AS (
                 SELECT project_id, MAX(updated_at) AS last_activity_at FROM (
                     SELECT id AS project_id, updated_at FROM local_projects
                     UNION ALL SELECT project_id, updated_at FROM chat_sessions
                     UNION ALL SELECT project_id, updated_at FROM local_experiments
                     UNION ALL SELECT project_id, updated_at FROM runs
                     UNION ALL
                     SELECT chat_sessions.project_id, chat_messages.created_at
                     FROM chat_messages JOIN chat_sessions ON chat_sessions.id = chat_messages.session_id
                 ) GROUP BY project_id
             )
             SELECT local_projects.id,
                    COALESCE(agent_counts.total_agents, 0),
                    COALESCE(running_experiment_counts.running_experiments, 0),
                    COALESCE(experiment_counts.total_experiments, 0),
                    latest_messages.last_message_at,
                    latest_activity.last_activity_at
             FROM local_projects
             LEFT JOIN agent_counts ON agent_counts.project_id = local_projects.id
             LEFT JOIN experiment_counts ON experiment_counts.project_id = local_projects.id
             LEFT JOIN running_experiment_counts
               ON running_experiment_counts.project_id = local_projects.id
             LEFT JOIN latest_messages ON latest_messages.project_id = local_projects.id
             JOIN latest_activity ON latest_activity.project_id = local_projects.id"
            ),
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(ProjectActivitySummary {
                project_id: row.get(0)?,
                total_agents: row.get::<_, i64>(1)? as usize,
                running_experiments: row.get::<_, i64>(2)? as usize,
                total_experiments: row.get::<_, i64>(3)? as usize,
                last_message_at: row.get(4)?,
                last_activity_at: row.get(5)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn lock_native_deletion(&self) -> Result<crate::file_lock::FileLock> {
        let path = self
            .conn
            .path()
            .ok_or_else(|| anyhow!("Store has no database path"))?;
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(Path::new(path).with_extension("native-deletion.lock"))?;
        lock.try_lock().map_err(|error| {
            anyhow!(
                "Could not lock native chat deletion; retry when other deletions finish: {error}"
            )
        })?;
        Ok(crate::file_lock::FileLock::new(lock))
    }

    pub fn native_sessions_for_deletion(
        &self,
        chat_ids: &[String],
        harnesses: &[&str],
    ) -> Result<(
        std::collections::BTreeSet<String>,
        std::collections::BTreeSet<String>,
    )> {
        let mut query = self.conn.prepare(
            "WITH refs AS (
                SELECT id AS chat_id, native_session_id AS native_id FROM chat_sessions
                WHERE harness IN (SELECT value FROM json_each(?2))
                UNION
                SELECT s.id, m.base_native_session_id FROM chat_sessions s JOIN chat_messages m
                ON m.session_id = s.id WHERE COALESCE(m.native_harness, s.harness) IN (SELECT value FROM json_each(?2))
                UNION
                SELECT s.id, m.result_native_session_id FROM chat_sessions s JOIN chat_messages m
                ON m.session_id = s.id WHERE COALESCE(m.native_harness, s.harness) IN (SELECT value FROM json_each(?2))
             )
             SELECT native_id, MAX(chat_id IN (SELECT value FROM json_each(?1))),
                 MAX(chat_id NOT IN (SELECT value FROM json_each(?1))) FROM refs
             WHERE native_id IS NOT NULL GROUP BY native_id",
        )?;
        let mut deleting = std::collections::BTreeSet::new();
        let mut retained = std::collections::BTreeSet::new();
        for row in query.query_map(
            [
                serde_json::to_string(chat_ids)?,
                serde_json::to_string(harnesses)?,
            ],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, bool>(1)?,
                    row.get::<_, bool>(2)?,
                ))
            },
        )? {
            let (native_id, belongs_to_chat, shared) = row?;
            if shared {
                retained.insert(native_id);
            } else if belongs_to_chat {
                deleting.insert(native_id);
            }
        }
        Ok((deleting, retained))
    }

    pub fn begin_project_move(
        &self,
        project_id: &str,
        state_json: &str,
        session_id: &str,
        requested_at: i64,
    ) -> Result<bool> {
        let tx = self.begin_immediate()?;
        let unfinished: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM project_moves_in_flight WHERE project_id = ?1)",
            params![project_id],
            |row| row.get(0),
        )?;
        if unfinished {
            return Err(anyhow!(
                "An earlier move of this project didn't finish. Restart OpenResearch to finish or undo it, then try again."
            ));
        }
        let taken = tx.execute(
            "DELETE FROM chat_project_moves WHERE session_id = ?1 AND requested_at = ?2",
            params![session_id, requested_at],
        )?;
        if taken == 0 {
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO project_moves_in_flight (project_id, state_json) VALUES (?1, ?2)",
            params![project_id, state_json],
        )?;
        tx.commit()?;
        Ok(true)
    }

    pub fn end_project_move(&self, project_id: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM project_moves_in_flight WHERE project_id = ?1",
            params![project_id],
        )?;
        Ok(())
    }

    pub fn project_moves_in_flight(&self) -> Result<Vec<(String, String)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT project_id, state_json FROM project_moves_in_flight")?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn set_chat_project_move(
        &self,
        session_id: &str,
        name: &str,
        path: &str,
        proposal: Option<&str>,
        scratch: Option<bool>,
    ) -> Result<i64> {
        use std::sync::atomic::{AtomicI64, Ordering};
        static LAST: AtomicI64 = AtomicI64::new(0);
        let requested_at = loop {
            let last = LAST.load(Ordering::SeqCst);
            let next = now_ms().max(last + 1);
            if LAST
                .compare_exchange(last, next, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
            {
                break next;
            }
        };
        self.conn.execute(
            "INSERT OR REPLACE INTO chat_project_moves (session_id, name, path, requested_at, proposal_id, scratch)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![session_id, name, path, requested_at, proposal, scratch],
        )?;
        Ok(requested_at)
    }

    pub fn chat_project_move(&self, session_id: &str) -> Result<Option<ChatProjectMove>> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT name, path, {} FROM chat_project_moves WHERE session_id = ?1",
                    self.project_move_cols()?
                ),
                params![session_id],
                ChatProjectMove::from_row,
            )
            .optional()?)
    }

    fn project_move_cols(&self) -> Result<&'static str> {
        Ok(if self.has_column("chat_project_moves", "scratch")? {
            "proposal_id, requested_at, scratch"
        } else {
            "NULL, requested_at, NULL"
        })
    }

    pub fn chat_project_move_sessions(&self) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT session_id FROM chat_project_moves")?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn take_chat_project_move(
        &self,
        session_id: &str,
        requested_at: Option<i64>,
    ) -> Result<Option<ChatProjectMove>> {
        let mut stmt = self.conn.prepare(
            "DELETE FROM chat_project_moves WHERE session_id = ?1 AND (?2 IS NULL OR requested_at = ?2)
             RETURNING name, path, proposal_id, requested_at, scratch",
        )?;
        let rows = stmt
            .query_map(params![session_id, requested_at], ChatProjectMove::from_row)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows.into_iter().next())
    }

    pub fn create_local_project_for_chats(
        &self,
        p: &LocalProject,
        session_ids: &[String],
    ) -> Result<()> {
        let tx = self.begin_immediate()?;
        insert_local_project(&tx, p)?;
        for id in session_ids {
            tx.execute(
                "UPDATE chat_sessions SET project_id = ?2 WHERE id = ?1",
                params![id, p.id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn delete_chat_session(&self, id: &str) -> Result<()> {
        let tx = self.begin_immediate()?;
        let has_children: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM chat_sessions WHERE side_parent_session_id = ?1)",
            [id],
            |row| row.get(0),
        )?;
        if has_children {
            return Err(anyhow!("delete side chats before deleting their parent"));
        }
        let attachments = self
            .chat_attachment_names_where("m.session_id = ?1", [id])
            .unwrap_or_default();
        tx.execute(
            "DELETE FROM chat_queued_messages WHERE session_id = ?1",
            params![id],
        )?;
        tx.execute(
            "DELETE FROM chat_limit_timer_stops WHERE session_id = ?1",
            params![id],
        )?;
        tx.execute("DELETE FROM chat_turns WHERE session_id = ?1", params![id])?;
        tx.execute(
            "DELETE FROM chat_messages WHERE session_id = ?1",
            params![id],
        )?;
        tx.execute("DELETE FROM chat_sessions WHERE id = ?1", params![id])?;
        tx.commit()?;
        self.remove_unreferenced_chat_attachments(attachments);
        Ok(())
    }

    fn chat_attachment_names_where(
        &self,
        filter: &'static str,
        params: impl rusqlite::Params,
    ) -> Result<std::collections::HashSet<String>> {
        let mut query = self.conn.prepare(&format!(
            "SELECT DISTINCT json_extract(p.value, '$.text')
             FROM chat_messages m, json_each(m.parts_json) p
             WHERE m.role = 'user' AND json_extract(p.value, '$.type') = 'image'
               AND json_extract(p.value, '$.text') IS NOT NULL AND {filter}"
        ))?;
        let names = query
            .query_map(params, |row| row.get::<_, String>(0))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(names)
    }

    fn remove_unreferenced_chat_attachments(&self, names: std::collections::HashSet<String>) {
        if names.is_empty() {
            return;
        }
        let Ok(Some(_move_hold)) = self.hold_off_data_dir_move() else {
            return;
        };
        let Ok(referenced) = self.chat_attachment_names_where("1", []) else {
            return;
        };
        let dir = self.data_dir.join(crate::local::chat::ATTACHMENTS_DIR);
        for name in names.difference(&referenced) {
            if crate::local::chat::is_attachment_name(name) {
                remove_attachment(&dir, name);
            }
        }
    }

    fn hold_off_data_dir_move(&self) -> Result<Option<crate::file_lock::FileLock>> {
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
        Ok((!self.data_dir_move_lease_exists()?).then_some(hold))
    }

    pub(crate) fn cleanup_orphaned_chat_attachments(&self) -> Result<bool> {
        self.cleanup_orphaned_chat_attachments_within(ORPHAN_PASS_BUDGET)
    }

    fn cleanup_orphaned_chat_attachments_within(&self, budget: Duration) -> Result<bool> {
        let Some(_move_hold) = self.hold_off_data_dir_move()? else {
            return Ok(false);
        };
        let dir = self.data_dir.join(crate::local::chat::ATTACHMENTS_DIR);
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.into()),
        };
        let mut started = None;
        let mut referenced = None;
        for (name, path) in entries.flatten().flat_map(attachment_files) {
            let settled = std::fs::symlink_metadata(&path).ok().filter(|metadata| {
                metadata.is_file()
                    && metadata
                        .modified()
                        .is_ok_and(|at| at.elapsed().unwrap_or_default() >= CHAT_ATTACHMENT_SETTLE)
            });
            if !crate::local::chat::is_attachment_name(&name) || settled.is_none() {
                continue;
            }
            let referenced = match &mut referenced {
                Some(referenced) => referenced,
                None => referenced.insert(self.chat_attachment_names_where("1", [])?),
            };
            if referenced.contains(&name) {
                continue;
            }
            let started = *started.get_or_insert_with(std::time::Instant::now);
            remove_attachment(&dir, &name);
            if started.elapsed() >= budget {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(crate) fn cleanup_orphaned_native_sessions(&self) -> Result<bool> {
        let Some(_move_hold) = self.hold_off_data_dir_move()? else {
            return Ok(false);
        };
        crate::local::native_store::sweep_isolated_sessions(
            &self.data_dir.join("agents"),
            self.native_ids_outside(&[])?,
            NATIVE_SESSION_SETTLE,
            ORPHAN_PASS_BUDGET,
        )
    }

    pub fn native_ids_outside(
        &self,
        chat_ids: &[String],
    ) -> Result<std::collections::HashSet<String>> {
        let mut query = self.conn.prepare(
            "SELECT native_session_id FROM chat_sessions
             WHERE native_session_id IS NOT NULL AND id NOT IN (SELECT value FROM json_each(?1))
             UNION SELECT base_native_session_id FROM chat_messages
             WHERE base_native_session_id IS NOT NULL
               AND session_id NOT IN (SELECT value FROM json_each(?1))
             UNION SELECT result_native_session_id FROM chat_messages
             WHERE result_native_session_id IS NOT NULL
               AND session_id NOT IN (SELECT value FROM json_each(?1))",
        )?;
        let ids = query
            .query_map([serde_json::to_string(chat_ids)?], |row| {
                row.get::<_, String>(0)
            })?
            .collect::<std::result::Result<_, _>>()?;
        Ok(ids)
    }

    pub fn set_chat_session_native_id(&self, id: &str, native_id: Option<&str>) -> Result<()> {
        self.set_chat_session_native_fork(id, native_id, None)
    }

    pub fn set_chat_session_native_fork(
        &self,
        id: &str,
        native_id: Option<&str>,
        fork_at: Option<&str>,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE chat_sessions SET native_session_id = ?2, native_fork_at = ?3, updated_at = ?4
             WHERE id = ?1",
            params![id, native_id, fork_at, now_ms()],
        )?;
        Ok(())
    }

    pub fn switch_chat_agent(
        &self,
        id: &str,
        agent: &StoredAgentSelection,
        native_id: Option<&str>,
        fork_at: Option<&str>,
        marker: &StoredChatMessage,
        plan_mode: bool,
    ) -> Result<()> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        tx.execute(
            "UPDATE chat_messages SET native_harness = (SELECT harness FROM chat_sessions WHERE id = ?1)
             WHERE session_id = ?1 AND native_harness IS NULL
               AND (role = 'user' OR base_native_session_id IS NOT NULL OR result_native_session_id IS NOT NULL)",
            [id],
        )?;
        upsert_chat_message_with(&tx, marker)?;
        tx.execute(
            "UPDATE chat_sessions SET harness = ?2, model = ?3, service_tier = ?4,
             permission_mode = ?5, reasoning_level = ?6, native_session_id = ?7,
             context_usage_json = NULL, active_leaf_id = ?8,
             plan_mode = ?9,
             plan_reset_pending = (?2 = 'codex' AND ?7 IS NOT NULL AND NOT ?9),
             updated_at = ?10, native_fork_at = ?11, profile_id = ?12 WHERE id = ?1",
            params![
                id,
                agent.harness,
                agent.model,
                agent.service_tier,
                agent.permission_mode,
                agent.reasoning_level,
                native_id,
                marker.id,
                plan_mode,
                now_ms(),
                fork_at,
                agent.profile,
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn set_chat_session_active_leaf(&self, id: &str, leaf_id: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE chat_sessions SET active_leaf_id = ?2 WHERE id = ?1",
            params![id, leaf_id],
        )?;
        Ok(())
    }

    pub fn set_chat_session_model(&self, id: &str, model: &str) -> Result<()> {
        self.set_chat_session_model_value(id, Some(model))
    }

    pub fn set_chat_session_model_value(&self, id: &str, model: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE chat_sessions SET model = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, model, now_ms()],
        )?;
        Ok(())
    }

    pub fn set_chat_session_service_tier(&self, id: &str, tier: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE chat_sessions SET service_tier = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, tier, now_ms()],
        )?;
        Ok(())
    }

    pub fn set_chat_session_context_usage(&self, id: &str, json: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE chat_sessions SET context_usage_json = ?2 WHERE id = ?1",
            params![id, json],
        )?;
        Ok(())
    }

    pub fn chat_session_for_native_id(&self, native_id: &str) -> Result<Option<StoredChatSession>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {CHAT_SESSION_COLS} FROM chat_sessions WHERE native_session_id = ?1
             OR id IN (SELECT session_id FROM chat_messages
                 WHERE base_native_session_id = ?1 OR result_native_session_id = ?1)
             ORDER BY created_at LIMIT 1"
        ))?;
        let mut rows = stmt.query_map(params![native_id], row_to_chat_session)?;
        Ok(rows.next().transpose()?)
    }

    pub fn set_chat_session_goal(&self, id: &str, goal: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE chat_sessions SET goal = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, goal, now_ms()],
        )?;
        Ok(())
    }

    pub fn clear_chat_session_context_usage(&self, id: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE chat_sessions SET context_usage_json = NULL WHERE id = ?1",
            params![id],
        )?;
        Ok(())
    }

    pub fn set_chat_session_bootstrap_context(
        &self,
        id: &str,
        context: Option<&str>,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE chat_sessions SET bootstrap_context = ?2 WHERE id = ?1",
            params![id, context],
        )?;
        Ok(())
    }

    pub fn set_chat_session_permission_mode(&self, id: &str, mode: &str) -> Result<()> {
        self.set_chat_session_permission_mode_value(id, Some(mode))
    }

    pub fn set_chat_session_permission_mode_value(
        &self,
        id: &str,
        mode: Option<&str>,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE chat_sessions SET permission_mode = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, mode, now_ms()],
        )?;
        Ok(())
    }

    pub fn set_chat_session_plan_state(
        &self,
        id: &str,
        plan_mode: bool,
        reset_pending: bool,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE chat_sessions
             SET plan_mode = ?2, plan_reset_pending = ?3, updated_at = ?4
             WHERE id = ?1",
            params![id, plan_mode, reset_pending, now_ms()],
        )?;
        Ok(())
    }

    pub fn clear_chat_session_plan_reset(&self, id: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE chat_sessions SET plan_reset_pending = 0 WHERE id = ?1",
            params![id],
        )?;
        Ok(())
    }

    pub fn set_chat_session_reasoning_level(&self, id: &str, level: &str) -> Result<()> {
        self.set_chat_session_reasoning_level_value(id, Some(level))
    }

    pub fn set_chat_session_reasoning_level_value(
        &self,
        id: &str,
        level: Option<&str>,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE chat_sessions SET reasoning_level = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, level, now_ms()],
        )?;
        Ok(())
    }

    pub fn set_chat_session_archived(&self, id: &str, archived: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE chat_sessions SET archived = ?2 WHERE id = ?1",
            params![id, archived],
        )?;
        Ok(())
    }

    pub fn set_chat_session_title(&self, id: &str, title: &str, source: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE chat_sessions SET title = ?2, title_source = ?3, updated_at = ?4 WHERE id = ?1",
            params![id, title, source, now_ms()],
        )?;
        Ok(())
    }

    pub fn set_chat_session_title_if_placeholder(&self, id: &str, title: &str) -> Result<bool> {
        let n = self.conn.execute(
            "UPDATE chat_sessions SET title = ?2, title_source = 'generated', updated_at = ?3 \
             WHERE id = ?1 AND (title IS NULL OR trim(title) = '' OR title_source = 'fallback')",
            params![id, title, now_ms()],
        )?;
        Ok(n > 0)
    }

    pub fn touch_chat_session(&self, id: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE chat_sessions SET updated_at = ?2 WHERE id = ?1",
            params![id, now_ms()],
        )?;
        Ok(())
    }

    pub fn upsert_chat_message(&self, m: &StoredChatMessage) -> Result<()> {
        upsert_chat_message_with(&self.conn, m)
    }

    pub fn upsert_chat_message_on_branch(&self, m: &StoredChatMessage) -> Result<Option<String>> {
        self.upsert_chat_message_with_checkpoint(m, TurnCheckpointWrite::Keep)
    }

    pub fn upsert_chat_message_with_checkpoint(
        &self,
        m: &StoredChatMessage,
        checkpoint: TurnCheckpointWrite<'_>,
    ) -> Result<Option<String>> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        write_turn_checkpoint(&tx, checkpoint)?;
        let known: Option<Option<String>> = tx
            .query_row(
                "SELECT parent_id FROM chat_messages WHERE id = ?1",
                params![m.id],
                |row| row.get(0),
            )
            .optional()?;
        let parent = match &known {
            Some(parent) => parent.clone(),
            None => tx
                .query_row(
                    "SELECT active_leaf_id FROM chat_sessions WHERE id = ?1",
                    params![m.session_id],
                    |row| row.get(0),
                )
                .optional()?
                .flatten(),
        };
        upsert_chat_message_with(
            &tx,
            &StoredChatMessage {
                parent_id: parent.clone(),
                ..m.clone()
            },
        )?;
        if known.is_none() {
            tx.execute(
                "UPDATE chat_sessions SET active_leaf_id = ?2 WHERE id = ?1",
                params![m.session_id, m.id],
            )?;
        }
        tx.commit()?;
        Ok(parent)
    }

    pub fn reattach_root_recovery_cards(&self) -> Result<()> {
        self.conn.execute(
            r#"UPDATE chat_messages AS m SET parent_id = (
                   SELECT p.id FROM chat_messages p
                   WHERE p.session_id = m.session_id
                     AND (p.created_at, p.rowid) < (m.created_at, m.rowid)
                   ORDER BY p.created_at DESC, p.rowid DESC LIMIT 1
               )
               WHERE m.parent_id IS NULL AND m.role = 'assistant'
                 AND instr(m.parts_json, '"id":"turn-recovery"') > 0"#,
            [],
        )?;
        Ok(())
    }

    pub fn upsert_chat_recovery_message_if_actionable(
        &self,
        turn_id: &str,
        message: &StoredChatMessage,
    ) -> Result<bool> {
        let transaction = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let actionable = transaction.query_row(
            "SELECT EXISTS(
               SELECT 1 FROM chat_turns
               WHERE id = ?1 AND state = 'failed' AND recovery_action IS NOT NULL
                 AND recovered_by_turn_id IS NULL
             )",
            params![turn_id],
            |row| row.get::<_, bool>(0),
        )?;
        if actionable {
            let exists = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM chat_messages WHERE id = ?1)",
                params![message.id],
                |row| row.get::<_, bool>(0),
            )?;
            upsert_chat_message_with(&transaction, message)?;
            if !exists {
                transaction.execute(
                    "UPDATE chat_sessions SET active_leaf_id = ?2 WHERE id = ?1",
                    params![message.session_id, message.id],
                )?;
            }
        }
        transaction.commit()?;
        Ok(actionable)
    }

    pub(crate) fn append_chat_turn(
        tx: &rusqlite::Transaction<'_>,
        user_message: Option<&StoredChatMessage>,
        turn: &StoredChatTurn,
    ) -> Result<ChatTurnAdmission> {
        let session_exists = tx
            .query_row(
                "SELECT 1 FROM chat_sessions WHERE id = ?1",
                params![turn.session_id],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if !session_exists {
            return Err(anyhow!("chat session not found"));
        }
        let existing = tx
            .query_row(
                &format!(
                    "SELECT {CHAT_TURN_COLS} FROM chat_turns
                     WHERE session_id = ?1 AND client_turn_id = ?2"
                ),
                params![turn.session_id, turn.client_turn_id],
                row_to_chat_turn,
            )
            .optional()?;
        if let Some(existing) = existing {
            return Ok(if existing.request_hash == turn.request_hash {
                ChatTurnAdmission::Existing(Box::new(existing))
            } else {
                ChatTurnAdmission::Conflict
            });
        }
        let steer_exists: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM chat_steer_receipts WHERE session_id = ?1 AND client_turn_id = ?2)",
            params![turn.session_id, turn.client_turn_id],
            |row| row.get(0),
        )?;
        if steer_exists {
            return Ok(ChatTurnAdmission::Conflict);
        }
        if let Some(message) = user_message {
            tx.execute(
                "INSERT INTO chat_messages
                 (id, session_id, role, parts_json, created_at, parent_id,
                  base_native_session_id, result_native_session_id, completed_at, native_harness)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9,
                         COALESCE(?10, (SELECT harness FROM chat_sessions WHERE id = ?2
                             AND (?7 IS NOT NULL OR ?8 IS NOT NULL))))",
                params![
                    message.id,
                    message.session_id,
                    message.role,
                    message.parts_json,
                    message.created_at,
                    message.parent_id,
                    message.base_native_session_id,
                    message.result_native_session_id,
                    message.completed_at,
                    message.native_harness,
                ],
            )?;
            tx.execute(
                "UPDATE chat_sessions SET active_leaf_id = ?2 WHERE id = ?1",
                params![message.session_id, message.id],
            )?;
        }
        tx.execute(
            "INSERT INTO chat_turns
             (id, session_id, user_message_id, assistant_message_id, client_turn_id,
              request_hash, prepared_input, settings_json, state, delivery_state,
              attempt_count, next_retry_at, error_kind, error_message, recovery_action,
              recovered_by_turn_id, created_at, updated_at, flag_input)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13,
                     ?14, ?15, ?16, ?17, ?18, ?19)",
            params![
                turn.id,
                turn.session_id,
                turn.user_message_id,
                turn.assistant_message_id,
                turn.client_turn_id,
                turn.request_hash,
                turn.prepared_input,
                turn.settings_json,
                turn.state,
                turn.delivery_state,
                turn.attempt_count,
                turn.next_retry_at,
                turn.error_kind,
                turn.error_message,
                turn.recovery_action,
                turn.recovered_by_turn_id,
                turn.created_at,
                turn.updated_at,
                turn.flag_input,
            ],
        )?;
        Ok(ChatTurnAdmission::Inserted)
    }

    pub fn get_chat_turn(&self, session_id: &str, turn_id: &str) -> Result<Option<StoredChatTurn>> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {CHAT_TURN_COLS} FROM chat_turns WHERE id = ?1 AND session_id = ?2"
                ),
                params![turn_id, session_id],
                row_to_chat_turn,
            )
            .optional()?)
    }

    pub fn chat_turn_for_user_message(
        &self,
        session_id: &str,
        message_id: &str,
    ) -> Result<Option<StoredChatTurn>> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {CHAT_TURN_COLS} FROM chat_turns
                     WHERE session_id = ?1 AND user_message_id = ?2
                     ORDER BY created_at, rowid LIMIT 1"
                ),
                params![session_id, message_id],
                row_to_chat_turn,
            )
            .optional()?)
    }

    pub fn recent_chat_turns(&self, session_id: &str, limit: usize) -> Result<Vec<StoredChatTurn>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {CHAT_TURN_COLS} FROM chat_turns WHERE session_id = ?1
             ORDER BY created_at DESC, rowid DESC LIMIT ?2"
        ))?;
        let rows = stmt.query_map(params![session_id, limit as i64], row_to_chat_turn)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn latest_chat_turn(&self, session_id: &str) -> Result<Option<StoredChatTurn>> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {CHAT_TURN_COLS} FROM chat_turns WHERE session_id = ?1
                     ORDER BY created_at DESC, rowid DESC LIMIT 1"
                ),
                params![session_id],
                row_to_chat_turn,
            )
            .optional()?)
    }

    pub(crate) fn steer_receipt(
        &self,
        session_id: &str,
        client_turn_id: &str,
    ) -> Result<Option<(String, bool)>> {
        Ok(self.conn.query_row(
            "SELECT request_hash, delivered FROM chat_steer_receipts WHERE session_id = ?1 AND client_turn_id = ?2",
            params![session_id, client_turn_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        ).optional()?)
    }

    pub(crate) fn claim_steer(
        &self,
        session_id: &str,
        client_turn_id: &str,
        request_hash: &str,
    ) -> Result<bool> {
        Ok(self.conn.execute(
            "INSERT OR IGNORE INTO chat_steer_receipts (session_id, client_turn_id, request_hash)
             SELECT ?1, ?2, ?3 WHERE EXISTS (SELECT 1 FROM chat_sessions WHERE id = ?1)
             AND NOT EXISTS (SELECT 1 FROM chat_turns WHERE session_id = ?1 AND client_turn_id = ?2)
             AND NOT EXISTS (SELECT 1 FROM chat_queued_messages WHERE session_id = ?1 AND client_turn_id = ?2)",
            params![session_id, client_turn_id, request_hash],
        )? == 1)
    }

    pub(crate) fn finish_steer(&self, session_id: &str, client_turn_id: &str) -> Result<()> {
        self.conn.execute("UPDATE chat_steer_receipts SET delivered = 1 WHERE session_id = ?1 AND client_turn_id = ?2", params![session_id, client_turn_id])?;
        Ok(())
    }

    pub(crate) fn discard_steer(&self, session_id: &str, client_turn_id: &str) -> Result<()> {
        self.conn.execute("DELETE FROM chat_steer_receipts WHERE session_id = ?1 AND client_turn_id = ?2 AND delivered = 0", params![session_id, client_turn_id])?;
        Ok(())
    }

    pub fn get_chat_turn_by_client_id(
        &self,
        session_id: &str,
        client_turn_id: &str,
    ) -> Result<Option<StoredChatTurn>> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {CHAT_TURN_COLS} FROM chat_turns
                     WHERE session_id = ?1 AND client_turn_id = ?2"
                ),
                params![session_id, client_turn_id],
                row_to_chat_turn,
            )
            .optional()?)
    }

    pub fn has_chat_submission(&self, session_id: &str, client_turn_id: &str) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM chat_queued_messages WHERE session_id = ?1 AND client_turn_id = ?2)
                 OR EXISTS(SELECT 1 FROM chat_turns WHERE session_id = ?1 AND client_turn_id = ?2)
                 OR EXISTS(SELECT 1 FROM chat_steer_receipts WHERE session_id = ?1 AND client_turn_id = ?2 AND delivered = 1)",
            params![session_id, client_turn_id],
            |row| row.get(0),
        )?)
    }

    pub fn chat_native_thread_has_named_model(
        &self,
        session_id: &str,
        native_session_id: &str,
    ) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (
                SELECT 1 FROM chat_turns t
                JOIN chat_messages m ON m.id = t.assistant_message_id
                WHERE t.session_id = ?1 AND m.result_native_session_id = ?2
                  AND json_extract(t.settings_json, '$.model') IS NOT NULL
            )",
            params![session_id, native_session_id],
            |row| row.get(0),
        )?)
    }

    pub fn insert_queued_chat_message(&self, message: &StoredQueuedChatMessage) -> Result<()> {
        let changed = self.conn.execute(
            "INSERT INTO chat_queued_messages
             (id, session_id, client_turn_id, request_hash, payload_json, created_at)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6
             WHERE EXISTS (SELECT 1 FROM chat_sessions WHERE id = ?2)
             AND NOT EXISTS (SELECT 1 FROM chat_steer_receipts WHERE session_id = ?2 AND client_turn_id = ?3)",
            params![
                message.id,
                message.session_id,
                message.client_turn_id,
                message.request_hash,
                message.payload_json,
                message.created_at,
            ],
        )?;
        if changed == 0 {
            return Err(anyhow!(
                "chat session not found or message already admitted as steering"
            ));
        }
        Ok(())
    }

    pub fn update_queued_chat_message(&self, id: &str, payload_json: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE chat_queued_messages SET payload_json = ?2 WHERE id = ?1",
            params![id, payload_json],
        )?;
        Ok(())
    }

    pub fn delete_queued_chat_message(&self, id: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM chat_queued_messages WHERE id = ?1",
            params![id],
        )?;
        Ok(())
    }

    pub fn consume_queued_steer_message(&self, id: &str) -> Result<()> {
        let tx = self.begin_immediate()?;
        tx.execute(
            "INSERT OR IGNORE INTO chat_steer_receipts (session_id, client_turn_id, request_hash, delivered)
             SELECT session_id, client_turn_id, request_hash, 1
             FROM chat_queued_messages
             WHERE id = ?1",
            params![id],
        )?;
        tx.execute(
            "DELETE FROM chat_queued_messages WHERE id = ?1",
            params![id],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn delete_queued_chat_messages_for_session(&self, session_id: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM chat_queued_messages WHERE session_id = ?1",
            params![session_id],
        )?;
        Ok(())
    }

    pub fn list_queued_chat_messages(&self) -> Result<Vec<StoredQueuedChatMessage>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, session_id, client_turn_id, request_hash, payload_json, created_at
             FROM chat_queued_messages ORDER BY created_at ASC, rowid ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(StoredQueuedChatMessage {
                id: row.get(0)?,
                session_id: row.get(1)?,
                client_turn_id: row.get(2)?,
                request_hash: row.get(3)?,
                payload_json: row.get(4)?,
                created_at: row.get(5)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn list_queued_chat_messages_for_session(
        &self,
        session_id: &str,
    ) -> Result<Vec<StoredQueuedChatMessage>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, session_id, client_turn_id, request_hash, payload_json, created_at
             FROM chat_queued_messages WHERE session_id = ?1
             ORDER BY created_at ASC, rowid ASC",
        )?;
        let rows = stmt.query_map(params![session_id], |row| {
            Ok(StoredQueuedChatMessage {
                id: row.get(0)?,
                session_id: row.get(1)?,
                client_turn_id: row.get(2)?,
                request_hash: row.get(3)?,
                payload_json: row.get(4)?,
                created_at: row.get(5)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn update_chat_turn_progress(
        &self,
        id: &str,
        state: &str,
        delivery_state: &str,
        attempt_count: i64,
        next_retry_at: Option<i64>,
    ) -> Result<()> {
        let tx = self
            .conn
            .is_autocommit()
            .then(|| self.begin_immediate())
            .transpose()?;
        let now = now_ms();
        let changed = self.conn.execute(
            "UPDATE chat_turns SET state = ?2, delivery_state = ?3, attempt_count = ?4,
                 next_retry_at = ?5, updated_at = ?6
             WHERE id = ?1 AND state IN ('preparing', 'retrying', 'running')",
            params![id, state, delivery_state, attempt_count, next_retry_at, now],
        )?;
        let accepted = changed != 0 && state == "running" && delivery_state == "accepted";
        if accepted {
            self.confirm_flag_wake_delivery(id, now)?;
        }
        if let Some(tx) = tx {
            tx.commit()?;
        }
        if accepted {
            crate::commands::up::api_v2::flag_turn_changed(self, id);
        }
        Ok(())
    }

    pub fn complete_chat_turn(&self, id: &str) -> Result<bool> {
        let tx = self
            .conn
            .is_autocommit()
            .then(|| self.begin_immediate())
            .transpose()?;
        let now = now_ms();
        let changed = self.conn.execute(
            "UPDATE chat_turns SET state = 'completed', delivery_state = 'accepted', next_retry_at = NULL,
                 error_kind = NULL, error_message = NULL, recovery_action = NULL,
                 updated_at = ?2 WHERE id = ?1
                   AND state IN ('preparing', 'retrying', 'running')",
            params![id, now],
        )?;
        if changed != 0 {
            self.confirm_flag_wake_delivery(id, now)?;
        }
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(changed > 0)
    }

    pub fn fail_chat_turn(
        &self,
        id: &str,
        delivery_state: &str,
        error_kind: &str,
        error_message: &str,
        recovery_action: Option<&str>,
    ) -> Result<bool> {
        let changed = self.conn.execute(
            "UPDATE chat_turns SET state = 'failed', delivery_state = ?2,
                 next_retry_at = NULL, error_kind = ?3, error_message = ?4,
                 recovery_action = ?5, updated_at = ?6 WHERE id = ?1
                   AND state IN ('preparing', 'retrying', 'running')",
            params![
                id,
                delivery_state,
                error_kind,
                error_message,
                recovery_action,
                now_ms(),
            ],
        )?;
        Ok(changed > 0)
    }

    pub fn interrupt_chat_turn(&self, id: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE chat_turns SET state = 'interrupted', next_retry_at = NULL,
                 recovery_action = NULL, error_kind = 'cancelled', updated_at = ?2
             WHERE id = ?1 AND state IN ('preparing', 'retrying', 'running', 'failed')
               AND recovered_by_turn_id IS NULL",
            params![id, now_ms()],
        )?;
        Ok(())
    }

    pub fn mark_chat_turn_recovered(&self, id: &str, recovered_by: &str) -> Result<bool> {
        let changed = self.conn.execute(
            "UPDATE chat_turns SET recovered_by_turn_id = ?2, recovery_action = NULL,
                 updated_at = ?3
             WHERE id = ?1 AND recovered_by_turn_id IS NULL AND state = 'failed'",
            params![id, recovered_by, now_ms()],
        )?;
        Ok(changed > 0)
    }

    pub fn mark_chat_turn_recovered_with_message(
        &self,
        id: &str,
        recovered_by: &str,
        message: &StoredChatMessage,
    ) -> Result<bool> {
        let transaction = self.begin_immediate()?;
        let changed = transaction.execute(
            "UPDATE chat_turns SET recovered_by_turn_id = ?2, recovery_action = NULL,
                 updated_at = ?3
             WHERE id = ?1 AND recovered_by_turn_id IS NULL AND state = 'failed'",
            params![id, recovered_by, now_ms()],
        )?;
        if changed > 0 {
            upsert_chat_message_with(&transaction, message)?;
        }
        transaction.commit()?;
        Ok(changed > 0)
    }

    pub fn reset_chat_turn_for_retry(&self, id: &str, started_at: i64) -> Result<bool> {
        let transaction = self.begin_immediate()?;
        let changed = transaction.execute(
            "UPDATE chat_turns SET state = 'preparing', delivery_state = 'not_sent',
                 attempt_count = 0, next_retry_at = NULL, error_kind = NULL,
                 error_message = NULL, recovery_action = NULL, updated_at = ?2
             WHERE id = ?1 AND state = 'failed' AND recovery_action = 'retry'
                   AND recovered_by_turn_id IS NULL",
            params![id, started_at],
        )?;
        if changed > 0 {
            transaction.execute(
                "UPDATE chat_messages SET completed_at = NULL, created_at = ?2 WHERE id =
                 (SELECT assistant_message_id FROM chat_turns WHERE id = ?1)",
                params![id, started_at],
            )?;
        }
        transaction.commit()?;
        Ok(changed > 0)
    }

    pub fn set_chat_turn_settings(&self, id: &str, settings_json: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE chat_turns SET settings_json = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, settings_json, now_ms()],
        )?;
        Ok(())
    }

    pub fn set_chat_session_recovery_settings(
        &self,
        id: &str,
        model: Option<&str>,
        service_tier: Option<&str>,
        permission_mode: Option<&str>,
        plan_state: Option<(bool, bool)>,
        reasoning_level: Option<&str>,
    ) -> Result<()> {
        let transaction = self.begin_immediate()?;
        let (plan_mode, plan_reset_pending) = plan_state
            .map(|(mode, reset)| (Some(mode), Some(reset)))
            .unwrap_or((None, None));
        transaction.execute(
            "UPDATE chat_sessions
             SET model = ?2, service_tier = ?3, permission_mode = ?4,
                 plan_mode = COALESCE(?5, plan_mode),
                 plan_reset_pending = COALESCE(?6, plan_reset_pending),
                 reasoning_level = ?7, updated_at = ?8
             WHERE id = ?1",
            params![
                id,
                model,
                service_tier,
                permission_mode,
                plan_mode,
                plan_reset_pending,
                reasoning_level,
                now_ms()
            ],
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub fn fail_chat_turn_for_quit(&self, turn_id: &str) -> Result<()> {
        self.conn.execute(
            &format!(
                "UPDATE chat_turns
                 SET state = 'failed', error_kind = '{QUIT_ERROR_KIND}',
                     error_message = 'OpenResearch quit before this turn finished.',
                     recovery_action = {RECOVERY_ACTION_SQL},
                     next_retry_at = NULL, updated_at = ?1
                 WHERE state IN ('preparing', 'retrying', 'running')
                   AND id = ?2"
            ),
            params![now_ms(), turn_id],
        )?;
        Ok(())
    }

    pub fn chat_turns_to_resume(&self) -> Result<Vec<StoredChatTurn>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {CHAT_TURN_COLS} FROM chat_turns
             WHERE state = 'failed' AND error_kind = '{QUIT_ERROR_KIND}'
               AND recovery_action IS NOT NULL AND recovered_by_turn_id IS NULL
               AND NOT EXISTS (
                 SELECT 1 FROM chat_turns later
                 WHERE later.session_id = chat_turns.session_id
                   AND (later.created_at, later.rowid) > (chat_turns.created_at, chat_turns.rowid)
               )
             ORDER BY created_at ASC"
        ))?;
        let rows = stmt.query_map([], row_to_chat_turn)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn reconcile_unfinished_chat_turns(&self) -> Result<Vec<StoredChatTurn>> {
        self.finalize_usage_turns("codex-late:", "cancelled")?;
        self.reconcile_unfinished_chat_turns_inner(true, &[])
    }

    pub fn reconcile_expired_unfinished_chat_turns(
        &self,
        held: &[String],
    ) -> Result<Vec<StoredChatTurn>> {
        self.reconcile_unfinished_chat_turns_inner(false, held)
    }

    fn reconcile_unfinished_chat_turns_inner(
        &self,
        include_existing_failures: bool,
        held: &[String],
    ) -> Result<Vec<StoredChatTurn>> {
        let now = now_ms();
        let transaction = self.begin_immediate()?;
        expire_turn_leases(&transaction, held)?;
        let newly_reconciled = {
            let mut statement = transaction.prepare(
                "SELECT id FROM chat_turns
                 WHERE state IN ('preparing', 'retrying', 'running')
                   AND NOT EXISTS (
                     SELECT 1 FROM chat_turn_leases
                     WHERE chat_turn_leases.chat_session_id = chat_turns.session_id
                   )",
            )?;
            let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
            rows.collect::<std::result::Result<std::collections::HashSet<_>, _>>()?
        };
        transaction.execute(
            &format!(
                "UPDATE chat_turns
                 SET state = 'failed',
                     error_kind = CASE WHEN {RESTART_RETRY_SQL}
                         THEN 'server_quit' ELSE 'server_restarted' END,
                     restart_retried = restart_retried OR ({RESTART_RETRY_SQL}),
                     error_message = 'OpenResearch restarted before this turn finished.',
                     recovery_action = {RECOVERY_ACTION_SQL},
                     next_retry_at = NULL, updated_at = ?1
                 WHERE state IN ('preparing', 'retrying', 'running')
                   AND NOT EXISTS (
                     SELECT 1 FROM chat_turn_leases
                     WHERE chat_turn_leases.chat_session_id = chat_turns.session_id
                   )"
            ),
            params![now],
        )?;
        transaction.commit()?;
        self.recover_terminal_usage()?;
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {CHAT_TURN_COLS} FROM chat_turns
             WHERE state = 'failed' AND recovery_action IS NOT NULL
               AND recovered_by_turn_id IS NULL
             ORDER BY created_at ASC"
        ))?;
        let rows = stmt.query_map([], row_to_chat_turn)?;
        let rows = rows.collect::<std::result::Result<Vec<_>, _>>()?;
        if include_existing_failures {
            Ok(rows)
        } else {
            Ok(rows
                .into_iter()
                .filter(|turn| newly_reconciled.contains(&turn.id))
                .collect())
        }
    }

    pub fn latest_chat_message_id(&self, session_id: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id FROM chat_messages WHERE session_id = ?1
                 ORDER BY created_at DESC, rowid DESC LIMIT 1",
                params![session_id],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn list_chat_messages(&self, session_id: &str) -> Result<Vec<StoredChatMessage>> {
        self.list_chat_messages_since(session_id, i64::MIN)
    }

    pub fn recent_user_message_parts(
        &self,
        except_session: &str,
        harness: &str,
        profile_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT parts_json FROM chat_messages WHERE role = 'user' AND session_id != ?1
             AND session_id IN (SELECT id FROM chat_sessions WHERE harness = ?2
                 AND profile_id IS ?3 AND {TOP_LEVEL_CHATS})
             ORDER BY created_at DESC LIMIT ?4"
        ))?;
        let rows = stmt.query_map(
            params![except_session, harness, profile_id, limit as i64],
            |row| row.get(0),
        )?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn unconfirmed_chat_replies(
        &self,
        session_id: &str,
    ) -> Result<std::collections::HashSet<String>> {
        let mut query = self.conn.prepare(
            "SELECT assistant_message_id FROM chat_turns WHERE session_id = ?1
             AND state != 'completed' AND delivery_state != 'accepted'",
        )?;
        let replies = query
            .query_map([session_id], |row| row.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(replies)
    }

    pub fn list_chat_messages_since(
        &self,
        session_id: &str,
        since: i64,
    ) -> Result<Vec<StoredChatMessage>> {
        let mut stmt = self.conn.prepare(
            // rowid tiebreak: a user message and its reply can share a millisecond.
            "SELECT id, session_id, role, parts_json, created_at, parent_id,
                    base_native_session_id, result_native_session_id, completed_at, native_harness,
                    result_native_message_id
             FROM chat_messages
             WHERE session_id = ?1 AND created_at >= ?2 ORDER BY created_at ASC, rowid ASC",
        )?;
        let rows = stmt.query_map(params![session_id, since], |row| {
            Ok(StoredChatMessage {
                id: row.get(0)?,
                session_id: row.get(1)?,
                role: row.get(2)?,
                parts_json: row.get(3)?,
                created_at: row.get(4)?,
                completed_at: row.get(8)?,
                parent_id: row.get(5)?,
                base_native_session_id: row.get(6)?,
                result_native_session_id: row.get(7)?,
                native_harness: row.get(9)?,
                result_native_message_id: row.get(10)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn has_chat_messages(&self, session_id: &str) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM chat_messages WHERE session_id = ?1)",
            params![session_id],
            |row| row.get(0),
        )?)
    }

    pub fn chat_message_ids_with_prefix(&self, hex: &str) -> Result<Vec<String>> {
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(Vec::new());
        }
        let mut stmt = self
            .conn
            .prepare("SELECT id FROM chat_messages WHERE id GLOB ?1 LIMIT 2")?;
        let rows = stmt.query_map([format!("msg_{hex}*")], |row| row.get(0))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn get_chat_message(&self, id: &str) -> Result<Option<StoredChatMessage>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, session_id, role, parts_json, created_at, parent_id,
                        base_native_session_id, result_native_session_id, completed_at, native_harness,
                        result_native_message_id
                 FROM chat_messages WHERE id = ?1",
                params![id],
                |row| {
                    Ok(StoredChatMessage {
                        id: row.get(0)?,
                        session_id: row.get(1)?,
                        role: row.get(2)?,
                        parts_json: row.get(3)?,
                        created_at: row.get(4)?,
                        completed_at: row.get(8)?,
                        parent_id: row.get(5)?,
                        base_native_session_id: row.get(6)?,
                        result_native_session_id: row.get(7)?,
                        native_harness: row.get(9)?,
                        result_native_message_id: row.get(10)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn overleaf_link(&self, project_id: &str, tex_path: &str) -> Result<Option<OverleafLink>> {
        Ok(self
            .conn
            .query_row(
                "SELECT overleaf_project_id, host, head, baseline, root FROM overleaf_links
                 WHERE project_id = ?1 AND tex_path = ?2",
                params![project_id, tex_path],
                |row| {
                    let baseline: String = row.get(3)?;
                    Ok(OverleafLink {
                        overleaf_project_id: row.get(0)?,
                        host: row.get(1)?,
                        head: row.get(2)?,
                        root: row.get(4)?,
                        baseline: serde_json::from_str(&baseline).unwrap_or_default(),
                    })
                },
            )
            .optional()?)
    }

    pub fn set_overleaf_link(
        &self,
        project_id: &str,
        tex_path: &str,
        link: &OverleafLink,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO overleaf_links
               (project_id, tex_path, overleaf_project_id, host, head, baseline, root)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(project_id, tex_path) DO UPDATE SET
               overleaf_project_id = excluded.overleaf_project_id,
               host = excluded.host,
               head = excluded.head,
               baseline = excluded.baseline,
               root = excluded.root",
            params![
                project_id,
                tex_path,
                link.overleaf_project_id,
                link.host,
                link.head,
                serde_json::to_string(&link.baseline)?,
                link.root
            ],
        )?;
        Ok(())
    }

    pub fn clear_overleaf_link(&self, project_id: &str, tex_path: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM overleaf_links WHERE project_id = ?1 AND tex_path = ?2",
            params![project_id, tex_path],
        )?;
        Ok(())
    }

    pub fn upsert_ssh_host_test(&self, t: &SshHostTest) -> Result<()> {
        self.conn.execute(
            "INSERT INTO ssh_host_tests (host, reachable, git_found, tools_found, missing_tools, error, tested_at)
             VALUES (?1, ?2, 0, ?3, ?4, ?5, ?6)
             ON CONFLICT(host) DO UPDATE SET
               reachable = excluded.reachable,
               tools_found = excluded.tools_found,
               missing_tools = excluded.missing_tools,
               error = excluded.error,
               tested_at = excluded.tested_at",
            params![
                t.host,
                t.reachable,
                t.tools_found,
                t.missing_tools.join(","),
                t.error,
                t.tested_at
            ],
        )?;
        Ok(())
    }

    pub fn list_ssh_host_tests(&self) -> Result<Vec<SshHostTest>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT host, reachable, tools_found, missing_tools, error, tested_at FROM ssh_host_tests",
            )?;
        let rows = stmt.query_map([], |row| {
            let missing_tools = row.get::<_, String>(3)?;
            Ok(SshHostTest {
                host: row.get(0)?,
                reachable: row.get(1)?,
                tools_found: row.get(2)?,
                missing_tools: missing_tools
                    .split(',')
                    .filter(|tool| !tool.is_empty())
                    .map(str::to_string)
                    .collect(),
                error: row.get(4)?,
                tested_at: row.get(5)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }
}

#[derive(Debug, Clone)]
pub struct OverleafLink {
    pub overleaf_project_id: String,
    pub host: String,
    pub head: String,
    pub baseline: std::collections::BTreeMap<String, String>,
    pub root: String,
}

impl OverleafLink {
    pub fn project(&self) -> crate::local::overleaf::Project {
        crate::local::overleaf::Project {
            id: self.overleaf_project_id.clone(),
            host: self.host.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SshHostTest {
    #[serde(skip_serializing)]
    pub host: String,
    pub reachable: bool,
    pub tools_found: bool,
    pub missing_tools: Vec<String>,
    pub error: Option<String>,
    pub tested_at: i64,
}

#[derive(Debug, Clone)]
pub struct StoredChatSession {
    pub profile_id: Option<String>,
    pub id: String,
    pub project_id: String,
    pub harness: String,
    pub native_session_id: Option<String>,
    pub native_fork_at: Option<String>,
    pub title: Option<String>,
    pub title_source: Option<String>,
    pub model: Option<String>,
    pub service_tier: Option<String>,
    pub permission_mode: Option<String>,
    pub plan_mode: bool,
    /// Codex must send one `collaborationMode: default` after leaving Plan;
    /// persisted so a restart cannot strand the native thread in Plan.
    pub plan_reset_pending: bool,
    pub reasoning_level: Option<String>,
    pub archived: bool,
    pub context_usage_json: Option<String>,
    pub bootstrap_context: Option<String>,
    pub goal: Option<String>,
    pub active_leaf_id: Option<String>,
    pub side_parent_session_id: Option<String>,
    pub side_parent_leaf_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StoredAgentSelection {
    pub profile: Option<String>,
    pub harness: String,
    pub model: Option<String>,
    pub service_tier: Option<String>,
    pub permission_mode: Option<String>,
    pub reasoning_level: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compute: Option<ComputeDefault>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<StoredAgentSelection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled_lit_sources: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "SlurmDefaults::is_empty")]
    pub slurm: SlurmDefaults,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub k8s_namespace: Option<String>,
    /// Fields from a newer orx, kept across this version's saves.
    #[serde(flatten)]
    unknown: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SlurmDefaults {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partition: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qos: Option<String>,
}

impl SlurmDefaults {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ComputeDefault {
    pub backend: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flavor: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum RunBannerLevel {
    Line,
    Strip,
}

impl RunBannerLevel {
    pub fn parse(level: &str) -> Option<Self> {
        match level {
            "line" => Some(Self::Line),
            "strip" => Some(Self::Strip),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Line => "line",
            Self::Strip => "strip",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum RunDismissal {
    Dismissed,
    NotAssociated,
    Refused(&'static str),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatProjectMove {
    pub name: String,
    pub path: String,
    pub proposal: Option<String>,
    pub requested_at: i64,
    pub scratch: Option<bool>,
}

impl ChatProjectMove {
    fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            name: row.get(0)?,
            path: row.get(1)?,
            proposal: row.get(2)?,
            requested_at: row.get(3)?,
            scratch: row.get(4)?,
        })
    }
}

pub struct StoredChatShownRun {
    pub session_id: String,
    pub run: StoredRun,
    pub experiment_name: Option<String>,
    pub experiment_slug: String,
    pub run_no: i64,
    pub run_count: i64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct StoredUiState {
    pub onboarding_completed: bool,
    pub tour_completed: bool,
    pub preferred_agent: Option<StoredAgentSelection>,
    pub workspace: Option<GlobalWorkspaceState>,
    pub nested_delegation: bool,
    pub opencode_free_models: bool,
    pub opencode_review_model: Option<String>,
    pub favorite_models: Vec<String>,
    pub hidden_models: Vec<String>,
    pub hidden_agents: Vec<String>,
    pub model_section_order: Vec<String>,
    pub collapsed_model_sections: Vec<String>,
    pub model_sightings: Option<serde_json::Value>,
    pub run_banner: RunBannerLevel,
    pub run_watching: bool,
    pub seen_nudges: Vec<String>,
    pub created_at: Option<i64>,
    pub status_for_new_chats: bool,
    pub machine_icon: Option<serde_json::Value>,
    pub machine_names: std::collections::BTreeMap<String, String>,
    pub reply_suggestions: bool,
}

#[derive(Debug, Clone)]
pub struct StoredChatMessage {
    pub id: String,
    pub session_id: String,
    pub role: String,
    pub parts_json: String,
    pub created_at: i64,
    pub completed_at: Option<i64>,
    pub parent_id: Option<String>,
    pub base_native_session_id: Option<String>,
    pub result_native_session_id: Option<String>,
    pub result_native_message_id: Option<String>,
    pub native_harness: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredTurnCheckpoint {
    pub keep_id: String,
    pub offset: u64,
    pub state_json: String,
}

pub enum TurnCheckpointWrite<'a> {
    Keep,
    Set {
        turn_id: &'a str,
        keep_id: &'a str,
        offset: u64,
        state_json: &'a str,
    },
    Clear {
        turn_id: &'a str,
    },
}

fn write_turn_checkpoint(conn: &Connection, checkpoint: TurnCheckpointWrite<'_>) -> Result<()> {
    match checkpoint {
        TurnCheckpointWrite::Keep => {}
        TurnCheckpointWrite::Set {
            turn_id,
            keep_id,
            offset,
            state_json,
        } => {
            conn.execute(
                "INSERT INTO chat_turn_checkpoints (turn_id, keep_id, offset, state_json, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(turn_id) DO UPDATE SET keep_id = ?2, offset = ?3, state_json = ?4,
                     updated_at = ?5",
                params![turn_id, keep_id, offset as i64, state_json, now_ms()],
            )?;
        }
        TurnCheckpointWrite::Clear { turn_id } => {
            conn.execute(
                "DELETE FROM chat_turn_checkpoints WHERE turn_id = ?1",
                params![turn_id],
            )?;
        }
    }
    Ok(())
}

fn upsert_chat_message_with(conn: &Connection, m: &StoredChatMessage) -> Result<()> {
    conn.execute(
        "INSERT INTO chat_messages
                 (id, session_id, role, parts_json, created_at, parent_id,
                  base_native_session_id, result_native_session_id, completed_at, native_harness,
                  result_native_message_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9,
                     COALESCE(?10, (SELECT harness FROM chat_sessions WHERE id = ?2
                         AND (?7 IS NOT NULL OR ?8 IS NOT NULL))), ?11)
             ON CONFLICT(id) DO UPDATE SET
                 parts_json = excluded.parts_json,
                 completed_at = COALESCE(excluded.completed_at, completed_at),
                 result_native_session_id = COALESCE(
                     excluded.result_native_session_id, result_native_session_id),
                 result_native_message_id = COALESCE(
                     excluded.result_native_message_id, result_native_message_id),
                 native_harness = COALESCE(excluded.native_harness, native_harness)",
        params![
            m.id,
            m.session_id,
            m.role,
            m.parts_json,
            m.created_at,
            m.parent_id,
            m.base_native_session_id,
            m.result_native_session_id,
            m.completed_at,
            m.native_harness,
            m.result_native_message_id
        ],
    )?;
    Ok(())
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StoredChatTurn {
    pub id: String,
    pub session_id: String,
    pub user_message_id: Option<String>,
    pub assistant_message_id: String,
    pub client_turn_id: String,
    pub request_hash: String,
    pub prepared_input: String,
    #[serde(skip)]
    pub flag_input: Option<String>,
    pub settings_json: String,
    pub state: String,
    pub delivery_state: String,
    pub attempt_count: i64,
    pub next_retry_at: Option<i64>,
    pub error_kind: Option<String>,
    pub error_message: Option<String>,
    pub recovery_action: Option<String>,
    pub recovered_by_turn_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone)]
pub struct StoredQueuedChatMessage {
    pub id: String,
    pub session_id: String,
    pub client_turn_id: String,
    pub request_hash: String,
    pub payload_json: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatTurnAdmission {
    Inserted,
    Existing(Box<StoredChatTurn>),
    Conflict,
}

const CHAT_TURN_COLS: &str = "id, session_id, user_message_id, assistant_message_id, \
    client_turn_id, request_hash, prepared_input, settings_json, state, delivery_state, \
    attempt_count, next_retry_at, error_kind, error_message, recovery_action, \
    recovered_by_turn_id, created_at, updated_at, flag_input";

fn row_to_chat_turn(
    row: &rusqlite::Row<'_>,
) -> std::result::Result<StoredChatTurn, rusqlite::Error> {
    Ok(StoredChatTurn {
        id: row.get(0)?,
        session_id: row.get(1)?,
        user_message_id: row.get(2)?,
        assistant_message_id: row.get(3)?,
        client_turn_id: row.get(4)?,
        request_hash: row.get(5)?,
        prepared_input: row.get(6)?,
        flag_input: row.get(18)?,
        settings_json: row.get(7)?,
        state: row.get(8)?,
        delivery_state: row.get(9)?,
        attempt_count: row.get(10)?,
        next_retry_at: row.get(11)?,
        error_kind: row.get(12)?,
        error_message: row.get(13)?,
        recovery_action: row.get(14)?,
        recovered_by_turn_id: row.get(15)?,
        created_at: row.get(16)?,
        updated_at: row.get(17)?,
    })
}

const TOP_LEVEL_CHATS: &str = "side_parent_session_id IS NULL
     AND id NOT IN (SELECT session_id FROM chat_delegates)
     AND id NOT IN (SELECT session_id FROM swarm_members)
     AND id NOT IN (SELECT companion_session_id FROM swarms WHERE companion_session_id IS NOT NULL)";

const CHAT_SESSION_COLS: &str = "id, project_id, harness, native_session_id, title, model, service_tier, \
     permission_mode, plan_mode, plan_reset_pending, reasoning_level, archived, context_usage_json, \
     created_at, updated_at, title_source, bootstrap_context, active_leaf_id, \
     goal, side_parent_session_id, side_parent_leaf_id, native_fork_at, profile_id";

fn row_to_chat_session(
    row: &rusqlite::Row<'_>,
) -> std::result::Result<StoredChatSession, rusqlite::Error> {
    Ok(StoredChatSession {
        id: row.get(0)?,
        project_id: row.get(1)?,
        harness: row.get(2)?,
        native_session_id: row.get(3)?,
        title: row.get(4)?,
        model: row.get(5)?,
        service_tier: row.get(6)?,
        permission_mode: row.get(7)?,
        plan_mode: row.get(8)?,
        plan_reset_pending: row.get(9)?,
        reasoning_level: row.get(10)?,
        archived: row.get(11)?,
        context_usage_json: row.get(12)?,
        created_at: row.get(13)?,
        updated_at: row.get(14)?,
        title_source: row.get(15)?,
        bootstrap_context: row.get(16)?,
        active_leaf_id: row.get(17)?,
        goal: row.get(18)?,
        side_parent_session_id: row.get(19)?,
        side_parent_leaf_id: row.get(20)?,
        native_fork_at: row.get(21)?,
        profile_id: row.get(22)?,
    })
}

const RUN_NOTICE_RETRY_WINDOW_MS: i64 = 24 * 60 * 60 * 1000;

impl Store {
    pub(crate) fn engine_host_auth(
        &self,
        alias: &str,
    ) -> Result<crate::engine::transport::AuthState> {
        let json: Option<String> = self
            .conn
            .query_row(
                "SELECT state_json FROM engine_host_auth WHERE alias = ?1",
                [alias],
                |row| row.get(0),
            )
            .optional()?;
        json.map(|json| serde_json::from_str(&json).map_err(Into::into))
            .transpose()
            .map(Option::unwrap_or_default)
    }

    pub(crate) fn save_engine_host_auth(
        &self,
        alias: &str,
        state: &crate::engine::transport::AuthState,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO engine_host_auth (alias, state_json) VALUES (?1, ?2) ON CONFLICT(alias) DO UPDATE SET state_json = excluded.state_json",
            params![alias, serde_json::to_string(state)?],
        )?;
        Ok(())
    }

    pub fn engine_hosts(
        &self,
    ) -> Result<Vec<(String, String, crate::engine::transport::HostState)>> {
        let mut query = self
            .conn
            .prepare("SELECT alias, root FROM engine_hosts ORDER BY alias, root")?;
        let rows = query.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        rows.map(|row| {
            let (alias, root) = row?;
            let state = self.engine_host(&alias, &root)?.unwrap();
            Ok((alias, root, state))
        })
        .collect()
    }

    pub(crate) fn engine_root(
        &self,
        alias: &str,
        root: &str,
    ) -> Result<Option<crate::engine::transport::HostState>> {
        let json: Option<String> = self
            .conn
            .query_row(
                "SELECT state_json FROM engine_hosts WHERE alias = ?1 AND root = ?2",
                params![alias, root],
                |row| row.get(0),
            )
            .optional()?;
        json.map(|json| serde_json::from_str(&json).map_err(Into::into))
            .transpose()
    }

    pub fn engine_host(
        &self,
        alias: &str,
        root: &str,
    ) -> Result<Option<crate::engine::transport::HostState>> {
        let Some(mut state) = self.engine_root(alias, root)? else {
            return Ok(None);
        };
        if let Some((since, cause)) = self.engine_host_auth(alias)?.blocked {
            state.status = crate::engine::transport::Status::NeedsAuth;
            state.since_ms = since;
            state.cause = Some(cause);
            state.next_retry_ms = None;
        }
        Ok(Some(state))
    }

    pub fn save_engine_host(
        &self,
        alias: &str,
        root: &str,
        state: &crate::engine::transport::HostState,
    ) -> Result<()> {
        use crate::engine::transport::Status;
        let blocked = state.status == Status::NeedsAuth;
        let json = serde_json::json!({
            "status": if blocked { &Status::Idle } else { &state.status },
            "since_ms": state.since_ms, "failures": state.failures,
            "last_live_ms": state.last_live_ms,
            "next_retry_ms": state.next_retry_ms,
            "cause": if blocked { None } else { state.cause.as_ref() },
        });
        self.conn.execute(
            "INSERT INTO engine_hosts (alias, root, state_json) VALUES (?1, ?2, ?3) ON CONFLICT(alias, root) DO UPDATE SET state_json = excluded.state_json",
            params![alias, root, json.to_string()],
        )?;
        Ok(())
    }

    pub(crate) fn forget_engine_host(&self, alias: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM engine_hosts WHERE alias = ?1", params![alias])?;
        self.conn.execute(
            "DELETE FROM engine_host_auth WHERE alias = ?1",
            params![alias],
        )?;
        Ok(())
    }

    pub fn insert_submitting_run(&self, run: SubmittingRun<'_>) -> Result<()> {
        let backend_json = crate::engine::handle::backend_json(run.id, None, run.metadata)?;
        self.conn.execute(
            "INSERT INTO runs (id, experiment_id, project_id, status, backend_json, command,
                               created_at, updated_at, commit_sha, chat_session_id, spec_digest,
                               launch_spec, monitor_config_json)
             VALUES (?1, ?2, ?3, 'submitting', ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                run.id,
                run.experiment_id,
                run.project_id,
                backend_json,
                run.command,
                run.created_at,
                run.created_at,
                run.commit_sha,
                run.chat_session_id,
                run.spec_digest,
                serde_json::to_string(run.launch)?,
                run.monitor_config,
            ],
        )?;
        Ok(())
    }

    pub(crate) fn run_monitor_config(&self, run_id: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT monitor_config_json FROM runs WHERE id = ?1",
                [run_id],
                |row| row.get(0),
            )
            .optional()?
            .flatten())
    }

    pub fn engine_run_state(&self, run_id: &str) -> Result<Option<EngineRunState>> {
        fn json<T: serde::de::DeserializeOwned>(value: Option<String>) -> Result<Option<T>> {
            Ok(value.map(|json| serde_json::from_str(&json)).transpose()?)
        }

        let row = self
            .conn
            .query_row(
                "SELECT contact, spec_digest, submission_attempt, submission_fence,
                        cancel_accepted_at, launch_spec, notify_cursor, cancel_unconfirmed, started_at,
                        CASE WHEN status IN ('submitting', 'starting') THEN waiting_reason END
                 FROM runs WHERE id = ?1",
                [run_id],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, u32>(2)?,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, Option<i64>>(4)?,
                        row.get::<_, Option<String>>(5)?,
                        row.get::<_, Option<String>>(6)?,
                        row.get::<_, Option<String>>(7)?,
                        row.get::<_, Option<i64>>(8)?,
                        row.get::<_, Option<String>>(9)?,
                    ))
                },
            )
            .optional()?;
        let Some((
            contact,
            spec_digest,
            submission_attempt,
            fence,
            cancel_accepted_at,
            launch,
            notify,
            cancel_unconfirmed,
            started_at,
            waiting_reason,
        )) = row
        else {
            return Ok(None);
        };
        Ok(Some(EngineRunState {
            started_at,
            contact: json(contact)?.unwrap_or(Contact::Live),
            cancel_unconfirmed: json(cancel_unconfirmed)?,
            waiting_reason,
            spec_digest,
            submission_attempt,
            submission_fence: json(fence)?,
            cancel_accepted_at,
            launch: json(launch)?,
            notify_cursor: json(notify)?,
        }))
    }

    pub fn set_notify_cursor(&self, run_id: &str, cursor: &NotifyCursor) -> Result<()> {
        self.conn.execute(
            "UPDATE runs SET notify_cursor = ?2 WHERE id = ?1",
            params![run_id, serde_json::to_string(cursor)?],
        )?;
        Ok(())
    }

    pub fn legacy_watches(&self) -> Result<Vec<(String, Option<SeenRow>)>> {
        let mut stmt = self.conn.prepare(
            "SELECT run_id, seen_status, seen_updated_at FROM legacy_watches ORDER BY run_id",
        )?;
        let rows = stmt.query_map([], |row| {
            let seen = match (row.get(1)?, row.get(2)?) {
                (Some(status), Some(updated_at)) => Some((status, updated_at)),
                _ => None,
            };
            Ok((row.get(0)?, seen))
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn watch_legacy_run(&self, run_id: &str, seen: Option<(&str, i64)>) -> Result<()> {
        self.conn.execute(
            "INSERT INTO legacy_watches (run_id, seen_status, seen_updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(run_id) DO UPDATE SET
               seen_status = COALESCE(excluded.seen_status, seen_status),
               seen_updated_at = COALESCE(excluded.seen_updated_at, seen_updated_at)",
            params![run_id, seen.map(|seen| seen.0), seen.map(|seen| seen.1)],
        )?;
        Ok(())
    }

    pub fn unwatch_legacy_run(&self, run_id: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM legacy_watches WHERE run_id = ?1", [run_id])?;
        Ok(())
    }

    pub fn last_notice_at(&self, run_id: &str, kind: &str) -> Result<Option<i64>> {
        Ok(self.conn.query_row(
            "SELECT MAX(created_at) FROM run_notices WHERE run_id = ?1 AND kind = ?2",
            params![run_id, kind],
            |row| row.get(0),
        )?)
    }

    pub fn set_run_contact(&self, run_id: &str, contact: &Contact) -> Result<bool> {
        let json = match contact {
            Contact::Live => None,
            _ => Some(serde_json::to_string(contact)?),
        };
        Ok(self.conn.execute(
            "UPDATE runs SET contact = ?2 WHERE id = ?1",
            params![run_id, json],
        )? == 1)
    }

    pub fn set_submission_fence(
        &self,
        run_id: &str,
        attempt: u32,
        fence: &SubmissionFence,
    ) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE runs SET submission_fence = ?3
             WHERE id = ?1 AND status = 'submitting' AND submission_attempt = ?2
               AND submission_fence IS NULL AND cancel_accepted_at IS NULL",
            params![run_id, attempt, serde_json::to_string(fence)?],
        )? == 1)
    }

    pub fn clear_submission_fence(&self, run_id: &str, attempt: u32) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE runs SET submission_fence = NULL
             WHERE id = ?1 AND status = 'submitting' AND submission_attempt = ?2",
            params![run_id, attempt],
        )? == 1)
    }

    pub fn advance_submission_attempt(&self, run_id: &str, attempt: u32) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE runs SET submission_attempt = submission_attempt + 1, submission_fence = NULL
             WHERE id = ?1 AND status = 'submitting' AND submission_attempt = ?2
               AND submission_attempt < ?3 AND cancel_accepted_at IS NULL",
            params![run_id, attempt, u32::MAX],
        )? == 1)
    }

    pub fn record_run_handle(
        &self,
        run_id: &str,
        attempt: u32,
        handle: &crate::engine::handle::Handle,
    ) -> Result<bool> {
        let tx = self
            .conn
            .is_autocommit()
            .then(|| self.begin_immediate())
            .transpose()?;
        let run = self
            .get_run(run_id)?
            .ok_or_else(|| anyhow!("Run {run_id} not found"))?;
        let metadata = crate::jobs::BackendDescriptor::parse(&run.backend_json)?;
        let json = crate::engine::handle::backend_json(run_id, Some(handle), &metadata)?;
        let changed = self.conn.execute(
            "UPDATE runs SET backend_json = ?3,
               status = CASE WHEN status = 'submitting' THEN 'starting' ELSE status END,
               updated_at = ?4
             WHERE id = ?1 AND submission_attempt = ?2 AND submission_fence IS NOT NULL
               AND json_extract(backend_json, '$.handle') IS NULL
               AND (status = 'submitting' OR
                 (status IN ('done','failed','cancelled','lost') AND contact IS NOT NULL))",
            params![run_id, attempt, json, now_ms()],
        )?;
        if changed == 1
            && crate::engine::Phase::parse(&run.status)
                .is_some_and(crate::engine::Phase::is_terminal)
        {
            self.queue_log_collection(run_id)?;
            self.queue_signal_collection(run_id)?;
        }
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(changed == 1)
    }

    pub fn record_submitter(
        &self,
        run_id: &str,
        attempt: u32,
        fence: &SubmissionFence,
    ) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE runs SET submission_fence = ?3
             WHERE id = ?1 AND status = 'submitting' AND submission_attempt = ?2
               AND submission_fence IS NOT NULL",
            params![run_id, attempt, serde_json::to_string(fence)?],
        )? == 1)
    }

    pub fn set_engine_phase(
        &self,
        run_id: &str,
        from: &str,
        to: &str,
        ended_at: Option<i64>,
        exit_code: Option<i64>,
        started_at: Option<i64>,
    ) -> Result<bool> {
        let changed = self.conn.execute(
            "UPDATE runs SET status = ?3, updated_at = ?4, ended_at = COALESCE(?5, ended_at),
                             exit_code = COALESCE(?6, exit_code),
                             started_at = COALESCE(started_at, ?7)
             WHERE id = ?1 AND status = ?2",
            params![run_id, from, to, now_ms(), ended_at, exit_code, started_at],
        )? == 1;
        if let Some(status) = RunStatus::parse(to).filter(|status| changed && status.is_terminal())
        {
            self.stage_run_terminal(run_id, status)?;
        }
        Ok(changed)
    }

    pub fn supervisor_lock_paths(&self, run_id: &str) -> Result<[PathBuf; 2]> {
        Ok([
            self.run_lock_path(SUPERVISOR_LOCK, run_id)?,
            self.run_lock_path(SHARED_SSH_LOCK, run_id)?,
        ])
    }

    fn run_lock_path(&self, artifact: (&str, &str), run_id: &str) -> Result<PathBuf> {
        if run_id.is_empty()
            || !run_id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(anyhow!("Invalid run id: {run_id}"));
        }
        Ok(self.run_artifact_path(artifact, run_id))
    }

    pub fn settle_outage_notice(&self, run_id: &str, chat: &str) -> Result<bool> {
        let dedupe = self.outage_dedupe(run_id, chat, ATTENTION)?;
        let withdrawn = self.conn.execute(
            "DELETE FROM run_notices WHERE run_id = ?1 AND chat_session_id = ?2 AND dedupe = ?3
               AND client_turn_id IS NULL",
            params![run_id, chat, dedupe],
        )?;
        self.conn.execute(
            "UPDATE run_notices SET dedupe = 'retired:' || client_turn_id || ':' || dedupe
             WHERE run_id = ?1 AND chat_session_id = ?2 AND dedupe = ?3 AND retired_at IS NOT NULL",
            params![run_id, chat, dedupe],
        )?;
        Ok(withdrawn == 0
            && self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM run_notices
                   WHERE run_id = ?1 AND chat_session_id = ?2 AND dedupe = ?3)",
                params![run_id, chat, dedupe],
                |row| row.get(0),
            )?)
    }

    pub fn accept_run_cancel(&self, run_id: &str, reason: Option<&str>) -> Result<Option<i64>> {
        self.accept_run_stop(run_id, reason, None)
    }

    pub fn accept_run_stop(
        &self,
        run_id: &str,
        reason: Option<&str>,
        stop: Option<&StopContext>,
    ) -> Result<Option<i64>> {
        let path = self.run_lock_path(CANCEL_LOCK, run_id)?;
        let mut lock = open_lifecycle_lock_at(&path)?;
        let _guard = lock.write()?;
        self.accept_run_stop_locked(run_id, reason, stop)
    }

    pub(super) fn accept_run_stop_locked(
        &self,
        run_id: &str,
        reason: Option<&str>,
        stop: Option<&StopContext>,
    ) -> Result<Option<i64>> {
        let now = now_ms();
        let stop = stop.map(serde_json::to_string).transpose()?;
        Ok(self.conn.query_row(
            "UPDATE runs SET cancel_accepted_at = COALESCE(cancel_accepted_at, ?2),
                             updated_at = CASE WHEN cancel_accepted_at IS NULL THEN ?2
                                               ELSE updated_at END,
                             cancel_reason = CASE WHEN cancel_requested = 0 AND cancel_accepted_at IS NULL
                                                  THEN COALESCE(?3, cancel_reason)
                                                  ELSE cancel_reason END,
                             stop_context_json = CASE WHEN cancel_requested = 0 AND cancel_accepted_at IS NULL
                                                      THEN ?4 ELSE stop_context_json END
             WHERE id = ?1 AND status IN ('submitting', 'starting', 'running')
               AND (cancel_requested = 1 OR cancel_accepted_at IS NOT NULL OR ?3 IS NOT NULL)
             RETURNING cancel_accepted_at",
            params![run_id, now, reason, stop],
            |row| row.get(0),
        ).optional()?)
    }

    pub(crate) fn record_rules(
        &self,
        run: &StoredRun,
        counts: &serde_json::Value,
        flags: &[NewFlag],
        stop: Option<(&str, &StopContext)>,
        fresh: impl FnOnce(Option<&str>) -> Result<bool>,
    ) -> Result<Option<i64>> {
        let settings = self.run_monitor_json(&run.experiment_id)?;
        if !fresh(settings.as_deref())? {
            return Ok(None);
        }

        let run_id = &run.id;
        let mut lock = stop
            .map(|_| open_lifecycle_lock_at(&self.run_lock_path(CANCEL_LOCK, run_id)?))
            .transpose()?;
        let _guard = lock.as_mut().map(fd_lock::RwLock::write).transpose()?;
        let tx = self.begin_immediate()?;
        let contact = tx
            .query_row(
                "SELECT contact FROM runs WHERE id = ?1 AND status = 'running'
             AND cancel_requested = 0 AND cancel_accepted_at IS NULL",
                [run_id],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?;
        let Some(contact) = contact else {
            return Ok(None);
        };
        if contact
            .as_deref()
            .map(serde_json::from_str::<Contact>)
            .transpose()?
            .is_some_and(|contact| contact != Contact::Live)
            || self.run_monitor_json(&run.experiment_id)? != settings
        {
            return Ok(None);
        }
        let now = now_ms();
        let accepted = match stop {
            Some((reason, stop)) => {
                self.accept_run_stop_locked(run_id, Some(reason), Some(stop))?
            }
            None => None,
        };
        let mut state = match self.run_monitor_state(run_id)? {
            Some(serde_json::Value::Object(state)) => state,
            _ => serde_json::Map::new(),
        };
        state.insert("ruleState".into(), counts.clone());
        tx.execute(
            "INSERT INTO run_monitor_state (run_id, state_json) VALUES (?1, ?2)
             ON CONFLICT(run_id) DO UPDATE SET state_json = excluded.state_json",
            params![run_id, serde_json::Value::Object(state).to_string()],
        )?;
        self.append_flags(flags, now)?;
        tx.commit()?;
        Ok(accepted)
    }

    pub(crate) fn record_revision(&self, run_id: &str, turn: &str) -> Result<()> {
        let tx = self.begin_immediate()?;
        let now = now_ms();
        let body = serde_json::json!({"turnId": turn});
        tx.execute(
            "INSERT INTO run_monitor_events (run_id, seq, kind, created_at, body_json)
             VALUES (?1, (SELECT COALESCE(MAX(seq), 0) + 1 FROM run_monitor_events WHERE run_id = ?1),
                     'revision', ?2, ?3)",
            params![run_id, now, body.to_string()],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn run_revising(&self, run: &StoredRun) -> Result<bool> {
        if run.status != "cancelled" {
            return Ok(false);
        }
        let revision: Option<String> = self
            .conn
            .query_row(
                "SELECT body_json FROM run_monitor_events WHERE run_id = ?1 AND kind = 'revision'
                 ORDER BY seq DESC LIMIT 1",
                [&run.id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(revision) = revision else {
            return Ok(false);
        };
        let revision: serde_json::Value = serde_json::from_str(&revision)
            .map_err(|e| anyhow!("Run {}'s revision is unreadable: {e}", run.id))?;
        let turn = revision["turnId"].as_str().unwrap_or_default();
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM chat_turns WHERE id = ?1
                             AND state IN ('preparing', 'retrying', 'running'))
                    AND NOT EXISTS(SELECT 1 FROM runs WHERE experiment_id = ?2 AND id != ?3
                                     AND created_at >= ?4)",
            params![turn, run.experiment_id, run.id, run.created_at],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn active_chat_turn(&self, chat: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id FROM chat_turns WHERE session_id = ?1
                   AND state IN ('preparing', 'retrying', 'running')
                 ORDER BY created_at DESC LIMIT 1",
                [chat],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub(crate) fn run_stop(&self, run_id: &str) -> Result<Option<StopContext>> {
        let row = self
            .conn
            .query_row(
                "SELECT stop_context_json, cancel_accepted_at FROM runs WHERE id = ?1",
                [run_id],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<i64>>(1)?,
                    ))
                },
            )
            .optional()?;
        let Some((Some(text), at)) = row else {
            return Ok(None);
        };
        let mut stop: StopContext = serde_json::from_str(&text)
            .map_err(|e| anyhow!("Run {run_id}'s record of who stopped it is unreadable: {e}"))?;
        stop.at = at.with_context(|| format!("Run {run_id}'s stop has no acceptance time"))?;
        Ok(Some(stop))
    }

    pub fn subscribe_run(
        &self,
        run_id: &str,
        chat_session_id: &str,
        created_at: i64,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO run_subscriptions (run_id, chat_session_id, created_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(run_id, chat_session_id) DO NOTHING",
            params![run_id, chat_session_id, created_at],
        )?;
        Ok(())
    }

    pub fn run_subscribers(&self, run_id: &str) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT chat_session_id FROM runs WHERE id = ?1 AND chat_session_id IS NOT NULL
             UNION SELECT chat_session_id FROM run_subscriptions WHERE run_id = ?1
             ORDER BY chat_session_id",
        )?;
        let rows = stmt.query_map([run_id], |row| row.get(0))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn insert_run_notice(
        &self,
        run_id: &str,
        chat_session_id: &str,
        kind: &str,
        dedupe: &str,
        body: &str,
        created_at: i64,
    ) -> Result<bool> {
        Ok(self.conn.execute(
            "INSERT INTO run_notices (run_id, chat_session_id, kind, dedupe, body, created_at)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6 WHERE NOT EXISTS (
                SELECT 1 FROM run_notices WHERE run_id = ?1 AND chat_session_id = ?2 AND dedupe = 'chat-done'
             ) ON CONFLICT(run_id, chat_session_id, dedupe) DO NOTHING",
            params![run_id, chat_session_id, kind, dedupe, body, created_at],
        )? == 1)
    }

    pub(crate) fn dismiss_run_notices(&self, run_id: &str, chat: &str, now: i64) -> Result<()> {
        let tx = self.begin_immediate()?;
        tx.execute(
            "INSERT INTO run_notices (run_id, chat_session_id, kind, dedupe, body, created_at, delivered_at)
             VALUES (?1, ?2, 'chat-done', 'chat-done', '', ?3, ?3)
             ON CONFLICT(run_id, chat_session_id, dedupe) DO NOTHING",
            params![run_id, chat, now],
        )?;
        tx.execute(
            "DELETE FROM run_notices WHERE run_id = ?1 AND chat_session_id = ?2
             AND delivered_at IS NULL AND client_turn_id IS NULL",
            params![run_id, chat],
        )?;
        tx.execute(
            "UPDATE run_notices SET retired_at = ?3, next_delivery_at = NULL, delivery_error = NULL
             WHERE run_id = ?1 AND chat_session_id = ?2
             AND delivered_at IS NULL AND retired_at IS NULL",
            params![run_id, chat, now],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn result_read_by_agent(&self, run_id: &str, chat: &str, now: i64) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE run_notices SET delivered_at = ?3, next_delivery_at = NULL
             WHERE run_id = ?1 AND chat_session_id = ?2 AND kind = ?4 AND delivered_at IS NULL
               AND client_turn_id IS NULL AND retired_at IS NULL
               AND EXISTS (SELECT 1 FROM runs WHERE id = ?1
                           AND status IN ('done', 'failed', 'cancelled', 'lost'))",
            params![run_id, chat, now, TERMINAL],
        )? > 0)
    }

    pub(crate) fn queue_cancel_settled_notice(
        &self,
        run_id: &str,
        chat: &str,
        now: i64,
    ) -> Result<bool> {
        let notified: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM run_notices WHERE run_id = ?1 AND chat_session_id = ?2
             AND kind = ?3)",
            params![run_id, chat, TERMINAL],
            |row| row.get(0),
        )?;
        if !notified {
            return Ok(false);
        }
        let run = self
            .get_run(run_id)?
            .ok_or_else(|| anyhow!("Run {run_id} not found"))?;
        let view = crate::plane::Run::from_store(self, &run)?;
        let status = view.display_status();
        let detail = if view.cancel_unconfirmed.is_some() {
            run.result_markdown.as_deref().unwrap_or_default()
        } else {
            "All remaining processes have stopped."
        };
        self.insert_run_notice(
            run_id,
            chat,
            ATTENTION,
            "cancel-stopped",
            &format!("[orx] Run `{run_id}`: {status}. {detail}"),
            now,
        )
    }

    pub fn pending_run_notice_sessions(&self) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT chat_session_id FROM pending_chat_run_outbox
             WHERE next_delivery_at IS NULL OR next_delivery_at <= ?1 ORDER BY chat_session_id",
        )?;
        let rows = stmt.query_map([now_ms()], |row| row.get(0))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn record_run_notice_failure(
        &self,
        chat: &str,
        client_turn_id: &str,
        reason: &str,
        permanent: bool,
        now: i64,
    ) -> Result<Option<i64>> {
        let tx = self.begin_immediate()?;
        let table = NoticeOutbox::for_turn(client_turn_id).table();
        let prior: Option<(i64, Option<i64>)> = tx
            .query_row(
                &format!(
                    "SELECT delivery_failures, first_failure_at FROM {table}
             WHERE chat_session_id = ?1 AND client_turn_id = ?2
             AND delivered_at IS NULL AND retired_at IS NULL LIMIT 1"
                ),
                params![chat, client_turn_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((failures, first)) = prior else {
            tx.commit()?;
            return Ok(None);
        };
        let first = first.unwrap_or(now);
        let deadline = first.saturating_add(RUN_NOTICE_RETRY_WINDOW_MS);
        let retired = (permanent || now >= deadline).then_some(now);
        let delay_minutes = match failures {
            0 => 1,
            1 => 5,
            2 => 15,
            _ => 60,
        };
        let next = retired
            .is_none()
            .then(|| now.saturating_add(delay_minutes * 60 * 1000).min(deadline));
        let reason = if !permanent && now >= deadline {
            format!("Retry window expired after 24 hours: {reason}")
        } else {
            reason.to_string()
        };
        tx.execute(
            &format!("UPDATE {table} SET delivery_failures = ?3, first_failure_at = ?4,
             next_delivery_at = ?5, delivery_error = ?6, retired_at = ?7
             WHERE chat_session_id = ?1 AND client_turn_id = ?2 AND delivered_at IS NULL AND retired_at IS NULL"),
            params![chat, client_turn_id, failures + 1, first, next, reason, retired],
        )?;
        tx.commit()?;
        Ok(Some(failures + 1))
    }

    pub(crate) fn run_notice_error(&self, run_id: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT delivery_error FROM (
                     SELECT delivery_error, retired_at, id FROM run_notices WHERE run_id = ?1
                     UNION ALL
                     SELECT delivery_error, retired_at, id FROM flag_wakes WHERE run_id = ?1
                 ) WHERE retired_at IS NOT NULL AND delivery_error IS NOT NULL
                 ORDER BY retired_at DESC, id DESC LIMIT 1",
                [run_id],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn expire_run_notice_batches(&self, now: i64) -> Result<()> {
        for outbox in [NoticeOutbox::Run, NoticeOutbox::Flag] {
            let table = outbox.table();
            self.conn.execute(
                &format!(
                    "UPDATE {table} SET retired_at = ?1, next_delivery_at = NULL,
             delivery_error = 'Retry window expired after 24 hours: ' || delivery_error
             WHERE delivered_at IS NULL AND retired_at IS NULL
             AND first_failure_at <= ?1 - ?2"
                ),
                params![now, RUN_NOTICE_RETRY_WINDOW_MS],
            )?;
        }
        Ok(())
    }

    pub fn run_notice_batch(&self, chat_session_id: &str) -> Result<Vec<RunNotice>> {
        self.run_notice_batch_at(chat_session_id, now_ms())
    }

    pub fn run_notice_batch_at(&self, chat_session_id: &str, now: i64) -> Result<Vec<RunNotice>> {
        let tx = self.begin_immediate()?;
        self.expire_run_notice_batches(now)?;
        self.retire_unadmitted_flag_wakes(now)?;
        let next: Option<(bool, Option<String>)> = tx
            .query_row(
                "SELECT is_flag, client_turn_id FROM (
                     SELECT is_flag, client_turn_id, created_at, id,
                            ROW_NUMBER() OVER (
                                PARTITION BY is_flag ORDER BY client_turn_id IS NULL, id
                            ) AS oldest
                     FROM pending_chat_run_outbox
                     WHERE chat_session_id = ?1 AND (next_delivery_at IS NULL OR next_delivery_at <= ?2)
                 ) WHERE oldest = 1
                 ORDER BY client_turn_id IS NULL, created_at, id, is_flag LIMIT 1",
                params![chat_session_id, now],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((is_flag, assigned)) = next else {
            tx.commit()?;
            return Ok(Vec::new());
        };
        let outbox = if is_flag {
            NoticeOutbox::Flag
        } else {
            NoticeOutbox::Run
        };
        let table = outbox.table();
        let client_turn_id = match assigned {
            Some(id) => id,
            None => {
                let id = format!("{}{}", outbox.turn_prefix(), uuid::Uuid::new_v4());
                tx.execute(
                    &format!(
                        "UPDATE {table} SET client_turn_id = ?2 WHERE id IN (
                         SELECT id FROM pending_chat_run_outbox WHERE chat_session_id = ?1
                           AND is_flag = ?3 AND client_turn_id IS NULL
                     )"
                    ),
                    params![chat_session_id, id, is_flag],
                )?;
                id
            }
        };
        let notices = {
            let mut stmt = tx.prepare(match outbox {
                NoticeOutbox::Run => "SELECT id, run_id, chat_session_id, kind, dedupe, body, created_at, client_turn_id
                     FROM run_notices WHERE chat_session_id = ?1 AND client_turn_id = ?2 AND delivered_at IS NULL ORDER BY id",
                NoticeOutbox::Flag => "SELECT id, run_id, chat_session_id, NULL, dedupe, body, created_at, client_turn_id
                     FROM flag_wakes WHERE chat_session_id = ?1 AND client_turn_id = ?2
                     AND delivered_at IS NULL AND retired_at IS NULL ORDER BY id",
            })?;
            let rows = stmt.query_map(params![chat_session_id, client_turn_id], |row| {
                Ok(RunNotice {
                    id: row.get(0)?,
                    run_id: row.get(1)?,
                    chat_session_id: row.get(2)?,
                    kind: if is_flag {
                        WATCH_FLAG.to_owned()
                    } else {
                        row.get(3)?
                    },
                    dedupe: row.get(4)?,
                    body: row.get(5)?,
                    created_at: row.get(6)?,
                    client_turn_id: row.get(7)?,
                })
            })?;
            rows.collect::<std::result::Result<Vec<_>, _>>()?
        };
        let mut uncovered = Vec::with_capacity(notices.len());
        for notice in notices {
            if let Some(cause) = notice.incomplete_signal_cause() {
                if self.acknowledge_covered_signal_notice(&notice, cause)? {
                    continue;
                }
            }
            uncovered.push(notice);
        }
        tx.commit()?;
        Ok(uncovered)
    }

    pub fn mark_run_notice_batch_delivered(
        &self,
        chat_session_id: &str,
        client_turn_id: &str,
        delivered_at: i64,
    ) -> Result<()> {
        let table = NoticeOutbox::for_turn(client_turn_id).table();
        self.conn.execute(
            &format!(
                "UPDATE {table} SET delivered_at = ?3, next_delivery_at = NULL
             WHERE chat_session_id = ?1 AND client_turn_id = ?2 AND delivered_at IS NULL"
            ),
            params![chat_session_id, client_turn_id, delivered_at],
        )?;
        Ok(())
    }

    fn acknowledge_covered_signal_notice(&self, notice: &RunNotice, cause: &str) -> Result<bool> {
        let details = RunNotice::terminal_signal_details(&notice.run_id, cause);
        Ok(self.conn.execute(
            "UPDATE run_notices AS pending SET delivered_at = ?2, next_delivery_at = NULL
             WHERE pending.id = ?1 AND pending.delivered_at IS NULL
               AND NOT EXISTS (
                   SELECT 1 FROM chat_turns t WHERE t.session_id = pending.chat_session_id
                     AND t.client_turn_id = pending.client_turn_id
               )
               AND EXISTS (
                   SELECT 1 FROM run_notices n JOIN chat_turns t
                     ON t.session_id = n.chat_session_id AND t.client_turn_id = n.client_turn_id
                   WHERE n.run_id = pending.run_id AND n.chat_session_id = pending.chat_session_id
                     AND n.dedupe = 'terminal' AND t.delivery_state = 'accepted'
                     AND instr(t.prepared_input, ?3) > 0
               )",
            params![
                notice.id,
                now_ms(),
                format!("{SIGNAL_AVAILABILITY_PREFIX}{details}"),
            ],
        )? == 1)
    }

    pub fn migrate_run_wakeups(&self) -> Result<()> {
        let needed: bool = self.conn.query_row(
            "SELECT user_version != 2 OR EXISTS (
                SELECT 1 FROM chat_run_wakeups WHERE engine_migrated = 0
             ) FROM pragma_user_version",
            [],
            |row| row.get(0),
        )?;
        if !needed {
            return Ok(());
        }

        let tx = self.begin_immediate()?;
        let wakeups = {
            let mut stmt = tx.prepare(
                "SELECT run_id, chat_session_id, state, requested_at, delivered_at, monitoring_alerted
                 FROM chat_run_wakeups WHERE engine_migrated = 0 ORDER BY run_id, chat_session_id",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, Option<i64>>(4)?,
                    row.get::<_, bool>(5)?,
                ))
            })?;
            rows.collect::<std::result::Result<Vec<_>, _>>()?
        };
        for (run_id, chat, state, requested_at, delivered_at, alerted) in wakeups {
            let Some(run) = self.get_run(&run_id)? else {
                continue;
            };
            if matches!(state.as_str(), "pending" | "claimed") {
                if !is_terminal_status(&run.status) {
                    self.subscribe_run(&run_id, &chat, requested_at)?;
                } else if matches!(run.status.as_str(), "done" | "failed" | "lost") {
                    let body = self.terminal_notice_body(&run)?;
                    self.insert_run_notice(
                        &run_id,
                        &chat,
                        TERMINAL,
                        TERMINAL,
                        &body,
                        requested_at,
                    )?;
                }
            } else if state == "delivered" {
                self.insert_run_notice(&run_id, &chat, TERMINAL, TERMINAL, "", requested_at)?;
                tx.execute(
                    "UPDATE run_notices SET delivered_at = ?4 WHERE run_id = ?1 AND chat_session_id = ?2 AND dedupe = ?3",
                    params![run_id, chat, TERMINAL, delivered_at.unwrap_or(requested_at)],
                )?;
            }
            if alerted {
                let dedupe = self.outage_dedupe(&run_id, &chat, ATTENTION)?;
                self.insert_run_notice(&run_id, &chat, ATTENTION, &dedupe, "", requested_at)?;
                tx.execute(
                    "UPDATE run_notices SET delivered_at = ?4 WHERE run_id = ?1 AND chat_session_id = ?2 AND dedupe = ?3",
                    params![run_id, chat, dedupe, delivered_at.unwrap_or(requested_at)],
                )?;
            }
            tx.execute(
                "UPDATE chat_run_wakeups SET engine_migrated = 1
                 WHERE run_id = ?1 AND chat_session_id = ?2",
                params![run_id, chat],
            )?;
        }
        tx.pragma_update(None, "user_version", 2)?;
        tx.commit()?;
        Ok(())
    }

    pub fn outage_dedupe(&self, run_id: &str, chat: &str, kind: &str) -> Result<String> {
        let generation: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM run_notices WHERE run_id = ?1 AND chat_session_id = ?2 AND kind = ?3",
            params![run_id, chat, RECOVERED], |row| row.get(0),
        )?;
        Ok(format!("{kind}:{generation}"))
    }

    pub fn recent_log(&self, run_id: &str, bytes: u64) -> Result<String> {
        use std::io::{Read, Seek, SeekFrom};

        let mut read = Vec::new();
        let ranges = crate::commands::up::api_v2::kept_ranges(&self.data_dir, run_id)?;
        let tail = self.run_artifact_path(TAIL_LOG, run_id);
        let current = if let Some(range) = ranges.iter().max_by_key(|range| range.offset) {
            let file = std::fs::File::open(&range.file)?;
            Ok((file, range.file.clone(), range.len))
        } else if tail.exists() {
            let file = std::fs::File::open(&tail)?;
            let size = file.metadata()?.len();
            Ok((file, tail, size))
        } else {
            crate::jobs::ssh::service::logs::open_current(
                self.run_artifact_path(("run-logs", ".log"), run_id),
            )
        };
        match current {
            Ok((mut file, _, size)) => {
                let start = size.saturating_sub(bytes);
                file.seek(SeekFrom::Start(start))?;
                read.resize(usize::try_from(size - start)?, 0);
                file.read_exact(&mut read)?;
            }
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) => {}
            Err(error) => return Err(error),
        }
        let first_character = read
            .iter()
            .position(|byte| byte & 0xc0 != 0x80)
            .unwrap_or(read.len());
        Ok(String::from_utf8_lossy(&read[first_character..]).into_owned())
    }

    pub fn terminal_notice_body(&self, run: &StoredRun) -> Result<String> {
        self.render_terminal_notice(run, self.terminal_evidence(run)?)
    }

    pub(crate) fn terminal_evidence(&self, run: &StoredRun) -> Result<TerminalEvidence> {
        let log = self.recent_log(&run.id, TERMINAL_LOG_SCAN)?;
        let records = log
            .lines()
            .filter(|line| line.trim_start().starts_with("::orx::"))
            .count();
        let lines: Vec<&str> = log
            .lines()
            .filter(|line| !line.trim_start().starts_with("::orx::"))
            .collect();
        let lines = &lines[lines.len().saturating_sub(TERMINAL_LOG_LINES)..];
        let mut tail = lines.join("\n");
        let mut start = tail
            .len()
            .saturating_sub(usize::try_from(TERMINAL_LOG_BYTES)?);
        while !tail.is_char_boundary(start) {
            start += 1;
        }
        tail.drain(..start);
        if records > 0 {
            tail.push_str(&format!(
                "\n({records} `::orx::` records left out. `orx logs {}` shows the log path and a tail preview.)",
                run.id
            ));
        }
        let mut signals = String::new();
        match crate::engine::monitor::offline(self, run, now_ms()) {
            Ok(monitor) => {
                let view = &monitor["view"];
                let names: std::collections::BTreeSet<_> = view["headline"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .chain(
                        view["blocks"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .flat_map(|block| {
                                block["chart"].as_array().into_iter().flatten().chain(
                                    block["series"]
                                        .as_array()
                                        .into_iter()
                                        .flatten()
                                        .filter_map(|series| series.get("y")),
                                )
                            }),
                    )
                    .filter_map(serde_json::Value::as_str)
                    .collect();
                if !names.is_empty() {
                    signals.push_str("Last headline/chart values:\n");
                }
                for name in names {
                    let latest = monitor["latest"].get(name);
                    let point = monitor["series"][name]
                        .as_array()
                        .and_then(|points| points.last())
                        .and_then(|point| {
                            let value = if point[1].is_null() {
                                latest?
                                    .as_str()
                                    .filter(|value| {
                                        matches!(*value, "NaN" | "Infinity" | "-Infinity")
                                    })?
                                    .to_owned()
                            } else {
                                point[1].to_string()
                            };
                            Some((&point[0], value))
                        });
                    if let Some((at, value)) = point {
                        let axis = monitor["x"]["name"].as_str().unwrap_or("step");
                        signals.push_str(&format!("{name} = {value} at {axis} {at}\n"));
                    } else if let Some(value) = latest {
                        signals.push_str(&format!("{name} = {value} (step unavailable)\n"));
                    } else if let Some(value) = monitor["rows"]
                        .as_object()
                        .into_iter()
                        .flat_map(|tables| tables.values())
                        .find_map(|rows| {
                            rows.as_array()?.iter().rev().find_map(|row| row.get(name))
                        })
                    {
                        signals.push_str(&format!("{name} = {value} (step unavailable)\n"));
                    } else {
                        signals.push_str(&format!("{name}: no value reported\n"));
                    }
                }
            }
            Err(error) => signals.push_str(&format!(
                "Headline/chart values could not be read: {error:#}\n"
            )),
        }
        Ok(TerminalEvidence {
            tail,
            last_error: last_error(&log).map(str::to_owned),
            signals,
        })
    }

    pub(crate) fn render_terminal_notice(
        &self,
        run: &StoredRun,
        evidence: TerminalEvidence,
    ) -> Result<String> {
        let code = run
            .exit_code
            .map(|code| code.to_string())
            .unwrap_or_else(|| "unavailable".into());
        let view = crate::plane::Run::new(self, run)?;
        let duration = match (view.never_started(), run.ended_at) {
            (true, _) => "none, the run never started".into(),
            (false, Some(_)) => {
                format!("{} ms", crate::local::run_duration_ms(run, view.started_at))
            }
            (false, None) => "unavailable".into(),
        };
        let cancel_reason = run
            .cancel_reason
            .as_deref()
            .filter(|text| run.status == "cancelled" && !text.trim().is_empty());
        let result = run
            .result_markdown
            .as_deref()
            .filter(|text| !text.trim().is_empty())
            .map(|text| {
                if run.status == "failed" {
                    crate::plane::reason_words(text)
                } else {
                    text.to_owned()
                }
            });
        let reason = match (cancel_reason, result) {
            (Some(cancel), Some(result)) => Some(format!("{cancel} {result}")),
            (None, None) if run.status == "failed" => evidence
                .last_error
                .map(|line| format!("Last error in the log: `{line}`")),
            (cancel, result) => cancel.map(str::to_owned).or(result),
        }
        .map_or_else(String::new, |reason| format!("Reason: {reason}\n"));
        let mut facts = String::new();
        if run.status == "cancelled" {
            let actor = match self.run_stop(&run.id) {
                Ok(Some(stop)) => match stop.by {
                    StopBy::User => "the user".into(),
                    StopBy::Agent => "the agent".into(),
                    StopBy::Rule => format!(
                        "rule {}",
                        stop.rule
                            .as_ref()
                            .and_then(|rule| rule["name"].as_str())
                            .unwrap_or("(unnamed)")
                    ),
                },
                Ok(None) => "unknown (no stop attribution was recorded)".into(),
                Err(error) => format!("unknown ({error:#})"),
            };
            facts.push_str(&format!("Stopped by: {actor}.\n"));
        }
        facts.push_str(&evidence.signals);
        let status = view.display_status();
        Ok(format!(
            "[orx] Run `{}` finished with status **{}**.\nExit code: {code}\nDuration: {duration}\n{reason}{facts}\nRecent log:\n{tail}",
            run.id, status,
            tail = evidence.tail,
        ))
    }
}

pub fn last_error(log: &str) -> Option<&str> {
    let lines: Vec<&str> = log
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.trim_start().starts_with("::orx::"))
        .collect();
    let traceback = lines
        .iter()
        .rposition(|line| line.starts_with("Traceback (most recent call last)"));
    if let Some(at) = traceback {
        let exception = lines[at + 1..]
            .iter()
            .find(|line| !line.is_empty() && !line.starts_with(char::is_whitespace));
        if exception.is_some() {
            return exception.copied();
        }
    }
    const NAMES: [&str; 6] = [
        "error",
        "exception",
        "fatal",
        "panicked",
        "killed",
        "segmentation fault",
    ];
    lines.iter().rev().copied().find(|line| {
        let lower = line.to_lowercase();
        NAMES.iter().any(|name| lower.contains(name))
    })
}

const SELECT_RUN: &str = "SELECT id, experiment_id, project_id, status, backend_json, command,
                                 created_at, updated_at, ended_at, exit_code,
                                 commit_sha, result_markdown, cancel_requested,
                                 chat_session_id, cancel_reason FROM runs";

const UNSETTLED_RUN: &str = "(status NOT IN ('done', 'failed', 'cancelled', 'lost')
     OR cancel_unconfirmed IS NOT NULL
     OR CASE WHEN json_valid(contact) THEN json_extract(contact, '$.type') END = 'stopping')";

const OPEN_FLAG: &str = "(f.kind = 'flag' AND r.cancel_requested = 0
     AND NOT EXISTS (SELECT 1 FROM run_monitor_events c WHERE c.run_id = r.id AND c.kind = 'choice'
                     AND json_extract(c.body_json, '$.flagId') = json_extract(f.body_json, '$.id')
                     AND json_extract(c.body_json, '$.c') IN ('keep', 'stop')))";

/// Finds open cards through `idx_chat_messages_prompts` first, so the branch walk runs only for a
/// chat that has one; the `instr` must match the index's condition for the index to apply.
const AWAITING_INPUT_SQL: &str = "WITH RECURSIVE open_cards(id) AS (
        SELECT m.id FROM chat_messages m, json_each(m.parts_json) p
        WHERE m.session_id = ?1 AND instr(m.parts_json, '\"prompt\"') > 0
          AND json_extract(p.value, '$.type') = 'prompt'
          AND COALESCE(json_extract(p.value, '$.prompt.resolved'), 0) = 0
          AND CASE WHEN json_extract(p.value, '$.prompt.nativeId') IS NOT NULL
            THEN ?2
            ELSE json_extract(p.value, '$.prompt.kind') = 'question'
          END
     ),
     active(id, parent_id) AS (
        SELECT m.id, m.parent_id FROM chat_messages m
        JOIN chat_sessions s ON s.active_leaf_id = m.id AND s.id = m.session_id
        WHERE s.id = ?1 AND EXISTS (SELECT 1 FROM open_cards)
        UNION ALL
        SELECT m.id, m.parent_id FROM chat_messages m
        JOIN active a ON a.parent_id = m.id WHERE m.session_id = ?1
     )
     SELECT EXISTS (SELECT 1 FROM active WHERE id IN open_cards)";

fn shown_runs_sql() -> String {
    format!(
        "WITH notices(chat, run, delivered_at, client_turn_id) AS (
             SELECT chat_session_id, run_id, delivered_at, client_turn_id FROM run_notices
             WHERE kind = 'terminal' AND delivered_at IS NULL
             UNION ALL
             SELECT n.chat_session_id, n.run_id, n.delivered_at, n.client_turn_id FROM chat_sessions c
             CROSS JOIN run_notices n ON n.chat_session_id = c.id AND n.kind = 'terminal'
             WHERE n.delivered_at >= COALESCE((SELECT MAX(reply.updated_at) FROM chat_turns reply
                                               WHERE reply.session_id = c.id AND reply.state = 'completed'), -1)
         ), candidates(chat, run) AS (
             SELECT chat_session_id, id FROM runs
             WHERE chat_session_id IS NOT NULL AND {UNSETTLED_RUN}
             UNION SELECT s.chat_session_id, s.run_id FROM run_subscriptions s
                   WHERE s.run_id IN (SELECT id FROM runs WHERE {UNSETTLED_RUN})
             UNION SELECT r.chat_session_id, r.id FROM run_monitor_events f
                   JOIN runs r ON r.id = f.run_id
                   WHERE r.chat_session_id IS NOT NULL AND {OPEN_FLAG}
             UNION SELECT s.chat_session_id, s.run_id FROM run_monitor_events f
                   JOIN runs r ON r.id = f.run_id
                   JOIN run_subscriptions s ON s.run_id = r.id WHERE {OPEN_FLAG}
             UNION SELECT chat, run FROM notices n
                   WHERE NOT EXISTS (
                       SELECT 1 FROM chat_turns own
                       WHERE own.session_id = n.chat AND own.client_turn_id = n.client_turn_id
                         AND own.state = 'completed')
                     AND NOT EXISTS (
                       SELECT 1 FROM chat_turns reply
                       WHERE reply.session_id = n.chat AND reply.state = 'completed'
                         AND reply.updated_at > CASE WHEN n.delivered_at IS NOT NULL
                             THEN COALESCE((SELECT t.created_at FROM chat_turns t
                                            WHERE t.session_id = n.chat AND t.client_turn_id = n.client_turn_id),
                                           n.delivered_at)
                             ELSE (SELECT recovery.created_at FROM chat_turns t
                                   JOIN chat_turns recovery ON recovery.id = t.recovered_by_turn_id
                                   WHERE t.session_id = n.chat AND t.client_turn_id = n.client_turn_id)
                             END)
         ), shown(chat, run) AS (
             SELECT a.chat, r.id FROM candidates a
             JOIN runs r ON r.id = a.run
             WHERE {UNSETTLED_RUN} OR {kept_in_a}
         ), together(chat, run) AS (
             SELECT chat, run FROM shown
             UNION
             SELECT s.chat, r.id FROM shown s
             JOIN runs o ON o.id = s.run AND o.chat_session_id = s.chat
             JOIN runs r ON r.chat_session_id = s.chat AND r.id != o.id
                         AND r.created_at >= {launched_o}
                         AND r.created_at < COALESCE(
                             (SELECT MIN(t.created_at) FROM chat_turns t
                              WHERE t.session_id = s.chat AND t.created_at > o.created_at),
                             9223372036854775807)
             WHERE {kept_in_s}
         )
         SELECT a.chat, COALESCE(e.title, e.slug), COALESCE(e.slug, r.experiment_id),
                (SELECT COUNT(*) FROM runs o WHERE o.experiment_id = r.experiment_id
                    AND (o.created_at, o.id) <= (r.created_at, r.id)),
                (SELECT COUNT(*) FROM runs o WHERE o.experiment_id = r.experiment_id),
                r.id, r.experiment_id, r.project_id, r.status, r.backend_json, r.command,
                r.created_at, r.updated_at, r.ended_at, r.exit_code, r.commit_sha,
                CASE WHEN r.status IN ('failed', 'lost') THEN r.result_markdown END,
                r.cancel_requested, r.chat_session_id, r.cancel_reason
         FROM together a
         JOIN runs r ON r.id = a.run
         LEFT JOIN local_experiments e ON e.id = r.experiment_id
         ORDER BY a.chat, r.id",
        kept_in_a = kept("r", "a.chat"),
        kept_in_s = kept("r", "s.chat"),
        launched_o = launched_in("s.chat", "o"),
    )
}

fn followed(run: &str, chat: &str) -> String {
    format!(
        "({run}.chat_session_id = {chat}
          OR EXISTS (SELECT 1 FROM run_subscriptions sub
                     WHERE sub.run_id = {run}.id AND sub.chat_session_id = {chat}))"
    )
}

fn kept(run: &str, chat: &str) -> String {
    format!(
        "({followed}
          AND NOT EXISTS (SELECT 1 FROM run_dismissals d
                          WHERE d.run_id = {run}.id AND d.chat_session_id = {chat})
          AND NOT EXISTS (SELECT 1 FROM runs newer
                          WHERE newer.experiment_id = {run}.experiment_id
                            AND (newer.created_at, newer.id) > ({run}.created_at, {run}.id)
                            AND {newer_followed}))",
        followed = followed(run, chat),
        newer_followed = followed("newer", chat),
    )
}

fn launched_in(chat: &str, run: &str) -> String {
    format!(
        "(SELECT MAX(t.created_at) FROM chat_turns t
          WHERE t.session_id = {chat} AND t.created_at <= {run}.created_at)"
    )
}

const PROJECT_COLS: &str = "id, name, slug, github_owner, github_repo, github_sync_enabled, \
                            baseline_branch, repo_path, run_command, paper_id, created_at, updated_at, icon_json, \
                            proposal_id";

fn project_found(id: &str, changed: usize) -> Result<()> {
    if changed == 0 {
        return Err(anyhow!("Project {id} was not found."));
    }
    Ok(())
}

fn insert_local_project(conn: &rusqlite::Connection, p: &LocalProject) -> Result<()> {
    conn.execute(
        &format!("INSERT INTO local_projects ({PROJECT_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)"),
        params![
            p.id, p.name, p.slug, p.github_owner, p.github_repo,
            p.github_sync_enabled, p.baseline_branch, p.repo_path, p.run_command, p.paper_id,
            p.created_at, p.updated_at, p.icon.as_ref().map(std::string::ToString::to_string), p.proposal,
        ],
    )?;
    Ok(())
}

const EXPERIMENT_COLS: &str = "id, project_id, parent_experiment_id, slug, branch_name, \
                               title, description, run_command, agent_status, created_at, \
                               updated_at, chat_session_id, archived";

fn row_to_run(row: &rusqlite::Row<'_>) -> std::result::Result<StoredRun, rusqlite::Error> {
    row_to_run_at(row, 0)
}

fn row_to_run_at(
    row: &rusqlite::Row<'_>,
    first: usize,
) -> std::result::Result<StoredRun, rusqlite::Error> {
    Ok(StoredRun {
        id: row.get(first)?,
        experiment_id: row.get(first + 1)?,
        project_id: row.get(first + 2)?,
        status: row.get(first + 3)?,
        backend_json: row.get(first + 4)?,
        command: row.get(first + 5)?,
        created_at: row.get(first + 6)?,
        updated_at: row.get(first + 7)?,
        ended_at: row.get(first + 8)?,
        exit_code: row.get(first + 9)?,
        commit_sha: row.get(first + 10)?,
        result_markdown: row.get(first + 11)?,
        cancel_requested: row.get(first + 12)?,
        chat_session_id: row.get(first + 13)?,
        cancel_reason: row.get(first + 14)?,
    })
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn signal_generation_run_id(name: &str) -> Option<&str> {
    let (run, suffix) = name.split_once('.')?;
    let generation = suffix
        .strip_prefix("tmp-")
        .or_else(|| suffix.strip_prefix("config.tmp-"))
        .or_else(|| suffix.strip_prefix("corrupt-")?.strip_suffix(".json"))?;
    uuid::Uuid::parse_str(generation).ok()?;
    Some(run)
}

fn log_generation_run_id(name: &str) -> Option<&str> {
    let (run, generation) = name.strip_suffix(".log")?.split_once('.')?;
    uuid::Uuid::parse_str(generation).ok()?;
    Some(run)
}

fn artifact_entries(path: &Path) -> Result<Vec<std::fs::DirEntry>> {
    match std::fs::read_dir(path) {
        Ok(entries) => Ok(entries.collect::<std::io::Result<Vec<_>>>()?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error.into()),
    }
}

fn remove_run_artifact(path: &Path) -> Result<()> {
    let result = match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(error) => Err(error),
    };
    match result {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(anyhow!(
            "Could not remove run artifact {}: {error}",
            path.display()
        )),
    }
}

fn real_path_under<'a>(
    root: &Path,
    parts: impl IntoIterator<Item = &'a str>,
) -> Result<Option<PathBuf>> {
    let mut path = root.to_path_buf();
    for part in parts {
        path.push(part);
        match std::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_dir() => {}
            Ok(_) => return Ok(None),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        }
    }
    Ok(Some(path))
}
