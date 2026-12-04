mod acp;
mod costs;
mod env;
mod flags;
mod import;
mod leases;
mod open;
mod rows;
mod report;
pub(crate) mod schema;
pub(crate) use rows::{jsonb, jsonb_opt, json_text};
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
pub(crate) use import::LEGACY_RUN_LOST;
pub(crate) use leases::CHAT_TURN_LEASE_TTL;
pub(crate) use open::{is_db_locked, BUSY_TIMEOUT, LEGACY_STORE_FILE, STORE_FILE};
pub use open::{Store, Transaction};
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

use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Jsonb, Nullable, Text};
use rows::{ChatSessionRow, ExperimentRow, NewProject, RunRow};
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
        self.client_turn_id.starts_with(FLAG_WAKE_TURN)
    }
}

const RUN_NOTICE_TURN: &str = "run-notice:";
const FLAG_WAKE_TURN: &str = "flag-wake:";

const PENDING_NOTICE: &str = "n.delivered_at IS NULL AND n.retired_at IS NULL
    AND (n.kind != 'flag_wake' OR (
        n.dedupe NOT GLOB 'resume:*'
        AND (n.client_turn_id IS NULL OR n.client_turn_id GLOB 'flag-wake:*')
        AND (EXISTS (
            SELECT 1 FROM chat_turns t WHERE t.session_id = n.chat_session_id
              AND t.client_turn_id = n.client_turn_id
        ) OR NOT EXISTS (
            SELECT 1 FROM run_notices p
            WHERE p.run_id = n.run_id AND p.chat_session_id = n.chat_session_id
              AND p.kind = 'terminal' AND p.delivered_at IS NULL AND p.retired_at IS NULL
        ))
    ))";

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

#[derive(Debug, Clone, PartialEq, Eq, QueryableByName)]
pub struct ChatSubscription {
    #[diesel(sql_type = Text)]
    pub subscriber_session_id: String,
    #[diesel(sql_type = Text)]
    pub target_session_id: String,
    #[diesel(sql_type = Bool)]
    pub paused: bool,
    #[diesel(sql_type = Nullable<Text>)]
    pub told_prompt_id: Option<String>,
    #[diesel(sql_type = Bool)]
    pub outstanding: bool,
}

#[derive(Debug, Clone, Copy)]
pub enum ToldEvent<'a> {
    Turn(&'a str),
    Prompt(&'a str),
}

#[derive(Debug, Clone, QueryableByName)]
pub struct ReadyChatSubscription {
    #[diesel(sql_type = Text)]
    pub subscriber_session_id: String,
    #[diesel(sql_type = Text)]
    pub target_session_id: String,
    #[diesel(sql_type = Text)]
    pub turn_id: String,
    #[diesel(sql_type = Text)]
    pub turn_state: String,
    #[diesel(sql_type = Text)]
    pub assistant_message_id: String,
    #[diesel(sql_type = BigInt)]
    subscribed_at: i64,
    #[diesel(sql_type = Nullable<Text>)]
    told_turn_id: Option<String>,
}

const LATEST_SUBSCRIBED_TURNS: &str = "subscribed AS (
    SELECT s.subscriber_session_id, s.target_session_id, s.paused, s.told_turn_id,
           s.told_prompt_id, s.created_at,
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

const RECOVERY_ACTION_SQL: &str =
    "CASE WHEN delivery_state IN ('not_sent', 'rejected') THEN 'retry' ELSE 'continue' END";

pub(crate) const QUIT_ERROR_KIND: &str = "server_quit";

const RESTART_RETRY_SQL: &str =
    "delivery_state IN ('not_sent', 'rejected') AND restart_retried = 0";

const UNFINISHED_TURN_STATES: [&str; 3] = ["preparing", "retrying", "running"];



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

const LOCAL_RUNS: &str = "CASE WHEN json_valid(backend_json, 9) THEN
    json_extract(backend_json, '$.kind') IN ('local_job', 'tinker_job')
    OR json_extract(backend_json, '$.handle.type') IN ('Local', 'Tinker') END";
const REMOTE_RUNS: &str = "CASE WHEN json_valid(backend_json, 9) THEN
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
        "NOT EXISTS (SELECT 1 FROM run_jobs WHERE run_id = {run_id}
                     AND kind IN ('log', 'signal') AND done = 0)"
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
    conn: &mut SqliteConnection,
    column: &'static str,
    value: &str,
    deleted: bool,
) -> Result<()> {
    let settled = remote_collections_settled("runs.id");
    diesel::sql_query(format!(
        "INSERT INTO remote_cleanups (run_id, backend_json, deleted, next_attempt_at)
         SELECT id, CASE WHEN json_extract(launch_spec, '$.options.container') IS NULL
             THEN backend_json ELSE jsonb_set(backend_json, '$.sshContainer',
               json(json_extract(launch_spec, '$.options.container'))) END, ?2, ?3
         FROM runs WHERE {column} = ?1 AND {REMOTE_RUNS} AND (?2 OR {settled})
         ON CONFLICT(run_id) DO UPDATE SET backend_json = excluded.backend_json,
           deleted = MAX(deleted, excluded.deleted), attempts = 0,
           next_attempt_at = excluded.next_attempt_at"
    ))
    .bind::<Text, _>(value)
    .bind::<Bool, _>(deleted)
    .bind::<BigInt, _>(now_ms())
    .execute(conn)?;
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

impl Store {
    pub fn ui_state(&self) -> Result<StoredUiState> {
        use schema::ui_state;

        #[derive(Queryable, Selectable)]
        #[diesel(table_name = ui_state, check_for_backend(diesel::sqlite::Sqlite))]
        struct UiStateRow {
            onboarding_completed: bool,
            tour_completed: bool,
            preferred_harness: Option<String>,
            preferred_model: Option<String>,
            preferred_service_tier: Option<String>,
            preferred_permission_mode: Option<String>,
            preferred_reasoning_level: Option<String>,
            preferred_profile: Option<String>,
            workspace_state_json: Option<serde_json::Value>,
            nested_delegation: bool,
            opencode_free_models: bool,
            opencode_review_model: Option<String>,
            favorite_models: Option<serde_json::Value>,
            hidden_models: Option<serde_json::Value>,
            hidden_agents: Option<serde_json::Value>,
            model_section_order: Option<serde_json::Value>,
            collapsed_model_sections: Option<serde_json::Value>,
            model_sightings: Option<serde_json::Value>,
            run_banner: String,
            run_watching: bool,
            seen_nudges: Option<serde_json::Value>,
            created_at: Option<i64>,
            status_for_new_chats: bool,
            machine_icon: Option<serde_json::Value>,
            machine_names: Option<serde_json::Value>,
        }

        let row = ui_state::table
            .find(1)
            .select(UiStateRow::as_select())
            .first(&mut *self.conn())?;
        let list = |json: Option<serde_json::Value>| -> Vec<String> {
            json.and_then(|json| serde_json::from_value(json).ok())
                .unwrap_or_default()
        };
        Ok(StoredUiState {
            onboarding_completed: row.onboarding_completed,
            tour_completed: row.tour_completed,
            preferred_agent: row.preferred_harness.map(|harness| StoredAgentSelection {
                profile: row.preferred_profile,
                harness,
                model: row.preferred_model,
                service_tier: row.preferred_service_tier,
                permission_mode: row.preferred_permission_mode,
                reasoning_level: row.preferred_reasoning_level,
            }),
            workspace: row
                .workspace_state_json
                .and_then(|json| GlobalWorkspaceState::from_stored(&json.to_string())),
            nested_delegation: row.nested_delegation,
            opencode_free_models: row.opencode_free_models,
            opencode_review_model: row.opencode_review_model,
            favorite_models: list(row.favorite_models),
            hidden_models: list(row.hidden_models),
            hidden_agents: list(row.hidden_agents),
            model_section_order: list(row.model_section_order),
            collapsed_model_sections: list(row.collapsed_model_sections),
            model_sightings: row.model_sightings,
            run_banner: RunBannerLevel::parse(&row.run_banner).unwrap_or(RunBannerLevel::Strip),
            run_watching: row.run_watching,
            seen_nudges: list(row.seen_nudges),
            created_at: row.created_at,
            status_for_new_chats: row.status_for_new_chats,
            machine_icon: row.machine_icon,
            machine_names: row
                .machine_names
                .and_then(|json| serde_json::from_value(json).ok())
                .unwrap_or_default(),
        })
    }

    pub fn dismiss_announcement(&self, id: &str) -> Result<()> {
        use schema::dismissed_announcements;
        diesel::insert_or_ignore_into(dismissed_announcements::table)
            .values(dismissed_announcements::id.eq(id))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn announcement_dismissed(&self, id: &str) -> Result<bool> {
        use schema::dismissed_announcements;
        Ok(diesel::select(diesel::dsl::exists(
            dismissed_announcements::table.find(id),
        ))
        .get_result(&mut *self.conn())?)
    }

    pub fn set_run_banner(&self, level: RunBannerLevel) -> Result<()> {
        use schema::ui_state;
        diesel::update(ui_state::table.find(1))
            .set(ui_state::run_banner.eq(level.as_str()))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn set_run_watching(&self, on: bool) -> Result<()> {
        use schema::ui_state;
        diesel::update(ui_state::table.find(1))
            .set(ui_state::run_watching.eq(on))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn set_machine_icon(&self, icon: Option<&serde_json::Value>) -> Result<()> {
        use schema::ui_state;
        diesel::update(ui_state::table.find(1))
            .set(ui_state::machine_icon.eq(icon))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn set_status_for_new_chats(&self, on: bool) -> Result<()> {
        use schema::ui_state;
        diesel::update(ui_state::table.find(1))
            .set(ui_state::status_for_new_chats.eq(on))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn set_onboarding_completed(&self, completed: bool) -> Result<()> {
        use schema::ui_state;
        diesel::update(ui_state::table.find(1))
            .set(ui_state::onboarding_completed.eq(completed))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn set_global_workspace_state(&self, workspace: &GlobalWorkspaceState) -> Result<()> {
        use schema::ui_state;
        workspace.validate()?;
        diesel::update(ui_state::table.find(1))
            .set(ui_state::workspace_state_json.eq(serde_json::to_value(workspace)?))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn project_workspace_state(&self, id: &str) -> Result<Option<WorkspaceState>> {
        use schema::local_projects;
        let json: Option<serde_json::Value> = local_projects::table
            .find(id)
            .select(local_projects::workspace_state_json)
            .first(&mut *self.conn())?;
        Ok(json.and_then(|json| WorkspaceState::from_stored(&json.to_string())))
    }

    pub fn set_project_workspace_state(
        &self,
        id: &str,
        workspace: &WorkspaceState,
    ) -> Result<bool> {
        use schema::local_projects;
        workspace.validate()?;
        Ok(diesel::update(local_projects::table.find(id))
            .set(local_projects::workspace_state_json.eq(serde_json::to_value(workspace)?))
            .execute(&mut *self.conn())?
            > 0)
    }

    pub fn chat_lit_sources(&self, id: &str) -> Result<Option<Vec<String>>> {
        use schema::chat_sessions;
        let json: Option<serde_json::Value> = chat_sessions::table
            .find(id)
            .select(chat_sessions::lit_sources_json)
            .first(&mut *self.conn())
            .optional()?
            .flatten();
        json.map(|json| {
            serde_json::from_value(json).with_context(|| {
                format!("The literature sources saved for chat {id} are unreadable.")
            })
        })
        .transpose()
    }

    pub fn set_chat_lit_sources(&self, id: &str, disabled: Option<&[String]>) -> Result<bool> {
        use schema::chat_sessions;
        let json = disabled.map(serde_json::to_value).transpose()?;
        Ok(diesel::update(chat_sessions::table.find(id))
            .set(chat_sessions::lit_sources_json.eq(json))
            .execute(&mut *self.conn())?
            > 0)
    }

    pub fn project_settings(&self, id: &str) -> Result<ProjectSettings> {
        use schema::local_projects;
        let json: Option<serde_json::Value> = local_projects::table
            .find(id)
            .select(local_projects::settings_json)
            .first(&mut *self.conn())
            .optional()?
            .flatten();
        json.map_or(Ok(ProjectSettings::default()), |json| {
            serde_json::from_value(json)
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
        diesel::update(schema::local_projects::table.find(id))
            .set(schema::local_projects::settings_json.eq(serde_json::to_value(&settings)?))
            .execute(&mut *self.conn())?;
        tx.commit()?;
        Ok(settings)
    }

    pub fn set_tour_completed(&self, completed: bool) -> Result<()> {
        use schema::ui_state;
        diesel::update(ui_state::table.find(1))
            .set(ui_state::tour_completed.eq(completed))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn set_nested_delegation(&self, allowed: bool) -> Result<()> {
        use schema::ui_state;
        diesel::update(ui_state::table.find(1))
            .set(ui_state::nested_delegation.eq(allowed))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn set_ui_json(&self, column: &'static str, value: &impl Serialize) -> Result<()> {
        diesel::sql_query(format!("UPDATE ui_state SET {column} = ?1 WHERE id = 1"))
            .bind::<Jsonb, _>(serde_json::to_value(value)?)
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn set_opencode_review_model(&self, model: Option<&str>) -> Result<()> {
        use schema::ui_state;
        diesel::update(ui_state::table.find(1))
            .set(ui_state::opencode_review_model.eq(model))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn set_opencode_free_models(&self, offered: bool) -> Result<()> {
        use schema::ui_state;
        diesel::update(ui_state::table.find(1))
            .set(ui_state::opencode_free_models.eq(offered))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn set_preferred_agent(&self, selection: &StoredAgentSelection) -> Result<()> {
        use schema::ui_state;
        diesel::update(ui_state::table.find(1))
            .set((
                ui_state::preferred_harness.eq(&selection.harness),
                ui_state::preferred_model.eq(&selection.model),
                ui_state::preferred_service_tier.eq(&selection.service_tier),
                ui_state::preferred_permission_mode.eq(&selection.permission_mode),
                ui_state::preferred_reasoning_level.eq(&selection.reasoning_level),
                ui_state::preferred_profile.eq(&selection.profile),
            ))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn upsert_run(&self, run: &StoredRun) -> Result<()> {
        let status = RunStatus::parse(&run.status)
            .ok_or_else(|| anyhow!("Unknown run status: {}", run.status))?;
        let tx = self.begin()?;
        diesel::insert_into(schema::runs::table)
            .values(NewRun::from_stored(run)?)
            .on_conflict(schema::runs::id)
            .do_update()
            .set((
                schema::runs::backend_json.eq(diesel::upsert::excluded(schema::runs::backend_json)),
                schema::runs::commit_sha.eq(diesel::upsert::excluded(schema::runs::commit_sha)),
            ))
            .execute(&mut *self.conn())?;
        if self.update_status(&run.id, status, run.ended_at, run.exit_code)? {
            diesel::update(schema::runs::table.find(&run.id))
                .set((
                    schema::runs::result_markdown.eq(&run.result_markdown),
                    schema::runs::updated_at.eq(run.updated_at),
                ))
                .execute(&mut *self.conn())?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn update_status(
        &self,
        run_id: &str,
        status: RunStatus,
        ended_at: Option<i64>,
        exit_code: Option<i64>,
    ) -> Result<bool> {
        let tx = self.begin()?;
        let applied = diesel::sql_query(
            "UPDATE runs SET status = ?2, updated_at = ?3, ended_at = COALESCE(?4, ended_at),
                             exit_code = COALESCE(?5, exit_code)
             WHERE id = ?1 AND ((status = 'starting' AND ?6) OR (status = 'running' AND ?7))",
        )
        .bind::<Text, _>(run_id)
        .bind::<Text, _>(status.as_str())
        .bind::<BigInt, _>(now_ms())
        .bind::<Nullable<BigInt>, _>(ended_at)
        .bind::<Nullable<BigInt>, _>(exit_code)
        .bind::<Bool, _>(RunStatus::Starting.can_transition_to(status))
        .bind::<Bool, _>(RunStatus::Running.can_transition_to(status))
        .execute(&mut *self.conn())?;
        if applied == 1 && status.is_terminal() {
            self.stage_run_terminal(run_id, status)?;
        }
        tx.commit()?;
        Ok(applied == 1)
    }

    pub fn get_run(&self, run_id: &str) -> Result<Option<StoredRun>> {
        let run = schema::runs::table
            .find(run_id)
            .select(RunRow::as_select())
            .first(&mut *self.conn())
            .optional()?;
        Ok(run.map(StoredRun::from))
    }

    pub fn latest_chat_run(&self, session_id: &str) -> Result<Option<StoredRun>> {
        use schema::runs;
        let run = runs::table
            .filter(runs::chat_session_id.eq(session_id))
            .order((runs::created_at.desc(), runs::id.desc()))
            .select(RunRow::as_select())
            .first(&mut *self.conn())
            .optional()?;
        Ok(run.map(StoredRun::from))
    }

    pub fn list_runs(&self, limit: usize) -> Result<Vec<StoredRun>> {
        use schema::runs;
        let rows = runs::table
            .order(runs::created_at.desc())
            .limit(limit as i64)
            .select(RunRow::as_select())
            .load(&mut *self.conn())?;
        Ok(rows.into_iter().map(StoredRun::from).collect())
    }

    pub(crate) fn pending_work(&self, working: &[String]) -> Result<PendingWork> {
        #[derive(QueryableByName)]
        struct AgentRow {
            #[diesel(sql_type = Text)]
            project_id: String,
            #[diesel(sql_type = Nullable<Text>)]
            project: Option<String>,
            #[diesel(sql_type = Text)]
            session_id: String,
            #[diesel(sql_type = Nullable<Text>)]
            side_parent_id: Option<String>,
            #[diesel(sql_type = Text)]
            harness: String,
            #[diesel(sql_type = Nullable<Text>)]
            title: Option<String>,
        }

        #[derive(QueryableByName)]
        struct RunWorkRow {
            #[diesel(sql_type = Text)]
            status: String,
            #[diesel(sql_type = Text)]
            project_id: String,
            #[diesel(sql_type = Nullable<Text>)]
            project: Option<String>,
            #[diesel(sql_type = Text)]
            experiment_id: String,
            #[diesel(sql_type = Text)]
            run_id: String,
            #[diesel(sql_type = Nullable<Text>)]
            session_id: Option<String>,
            #[diesel(sql_type = Text)]
            name: String,
            #[diesel(sql_type = Nullable<Text>)]
            backend: Option<String>,
            #[diesel(sql_type = Bool)]
            engine_owned: bool,
            #[diesel(sql_type = Bool)]
            unreported: bool,
        }

        let agents = diesel::sql_query(
            "SELECT s.project_id, p.name AS project, s.id AS session_id,
                    s.side_parent_session_id AS side_parent_id, s.harness,
                    NULLIF(TRIM(s.title), '') AS title
             FROM chat_sessions s LEFT JOIN local_projects p ON p.id = s.project_id
             WHERE s.id IN (SELECT value FROM json_each(?1))
             ORDER BY s.updated_at DESC",
        )
        .bind::<Text, _>(serde_json::to_string(working)?)
        .load::<AgentRow>(&mut *self.conn())?
        .into_iter()
        .map(|row| PendingAgent {
            project_id: row.project_id,
            project: row.project,
            session_id: row.session_id,
            side_parent_id: row.side_parent_id,
            harness: row.harness,
            title: row.title,
            resumes_after_restart: false,
        })
        .collect();

        let rows = diesel::sql_query(
            "SELECT r.status, r.project_id, p.name AS project, r.experiment_id, r.id AS run_id,
                    COALESCE(r.chat_session_id, e.chat_session_id) AS session_id,
                    COALESCE(NULLIF(e.title, ''), e.slug, r.id) AS name,
                    COALESCE(json_extract(r.launch_spec, '$.kind'),
                             json_extract(r.backend_json, '$.handle.descriptor.kind'),
                             json_extract(r.backend_json, '$.kind')) AS backend,
                    r.launch_spec IS NOT NULL
                        AND json_extract(r.backend_json, '$.handle.type') IS NOT 'Legacy'
                        AS engine_owned,
                    EXISTS(SELECT 1 FROM run_notices n WHERE n.run_id = r.id
                           AND n.delivered_at IS NULL AND n.retired_at IS NULL) AS unreported
             FROM runs r
             LEFT JOIN local_experiments e ON e.id = r.experiment_id
             LEFT JOIN local_projects p ON p.id = r.project_id
             ORDER BY r.created_at",
        )
        .load::<RunWorkRow>(&mut *self.conn())?;
        let mut runs = Vec::new();
        for row in rows {
            let status = row.status;
            let backend = row.backend;
            let phase = crate::engine::Phase::parse(&status)
                .ok_or_else(|| anyhow!("Unknown run status: {status}"))?;
            let after_quit = match (phase.is_terminal(), backend.as_deref(), row.engine_owned) {
                (true, _, _) if row.unreported => AfterQuit::Reports,
                (true, _, _) => continue,
                (false, Some("local_job" | "tinker_job"), _)
                | (false, Some("vercel_job" | "openresearch_job"), true) => AfterQuit::NeedsApp,
                (false, _, _) => AfterQuit::Continues,
            };
            runs.push(PendingRun {
                project_id: row.project_id,
                project: row.project,
                experiment_id: row.experiment_id,
                run_id: row.run_id,
                session_id: row.session_id,
                name: row.name,
                backend,
                after_quit,
            });
        }
        Ok(PendingWork { agents, runs })
    }

    pub fn count_active_runs(&self) -> Result<usize> {
        use schema::runs;
        let active = runs::table
            .filter(runs::status.eq_any(["submitting", "starting", "running"]))
            .select(runs::id)
            .load::<String>(&mut *self.conn())?
            .into_iter()
            .collect::<std::collections::HashSet<_>>();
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
        use schema::runs;
        let rows = runs::table
            .filter(
                runs::status
                    .eq_any(["submitting", "starting", "running"])
                    .or(runs::contact.is_not_null()),
            )
            .select(RunRow::as_select())
            .load(&mut *self.conn())?;
        Ok(rows.into_iter().map(StoredRun::from).collect())
    }

    pub fn list_active_runs(&self) -> Result<Vec<StoredRun>> {
        use schema::runs;
        let rows = runs::table
            .filter(runs::status.eq_any(["starting", "running"]))
            .order(runs::created_at.desc())
            .select(RunRow::as_select())
            .load(&mut *self.conn())?;
        Ok(rows.into_iter().map(StoredRun::from).collect())
    }

    pub fn list_runs_by_project(&self, project_id: &str) -> Result<Vec<StoredRun>> {
        use schema::runs;
        let rows = runs::table
            .filter(runs::project_id.eq(project_id))
            .order(runs::created_at.desc())
            .select(RunRow::as_select())
            .load(&mut *self.conn())?;
        Ok(rows.into_iter().map(StoredRun::from).collect())
    }

    pub fn list_runs_by_experiment(&self, experiment_id: &str) -> Result<Vec<StoredRun>> {
        use schema::runs;
        let rows = runs::table
            .filter(runs::experiment_id.eq(experiment_id))
            .order(runs::created_at.desc())
            .select(RunRow::as_select())
            .load(&mut *self.conn())?;
        Ok(rows.into_iter().map(StoredRun::from).collect())
    }

    pub fn latest_run_for_experiment(&self, experiment_id: &str) -> Result<Option<StoredRun>> {
        use schema::runs;
        let run = runs::table
            .filter(runs::experiment_id.eq(experiment_id))
            .order(runs::created_at.desc())
            .select(RunRow::as_select())
            .first(&mut *self.conn())
            .optional()?;
        Ok(run.map(StoredRun::from))
    }

    pub fn chat_active_runs(&self) -> Result<Vec<(String, StoredRun)>> {
        #[derive(QueryableByName)]
        struct ChatRunRow {
            #[diesel(sql_type = Text)]
            chat: String,
            #[diesel(embed)]
            run: RunRow,
        }

        let rows = diesel::sql_query(
            "SELECT c.chat, r.* FROM (
                 SELECT chat_session_id AS chat, id AS run FROM runs
                 WHERE chat_session_id IS NOT NULL
                 UNION SELECT chat_session_id, run_id FROM chat_runs
                 WHERE subscribed_at IS NOT NULL
             ) c JOIN runs r ON r.id = c.run
             WHERE r.status IN ('submitting', 'starting', 'running')
             ORDER BY c.chat, r.id",
        )
        .load::<ChatRunRow>(&mut *self.conn())?;
        Ok(rows
            .into_iter()
            .map(|row| (row.chat, StoredRun::from(row.run)))
            .collect())
    }

    pub fn chat_shown_runs(&self) -> Result<Vec<StoredChatShownRun>> {
        #[derive(QueryableByName)]
        struct ShownRunRow {
            #[diesel(sql_type = Text)]
            chat: String,
            #[diesel(sql_type = Nullable<Text>)]
            experiment_name: Option<String>,
            #[diesel(sql_type = Text)]
            experiment_slug: String,
            #[diesel(sql_type = BigInt)]
            run_no: i64,
            #[diesel(sql_type = BigInt)]
            run_count: i64,
            #[diesel(embed)]
            run: RunRow,
        }

        let rows = diesel::sql_query(shown_runs_sql()).load::<ShownRunRow>(&mut *self.conn())?;
        Ok(rows
            .into_iter()
            .map(|row| StoredChatShownRun {
                session_id: row.chat,
                experiment_name: row.experiment_name,
                experiment_slug: row.experiment_slug,
                run_no: row.run_no,
                run_count: row.run_count,
                run: row.run.into(),
            })
            .collect())
    }

    pub fn dismiss_chat_run(&self, session_id: &str, run_id: &str) -> Result<RunDismissal> {
        use schema::chat_runs;
        #[derive(QueryableByName)]
        struct RunState {
            #[diesel(sql_type = Text)]
            status: String,
            #[diesel(sql_type = Nullable<Jsonb>)]
            contact: Option<serde_json::Value>,
            #[diesel(sql_type = Nullable<Jsonb>)]
            cancel_unconfirmed: Option<serde_json::Value>,
        }
        let tx = self.begin_immediate()?;
        let state = diesel::sql_query(
            "SELECT status, contact, cancel_unconfirmed FROM runs r WHERE id = ?2
             AND EXISTS (SELECT 1 FROM chat_sessions WHERE id = ?1)
             AND (chat_session_id = ?1 OR EXISTS (
                 SELECT 1 FROM chat_runs s WHERE s.run_id = r.id AND s.chat_session_id = ?1
                   AND s.subscribed_at IS NOT NULL))",
        )
        .bind::<Text, _>(session_id)
        .bind::<Text, _>(run_id)
        .get_result::<RunState>(&mut *self.conn())
        .optional()?;
        let Some(RunState {
            status,
            contact,
            cancel_unconfirmed,
        }) = state
        else {
            return Ok(RunDismissal::NotAssociated);
        };
        if !is_terminal_status(&status) {
            return Ok(RunDismissal::Refused(
                "This run is still active. Stop it before dismissing it.",
            ));
        }
        let Ok(contact) = contact
            .map(serde_json::from_value::<Contact>)
            .transpose()
        else {
            return Ok(RunDismissal::Refused(
                "This run's process state was written by a newer orx, so this one cannot tell whether its processes have stopped. Update orx before dismissing it.",
            ));
        };
        if matches!(contact, Some(Contact::Stopping { .. })) {
            return Ok(RunDismissal::Refused("This run has processes that are still stopping. Wait for them to stop before dismissing it."));
        }
        if cancel_unconfirmed.is_some() {
            return Ok(RunDismissal::Refused(
                "This run's stop is not confirmed. Check its processes before dismissing it.",
            ));
        }
        diesel::insert_into(chat_runs::table)
            .values((
                chat_runs::chat_session_id.eq(session_id),
                chat_runs::run_id.eq(run_id),
                chat_runs::dismissed.eq(true),
            ))
            .on_conflict((chat_runs::chat_session_id, chat_runs::run_id))
            .do_update()
            .set(chat_runs::dismissed.eq(true))
            .execute(&mut *self.conn())?;
        tx.commit()?;
        Ok(RunDismissal::Dismissed)
    }

    pub fn record_chat_delegate(
        &self,
        child: &str,
        parent: &str,
        may_delegate: bool,
    ) -> Result<()> {
        diesel::sql_query(
            "UPDATE chat_sessions SET delegate_parent_id = ?2, may_delegate = ?3, delegated_at = ?4
             WHERE id = ?1 AND delegate_parent_id IS NULL
               AND EXISTS (SELECT 1 FROM chat_sessions WHERE id = ?2)",
        )
        .bind::<Text, _>(child)
        .bind::<Text, _>(parent)
        .bind::<Bool, _>(may_delegate)
        .bind::<BigInt, _>(now_ms())
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn remove_chat_delegate(&self, id: &str) -> Result<bool> {
        use schema::chat_sessions;
        Ok(diesel::update(
            chat_sessions::table
                .filter(chat_sessions::id.eq(id))
                .filter(chat_sessions::delegate_parent_id.is_not_null()),
        )
        .set((
            chat_sessions::delegate_parent_id.eq(None::<String>),
            chat_sessions::may_delegate.eq(None::<bool>),
            chat_sessions::delegated_at.eq(None::<i64>),
        ))
        .execute(&mut *self.conn())?
            == 1)
    }

    pub fn chat_delegates_of(&self, parent: &str) -> Result<Vec<String>> {
        use schema::chat_sessions;
        Ok(chat_sessions::table
            .filter(chat_sessions::delegate_parent_id.eq(parent))
            .order((chat_sessions::delegated_at, chat_sessions::id))
            .select(chat_sessions::id)
            .load(&mut *self.conn())?)
    }

    pub fn delegation(&self, id: &str) -> Result<Delegation> {
        #[derive(QueryableByName)]
        struct Chain {
            #[diesel(sql_type = BigInt)]
            depth: i64,
            #[diesel(sql_type = Nullable<Text>)]
            parent: Option<String>,
            #[diesel(sql_type = Bool)]
            may_delegate: bool,
        }
        let chain = diesel::sql_query(
            "WITH RECURSIVE chain(id, depth) AS (
                 SELECT ?1, 0
                 UNION ALL
                 SELECT d.delegate_parent_id, chain.depth + 1 FROM chain
                 JOIN chat_sessions d ON d.id = chain.id AND d.delegate_parent_id IS NOT NULL
             )
             SELECT (SELECT MAX(depth) FROM chain) AS depth, d.delegate_parent_id AS parent,
                    CASE WHEN d.delegate_parent_id IS NULL THEN 1
                         ELSE COALESCE(d.may_delegate, 1) END AS may_delegate
             FROM (SELECT 1) LEFT JOIN chat_sessions d ON d.id = ?1",
        )
        .bind::<Text, _>(id)
        .get_result::<Chain>(&mut *self.conn())?;
        Ok(Delegation {
            depth: u32::try_from(chain.depth)?,
            parent: chain.parent,
            may_delegate: chain.may_delegate,
        })
    }

    pub fn subscribe_chat(
        &self,
        subscriber: &str,
        target: &str,
        told_turn_id: Option<&str>,
    ) -> Result<()> {
        diesel::sql_query(
            "INSERT INTO chat_subscriptions
             (subscriber_session_id, target_session_id, told_turn_id, created_at)
             SELECT ?1, ?2, ?3, ?4
             WHERE EXISTS (SELECT 1 FROM chat_sessions WHERE id = ?1)
               AND EXISTS (SELECT 1 FROM chat_sessions WHERE id = ?2)
             ON CONFLICT DO NOTHING",
        )
        .bind::<Text, _>(subscriber)
        .bind::<Text, _>(target)
        .bind::<Nullable<Text>, _>(told_turn_id)
        .bind::<BigInt, _>(now_ms())
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn pause_chat_subscription(&self, subscriber: &str, target: &str) -> Result<bool> {
        use schema::chat_subscriptions as s;
        Ok(diesel::update(s::table.find((subscriber, target)))
            .set(s::paused.eq(true))
            .execute(&mut *self.conn())?
            == 1)
    }

    pub fn unsubscribe_chat(&self, subscriber: &str, target: &str) -> Result<bool> {
        use schema::chat_subscriptions as s;
        Ok(
            diesel::delete(s::table.find((subscriber, target)).filter(s::paused.eq(false)))
                .execute(&mut *self.conn())?
                == 1,
        )
    }

    pub fn list_chat_subscriptions(
        &self,
        subscriber: Option<&str>,
    ) -> Result<Vec<ChatSubscription>> {
        Ok(diesel::sql_query(format!(
            "WITH {LATEST_SUBSCRIBED_TURNS}
             SELECT subscriber_session_id, target_session_id, paused, told_prompt_id,
                    pending AS outstanding
             FROM latest
             WHERE ?1 IS NULL OR subscriber_session_id = ?1
             ORDER BY created_at, target_session_id"
        ))
        .bind::<Nullable<Text>, _>(subscriber)
        .load(&mut *self.conn())?)
    }

    pub fn list_ready_chat_subscriptions(&self) -> Result<Vec<ReadyChatSubscription>> {
        let ready = diesel::sql_query(format!(
            "WITH {LATEST_SUBSCRIBED_TURNS}
             SELECT subscriber_session_id, target_session_id, turn_id, state AS turn_state,
                    assistant_message_id, created_at AS subscribed_at, told_turn_id
             FROM latest l
             WHERE l.idle AND l.paused = 0
               AND l.told_turn_id IS NOT l.turn_id
               AND NOT EXISTS (
                   SELECT 1 FROM latest own
                   JOIN chat_sessions d ON d.id = own.target_session_id
                       AND d.delegate_parent_id = own.subscriber_session_id
                   WHERE own.subscriber_session_id = l.target_session_id
                     AND own.pending
               )
             ORDER BY l.updated_at"
        ))
        .load::<ReadyChatSubscription>(&mut *self.conn())?;
        let mut unclaimed = Vec::with_capacity(ready.len());
        for subscription in ready {
            if !self.chat_subscription_claimed(
                &subscription.subscriber_session_id,
                &subscription.target_session_id,
            )? {
                unclaimed.push(subscription);
            }
        }
        Ok(unclaimed)
    }

    pub fn untold_chat_answers(&self, ready: &ReadyChatSubscription) -> Result<Vec<String>> {
        #[derive(QueryableByName)]
        struct Answer {
            #[diesel(sql_type = Text)]
            assistant_message_id: String,
        }
        let answers = diesel::sql_query(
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
        )
        .bind::<Text, _>(&ready.target_session_id)
        .bind::<Text, _>(&ready.turn_id)
        .bind::<BigInt, _>(ready.subscribed_at)
        .bind::<Nullable<Text>, _>(ready.told_turn_id.as_deref())
        .load::<Answer>(&mut *self.conn())?;
        Ok(answers
            .into_iter()
            .map(|answer| answer.assistant_message_id)
            .collect())
    }

    pub fn claim_chat_subscription(
        &self,
        subscriber: &str,
        target: &str,
        event: ToldEvent,
    ) -> Result<Option<String>> {
        #[derive(QueryableByName)]
        struct Untold {
            #[diesel(sql_type = Bool)]
            untold: bool,
        }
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
        let tx = self.begin_immediate()?;
        let untold = diesel::sql_query(format!(
            "SELECT EXISTS (
                 SELECT 1 FROM chat_subscriptions
                 WHERE subscriber_session_id = ?1 AND target_session_id = ?2
                   AND {told} IS NOT ?3 {newer}
             ) AS untold"
        ))
        .bind::<Text, _>(subscriber)
        .bind::<Text, _>(target)
        .bind::<Text, _>(id)
        .get_result::<Untold>(&mut *self.conn())?
        .untold;
        if !untold {
            return Ok(None);
        }
        let token = self.claim_chat_subscription_lease(subscriber, target)?;
        tx.commit()?;
        Ok(token)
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
        let tx = self.begin_immediate()?;
        let settled = diesel::sql_query(
            "UPDATE chat_subscriptions
             SET told_turn_id = COALESCE(?3, told_turn_id),
                 told_prompt_id = COALESCE(?4, told_prompt_id)
             WHERE subscriber_session_id = ?1 AND target_session_id = ?2",
        )
        .bind::<Text, _>(subscriber)
        .bind::<Text, _>(target)
        .bind::<Nullable<Text>, _>(turn)
        .bind::<Nullable<Text>, _>(prompt)
        .execute(&mut *self.conn())?;
        if !self.release_chat_subscription_lease(subscriber, target, token)? {
            return Ok(false);
        }
        tx.commit()?;
        Ok(settled == 1)
    }

    pub fn write_chat_turn_checkpoint(&self, checkpoint: TurnCheckpointWrite<'_>) -> Result<()> {
        write_turn_checkpoint(&mut self.conn(), checkpoint)
    }

    pub fn chat_turn_checkpoint(&self, turn_id: &str) -> Result<Option<StoredTurnCheckpoint>> {
        use schema::chat_turns;
        let checkpoint = chat_turns::table
            .find(turn_id)
            .select((
                chat_turns::checkpoint_keep_id,
                chat_turns::checkpoint_offset,
                chat_turns::checkpoint_state,
            ))
            .first::<(Option<String>, Option<i64>, Option<serde_json::Value>)>(&mut *self.conn())
            .optional()?;
        Ok(match checkpoint {
            Some((Some(keep_id), Some(offset), Some(state))) => Some(StoredTurnCheckpoint {
                keep_id,
                offset: offset as u64,
                state_json: state.to_string(),
            }),
            _ => None,
        })
    }

    pub fn request_cancel(&self, run_id: &str, reason: &str) -> Result<bool> {
        use schema::runs;
        let changed = diesel::update(
            runs::table
                .find(run_id)
                .filter(runs::cancel_requested.eq(false))
                .filter(runs::status.eq_any(["starting", "running"])),
        )
        .set((
            runs::cancel_requested.eq(true),
            runs::cancel_reason.eq(reason),
            runs::updated_at.eq(now_ms()),
        ))
        .execute(&mut *self.conn())?;
        Ok(changed == 1)
    }

    pub fn set_result_markdown(&self, run_id: &str, markdown: &str) -> Result<()> {
        use schema::runs;
        diesel::update(runs::table.find(run_id))
            .set((
                runs::result_markdown.eq(markdown),
                runs::updated_at.eq(now_ms()),
            ))
            .execute(&mut *self.conn())?;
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
        use schema::runs;
        diesel::update(runs::table.find(run_id))
            .set((
                runs::backend_json.eq(jsonb(backend_json)?),
                runs::updated_at.eq(now_ms()),
            ))
            .execute(&mut *self.conn())?;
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
        use schema::chat_sessions;
        let tx = self.begin()?;
        let inserted = diesel::insert_or_ignore_into(schema::local_projects::table)
            .values(NewProject::from(project))
            .execute(&mut *self.conn())?;
        if inserted == 0 {
            tx.commit()?;
            return Ok(false);
        }
        for experiment in experiments {
            diesel::insert_into(schema::local_experiments::table)
                .values(ExperimentRow::from(experiment))
                .execute(&mut *self.conn())?;
        }
        diesel::insert_into(schema::runs::table)
            .values(NewRun::from_stored(run)?)
            .execute(&mut *self.conn())?;
        for session in sessions {
            diesel::insert_into(chat_sessions::table)
                .values((
                    chat_sessions::id.eq(&session.id),
                    chat_sessions::project_id.eq(&session.project_id),
                    chat_sessions::harness.eq(&session.harness),
                    chat_sessions::native_session_id.eq(&session.native_session_id),
                    chat_sessions::title.eq(&session.title),
                    chat_sessions::title_source.eq(&session.title_source),
                    chat_sessions::model.eq(&session.model),
                    chat_sessions::service_tier.eq(&session.service_tier),
                    chat_sessions::permission_mode.eq(&session.permission_mode),
                    chat_sessions::plan_mode.eq(session.plan_mode),
                    chat_sessions::plan_reset_pending.eq(session.plan_reset_pending),
                    chat_sessions::reasoning_level.eq(&session.reasoning_level),
                    chat_sessions::archived.eq(session.archived),
                    chat_sessions::context_usage_json
                        .eq(jsonb_opt(session.context_usage_json.as_deref())?),
                    chat_sessions::bootstrap_context.eq(&session.bootstrap_context),
                    chat_sessions::active_leaf_id.eq(&session.active_leaf_id),
                    chat_sessions::created_at.eq(session.created_at),
                    chat_sessions::updated_at.eq(session.updated_at),
                    chat_sessions::side_parent_session_id.eq(&session.side_parent_session_id),
                    chat_sessions::side_parent_leaf_id.eq(&session.side_parent_leaf_id),
                    chat_sessions::profile_id.eq(&session.profile_id),
                ))
                .execute(&mut *self.conn())?;
            if let Some(state) = self.acp_launch_for_session(session)? {
                self.save_acp_session_state(&session.id, &state)?;
            }
        }
        for message in messages {
            diesel::sql_query(
                "INSERT INTO chat_messages (id, session_id, role, parts_json, created_at,
                                            parent_id, base_native_session_id,
                                            result_native_session_id, completed_at, native_harness)
                 VALUES (?1, ?2, ?3, jsonb(?4), ?5, ?6, ?7, ?8, ?9,
                         COALESCE(?10, (SELECT harness FROM chat_sessions WHERE id = ?2
                             AND (?7 IS NOT NULL OR ?8 IS NOT NULL))))",
            )
            .bind::<Text, _>(&message.id)
            .bind::<Text, _>(&message.session_id)
            .bind::<Text, _>(&message.role)
            .bind::<Text, _>(&message.parts_json)
            .bind::<BigInt, _>(message.created_at)
            .bind::<Nullable<Text>, _>(&message.parent_id)
            .bind::<Nullable<Text>, _>(&message.base_native_session_id)
            .bind::<Nullable<Text>, _>(&message.result_native_session_id)
            .bind::<Nullable<BigInt>, _>(message.completed_at)
            .bind::<Nullable<Text>, _>(&message.native_harness)
            .execute(&mut *self.conn())?;
        }
        tx.commit()?;
        Ok(true)
    }

    pub fn create_local_project(&self, p: &LocalProject) -> Result<()> {
        insert_local_project(&mut self.conn(), p)
    }

    pub fn get_local_project(&self, id: &str) -> Result<Option<LocalProject>> {
        use schema::local_projects;
        Ok(local_projects::table
            .find(id)
            .select(rows::ProjectRow::as_select())
            .first(&mut *self.conn())
            .optional()?
            .map(LocalProject::from))
    }

    #[allow(dead_code)]
    pub fn get_local_project_by_slug(&self, slug: &str) -> Result<Option<LocalProject>> {
        use schema::local_projects;
        Ok(local_projects::table
            .filter(local_projects::slug.eq(slug))
            .select(rows::ProjectRow::as_select())
            .first(&mut *self.conn())
            .optional()?
            .map(LocalProject::from))
    }

    pub fn list_local_projects(&self) -> Result<Vec<LocalProject>> {
        use schema::local_projects;
        Ok(local_projects::table
            .order(local_projects::updated_at.desc())
            .select(rows::ProjectRow::as_select())
            .load(&mut *self.conn())?
            .into_iter()
            .map(LocalProject::from)
            .collect())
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
        #[derive(QueryableByName)]
        struct PastNewest {
            #[diesel(sql_type = diesel::sql_types::Text)]
            id: String,
            #[diesel(sql_type = diesel::sql_types::Text)]
            status: String,
        }
        let runs = diesel::sql_query(runs_past_newest(LOCAL_RUNS))
            .load::<PastNewest>(&mut *self.conn())?;
        let mut remaining = runs.len();
        for PastNewest { id, status } in runs {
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
        let stored = schema::runs::table
            .select((schema::runs::id, schema::runs::backend_json))
            .load::<(String, serde_json::Value)>(&mut *self.conn())?;
        for (id, json) in stored {
            if deleting_runs.is_some_and(|ids| ids.contains(&id)) {
                deleted_runs.insert(id);
                continue;
            }
            retained_runs.insert(id);
            match crate::jobs::BackendDescriptor::parse(&json.to_string()) {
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
        let forgetting_kill = deleting
            && diesel::sql_query(format!(
                "SELECT EXISTS(SELECT 1 FROM runs WHERE id = ?1 AND contact IS NOT NULL AND {REMOTE_RUNS}) AS holds"
            ))
            .bind::<diesel::sql_types::Text, _>(id)
            .get_result::<Holds>(&mut *self.conn())?
            .holds;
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
        let children: i64 = schema::local_experiments::table
            .filter(schema::local_experiments::parent_experiment_id.eq(id))
            .count()
            .get_result(&mut *self.conn())?;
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
        queue_remote_cleanups(&mut self.conn(), "experiment_id", id, true)?;
        diesel::delete(schema::runs::table.filter(schema::runs::experiment_id.eq(id)))
            .execute(&mut *self.conn())?;
        diesel::delete(schema::local_experiments::table.find(id)).execute(&mut *self.conn())?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn queue_signal_collection(&self, run_id: &str) -> Result<()> {
        diesel::sql_query(
            "INSERT INTO run_jobs (run_id, kind) SELECT id, 'signal' FROM runs WHERE id = ?1
             ON CONFLICT(run_id, kind) DO NOTHING",
        )
        .bind::<diesel::sql_types::Text, _>(run_id)
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub(crate) fn finish_signal_collection(&self, run_id: &str) -> Result<()> {
        diesel::sql_query(
            "INSERT INTO run_jobs (run_id, kind, done) SELECT id, 'signal', 1 FROM runs WHERE id = ?1
             ON CONFLICT(run_id, kind) DO UPDATE SET done = 1",
        )
        .bind::<diesel::sql_types::Text, _>(run_id)
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub(crate) fn signal_collection_pending(&self, run_id: &str) -> Result<bool> {
        Ok(self.signal_collection_retry_at(run_id)?.is_some())
    }

    pub(crate) fn run_monitor_json(&self, experiment: &str) -> Result<Option<String>> {
        use schema::local_experiments;
        Ok(local_experiments::table
            .find(experiment)
            .select(local_experiments::run_monitor_json)
            .first::<Option<serde_json::Value>>(&mut *self.conn())
            .optional()?
            .flatten()
            .map(|json| json.to_string()))
    }

    pub(crate) fn run_patterns(&self, run: &str) -> Result<orx_signals::Config> {
        use schema::{local_experiments, runs};
        let settings = runs::table
            .left_join(local_experiments::table.on(local_experiments::id.eq(runs::experiment_id)))
            .filter(runs::id.eq(run))
            .select((
                runs::experiment_id,
                local_experiments::run_monitor_json.nullable(),
            ))
            .first::<(String, Option<serde_json::Value>)>(&mut *self.conn())
            .optional()?;
        match settings {
            Some((experiment, raw)) => crate::engine::view::stored_patterns(
                &experiment,
                raw.map(|json| json.to_string()).as_deref(),
            ),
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
        diesel::sql_query(
            "UPDATE local_experiments SET run_monitor_json = jsonb(?2), updated_at = MAX(updated_at + 1, ?3) WHERE id = ?1",
        )
        .bind::<diesel::sql_types::Text, _>(experiment)
        .bind::<diesel::sql_types::Text, _>(&next)
        .bind::<diesel::sql_types::BigInt, _>(now_ms())
        .execute(&mut *self.conn())?;
        let desired = crate::engine::view::stored_patterns(experiment, Some(&next))?;
        if !crate::engine::view::stored_patterns(experiment, current.as_deref())
            .is_ok_and(|old| old == desired)
        {
            diesel::sql_query(
                "INSERT INTO run_jobs (run_id, kind, done, refold)
                 SELECT id, 'signal', 1, 1 FROM runs WHERE experiment_id = ?1
                   AND status IN ('done', 'failed', 'cancelled', 'lost')
                   AND json_type(backend_json, '$.jobId') = 'text'
                 ON CONFLICT(run_id, kind) DO UPDATE SET refold = 1, attempts = 0, next_attempt_at = 0",
            )
            .bind::<diesel::sql_types::Text, _>(experiment)
            .execute(&mut *self.conn())?;
        }
        tx.commit()?;
        Ok(Some(next))
    }

    pub(crate) fn signal_refold_ready(&self, run: &str) -> Result<bool> {
        Ok(diesel::sql_query(
            "SELECT EXISTS(SELECT 1 FROM run_jobs WHERE run_id = ?1 AND kind = 'signal' AND refold = 1)
             AND NOT EXISTS(SELECT 1 FROM run_jobs
                 WHERE run_id = ?1 AND kind = 'log' AND done = 0 AND next_attempt_at <= ?2) AS holds",
        )
        .bind::<diesel::sql_types::Text, _>(run)
        .bind::<diesel::sql_types::BigInt, _>(now_ms())
        .get_result::<Holds>(&mut *self.conn())?
        .holds)
    }

    pub(crate) fn finish_signal_refold(
        &self,
        run: &str,
        config: &orx_signals::Config,
    ) -> Result<()> {
        use schema::run_jobs;
        let tx = self.begin_immediate()?;
        if self.run_patterns(run)? == *config {
            diesel::update(
                run_jobs::table
                    .filter(run_jobs::run_id.eq(run))
                    .filter(run_jobs::kind.eq("signal")),
            )
            .set(run_jobs::refold.eq(false))
            .execute(&mut *self.conn())?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn run_monitor_state(&self, run_id: &str) -> Result<Option<serde_json::Value>> {
        use schema::runs;
        Ok(runs::table
            .find(run_id)
            .select(runs::monitor_state)
            .first::<Option<serde_json::Value>>(&mut *self.conn())
            .optional()?
            .flatten())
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
        diesel::update(schema::runs::table.find(run_id))
            .set(schema::runs::monitor_state.eq(serde_json::Value::Object(state)))
            .execute(&mut *self.conn())?;
        tx.commit()?;
        Ok(true)
    }

    pub(crate) fn signal_collection_retry_at(&self, run_id: &str) -> Result<Option<i64>> {
        use schema::run_jobs;
        Ok(run_jobs::table
            .filter(run_jobs::run_id.eq(run_id))
            .filter(run_jobs::kind.eq("signal"))
            .filter(run_jobs::done.eq(false).or(run_jobs::refold.eq(true)))
            .select(run_jobs::next_attempt_at)
            .first(&mut *self.conn())
            .optional()?)
    }

    pub(crate) fn pending_signal_collections(
        &self,
        due: bool,
        limit: usize,
    ) -> Result<Vec<String>> {
        Ok(diesel::sql_query(
            "SELECT s.run_id FROM run_jobs s
             WHERE s.kind = 'signal' AND (s.done = 0 OR s.refold = 1)
               AND (?1 = 0 OR (s.next_attempt_at <= ?2 AND (s.refold = 1 OR NOT EXISTS (
                 SELECT 1 FROM run_jobs l WHERE l.run_id = s.run_id AND l.kind = 'log'
                 AND l.done = 0 AND l.collected = 0
             ))))
             ORDER BY s.next_attempt_at LIMIT ?3",
        )
        .bind::<diesel::sql_types::Bool, _>(due)
        .bind::<diesel::sql_types::BigInt, _>(now_ms())
        .bind::<diesel::sql_types::BigInt, _>(limit as i64)
        .load::<JobRun>(&mut *self.conn())?
        .into_iter()
        .map(|job| job.run_id)
        .collect())
    }

    pub(crate) fn retry_signal_collections_now(&self, run_id: Option<&str>) -> Result<()> {
        diesel::sql_query(
            "UPDATE run_jobs SET next_attempt_at = 0
             WHERE kind = 'signal' AND (done = 0 OR refold = 1) AND (?1 IS NULL OR run_id = ?1)",
        )
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(run_id)
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub(crate) fn defer_signal_collection(&self, run_id: &str) -> Result<bool> {
        let deferred = diesel::sql_query(
            "UPDATE run_jobs SET attempts = attempts + 1,
             next_attempt_at = ?2 + MIN(?3 * (1 << MIN(attempts, 10)), ?4)
             WHERE run_id = ?1 AND kind = 'signal' RETURNING attempts",
        )
        .bind::<diesel::sql_types::Text, _>(run_id)
        .bind::<diesel::sql_types::BigInt, _>(now_ms())
        .bind::<diesel::sql_types::BigInt, _>(LOG_COLLECTION_RETRY_MS)
        .bind::<diesel::sql_types::BigInt, _>(LOG_COLLECTION_MAX_RETRY_MS)
        .get_result::<JobAttempts>(&mut *self.conn())?;
        Ok(deferred.attempts >= i64::from(LOG_COLLECTION_FAILED_AFTER))
    }

    pub(crate) fn queue_log_collection(&self, run_id: &str) -> Result<()> {
        let tx = self.begin_immediate()?;
        let queued = diesel::sql_query(
            "INSERT INTO run_jobs (run_id, kind, next_attempt_at)
             SELECT id, 'log', ?2 FROM runs WHERE id = ?1
             ON CONFLICT(run_id, kind) DO NOTHING",
        )
        .bind::<diesel::sql_types::Text, _>(run_id)
        .bind::<diesel::sql_types::BigInt, _>(now_ms())
        .execute(&mut *self.conn())?;
        if queued > 0 {
            diesel::sql_query(format!(
                "INSERT INTO run_jobs (run_id, kind)
                 SELECT id, 'signal' FROM runs WHERE id = ?1 AND {REMOTE_RUNS}
                 ON CONFLICT(run_id, kind) DO NOTHING"
            ))
            .bind::<diesel::sql_types::Text, _>(run_id)
            .execute(&mut *self.conn())?;
        }
        tx.commit()
    }

    pub(crate) fn log_output_collected(&self, run_id: &str) -> Result<bool> {
        use schema::run_jobs;
        Ok(run_jobs::table
            .find((run_id, "log"))
            .select(run_jobs::collected)
            .first(&mut *self.conn())
            .optional()?
            .unwrap_or(false))
    }

    pub(crate) fn checkpoint_log_collection(&self, run_id: &str) -> Result<()> {
        use schema::run_jobs;
        diesel::update(run_jobs::table.find((run_id, "log")))
            .set(run_jobs::collected.eq(true))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub(crate) fn finish_log_collection(&self, run_id: &str) -> Result<()> {
        diesel::sql_query(
            "INSERT INTO run_jobs (run_id, kind, done, collected) SELECT id, 'log', 1, 1 FROM runs WHERE id = ?1
             ON CONFLICT(run_id, kind) DO UPDATE SET done = 1, collected = 1, last_error = NULL",
        )
        .bind::<diesel::sql_types::Text, _>(run_id)
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub(crate) fn log_collection_pending(&self, run_id: &str) -> Result<bool> {
        Ok(self.log_collection(run_id)?.is_some())
    }

    pub(crate) fn log_collection(&self, run_id: &str) -> Result<Option<(bool, Option<String>)>> {
        use schema::run_jobs;
        Ok(run_jobs::table
            .find((run_id, "log"))
            .filter(run_jobs::done.eq(false))
            .select((run_jobs::attempts, run_jobs::last_error))
            .first::<(i64, Option<String>)>(&mut *self.conn())
            .optional()?
            .map(|(attempts, error)| {
                (attempts >= i64::from(LOG_COLLECTION_FAILED_AFTER), error)
            }))
    }

    pub(crate) fn due_log_collections(&self, limit: usize) -> Result<Vec<String>> {
        use schema::run_jobs;
        Ok(run_jobs::table
            .filter(run_jobs::kind.eq("log"))
            .filter(run_jobs::done.eq(false))
            .filter(run_jobs::next_attempt_at.le(now_ms()))
            .order(run_jobs::next_attempt_at)
            .limit(limit as i64)
            .select(run_jobs::run_id)
            .load(&mut *self.conn())?)
    }

    pub(crate) fn pending_log_collections(&self) -> Result<Vec<String>> {
        use schema::run_jobs;
        Ok(run_jobs::table
            .filter(run_jobs::kind.eq("log"))
            .filter(run_jobs::done.eq(false))
            .select(run_jobs::run_id)
            .load(&mut *self.conn())?)
    }

    pub(crate) fn retry_log_collections_now(&self, run_id: Option<&str>) -> Result<()> {
        diesel::sql_query(
            "UPDATE run_jobs SET next_attempt_at = 0
             WHERE kind = 'log' AND done = 0 AND (?1 IS NULL OR run_id = ?1)",
        )
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(run_id)
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub(crate) fn defer_log_collection(&self, run_id: &str, error: &str) -> Result<bool> {
        let deferred = diesel::sql_query(
            "UPDATE run_jobs SET attempts = attempts + 1, last_error = ?2,
               next_attempt_at = ?3 + MIN(?4 * (1 << MIN(attempts, 10)), ?5)
             WHERE run_id = ?1 AND kind = 'log' RETURNING attempts",
        )
        .bind::<diesel::sql_types::Text, _>(run_id)
        .bind::<diesel::sql_types::Text, _>(error)
        .bind::<diesel::sql_types::BigInt, _>(now_ms())
        .bind::<diesel::sql_types::BigInt, _>(LOG_COLLECTION_RETRY_MS)
        .bind::<diesel::sql_types::BigInt, _>(LOG_COLLECTION_MAX_RETRY_MS)
        .get_result::<JobAttempts>(&mut *self.conn())?;
        Ok(deferred.attempts == i64::from(LOG_COLLECTION_FAILED_AFTER))
    }

    pub(crate) fn queue_finished_remote_cleanup(&self, run_id: &str) -> Result<()> {
        queue_remote_cleanups(&mut self.conn(), "id", run_id, false)
    }

    pub(crate) fn due_remote_cleanups(&self, limit: usize) -> Result<Vec<RemoteCleanup>> {
        #[derive(QueryableByName)]
        struct Due {
            #[diesel(sql_type = diesel::sql_types::Text)]
            run_id: String,
            #[diesel(sql_type = diesel::sql_types::Jsonb)]
            backend_json: serde_json::Value,
            #[diesel(sql_type = diesel::sql_types::Bool)]
            deleted: bool,
        }
        Ok(diesel::sql_query(format!(
            "SELECT run_id, backend_json, deleted FROM remote_cleanups
             WHERE next_attempt_at <= ?1 AND {}
             ORDER BY next_attempt_at LIMIT ?2",
            remote_cleanup_eligibility()
        ))
        .bind::<diesel::sql_types::BigInt, _>(now_ms())
        .bind::<diesel::sql_types::BigInt, _>(limit as i64)
        .load::<Due>(&mut *self.conn())?
        .into_iter()
        .map(|due| RemoteCleanup {
            run_id: due.run_id,
            backend_json: due.backend_json.to_string(),
            deleted: due.deleted,
        })
        .collect())
    }

    pub(crate) fn remote_cleanup_eligible(&self, run_id: &str, deleted: bool) -> Result<bool> {
        Ok(diesel::sql_query(format!(
            "SELECT EXISTS(SELECT 1 FROM remote_cleanups WHERE run_id = ?1 AND deleted = ?2 AND {}) AS holds",
            remote_cleanup_eligibility()
        ))
        .bind::<diesel::sql_types::Text, _>(run_id)
        .bind::<diesel::sql_types::Bool, _>(deleted)
        .get_result::<Holds>(&mut *self.conn())?
        .holds)
    }

    pub(crate) fn finish_remote_cleanup(&self, run_id: &str, deleted: bool) -> Result<()> {
        use schema::remote_cleanups;
        diesel::delete(
            remote_cleanups::table
                .filter(remote_cleanups::run_id.eq(run_id))
                .filter(remote_cleanups::deleted.eq(deleted)),
        )
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub(crate) fn defer_remote_cleanup(
        &self,
        run_id: &str,
        deleted: bool,
        error: &str,
    ) -> Result<()> {
        diesel::sql_query(
            "UPDATE remote_cleanups SET attempts = attempts + 1, last_error = ?3,
               next_attempt_at = ?4 + MIN(?5 * (1 << MIN(attempts, 10)), ?6)
             WHERE run_id = ?1 AND deleted = ?2",
        )
        .bind::<diesel::sql_types::Text, _>(run_id)
        .bind::<diesel::sql_types::Bool, _>(deleted)
        .bind::<diesel::sql_types::Text, _>(error)
        .bind::<diesel::sql_types::BigInt, _>(now_ms())
        .bind::<diesel::sql_types::BigInt, _>(REMOTE_CLEANUP_RETRY_MS)
        .bind::<diesel::sql_types::BigInt, _>(REMOTE_CLEANUP_MAX_RETRY_MS)
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub(crate) fn schedule_source_sweep(&self, host: &str, root: Option<&str>) -> Result<()> {
        use schema::{host_roots, hosts};
        let due_at = now_ms() + SOURCE_SWEEP_DELAY_MS;
        let tx = self.begin_immediate()?;
        diesel::insert_into(hosts::table)
            .values(hosts::alias.eq(host))
            .on_conflict_do_nothing()
            .execute(&mut *self.conn())?;
        diesel::insert_into(host_roots::table)
            .values((
                host_roots::alias.eq(host),
                host_roots::root.eq(root.unwrap_or_default()),
                host_roots::sweep_due_at.eq(due_at),
            ))
            .on_conflict((host_roots::alias, host_roots::root))
            .do_update()
            .set(host_roots::sweep_due_at.eq(due_at))
            .execute(&mut *self.conn())?;
        tx.commit()
    }

    pub(crate) fn due_source_sweeps(&self) -> Result<Vec<(String, Option<String>)>> {
        use schema::host_roots;
        Ok(host_roots::table
            .filter(host_roots::sweep_due_at.le(now_ms()))
            .select((host_roots::alias, host_roots::root))
            .load::<(String, String)>(&mut *self.conn())?
            .into_iter()
            .map(|(host, root)| (host, Some(root).filter(|root| !root.is_empty())))
            .collect())
    }

    pub(crate) fn finish_source_sweep(&self, host: &str, root: Option<&str>) -> Result<()> {
        use schema::host_roots;
        let key = (host, root.unwrap_or_default());
        let tx = self.begin_immediate()?;
        diesel::update(host_roots::table.find(key))
            .set(host_roots::sweep_due_at.eq(None::<i64>))
            .execute(&mut *self.conn())?;
        diesel::delete(host_roots::table.find(key).filter(host_roots::state.is_null()))
            .execute(&mut *self.conn())?;
        tx.commit()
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
                Some(id),
            )
            .unwrap_or_default();
        diesel::delete(
            schema::overleaf_links::table.filter(schema::overleaf_links::project_id.eq(id)),
        )
        .execute(&mut *self.conn())?;
        diesel::delete(
            schema::chat_sessions::table.filter(schema::chat_sessions::project_id.eq(id)),
        )
        .execute(&mut *self.conn())?;
        queue_remote_cleanups(&mut self.conn(), "project_id", id, true)?;
        diesel::delete(schema::runs::table.filter(schema::runs::project_id.eq(id)))
            .execute(&mut *self.conn())?;
        diesel::delete(
            schema::local_experiments::table
                .filter(schema::local_experiments::project_id.eq(id)),
        )
        .execute(&mut *self.conn())?;
        diesel::delete(schema::local_projects::table.find(id)).execute(&mut *self.conn())?;
        tx.commit()?;
        self.remove_unreferenced_chat_attachments(attachments);
        Ok(())
    }

    pub fn promote_local_project(&self, p: &LocalProject) -> Result<()> {
        use schema::local_projects;
        let changed = diesel::update(local_projects::table.find(&p.id))
            .set((
                local_projects::name.eq(&p.name),
                local_projects::repo_path.eq(&p.repo_path),
                local_projects::created_at.eq(p.created_at),
                local_projects::updated_at.eq(p.updated_at),
                local_projects::proposal_id.eq(&p.proposal),
            ))
            .execute(&mut *self.conn())?;
        project_found(&p.id, changed)
    }

    pub fn touch_local_project(&self, id: &str) -> Result<()> {
        use schema::local_projects;
        diesel::update(local_projects::table.find(id))
            .set(local_projects::updated_at.eq(now_ms()))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn edit_local_project(
        &self,
        id: &str,
        name: Option<&str>,
        run_command: Option<Option<&str>>,
        icon: Option<Option<&serde_json::Value>>,
    ) -> Result<()> {
        use schema::local_projects;
        let changed = diesel::update(local_projects::table.find(id))
            .set((
                name.map(|name| local_projects::name.eq(name)),
                run_command.map(|command| local_projects::run_command.eq(command)),
                icon.map(|icon| local_projects::icon_json.eq(icon)),
                local_projects::updated_at.eq(now_ms()),
            ))
            .execute(&mut *self.conn())?;
        project_found(id, changed)
    }

    pub fn set_project_baseline_branch(&self, id: &str, branch: &str) -> Result<()> {
        use schema::local_projects;
        let changed = diesel::update(local_projects::table.find(id))
            .set((
                local_projects::baseline_branch.eq(branch),
                local_projects::updated_at.eq(now_ms()),
            ))
            .execute(&mut *self.conn())?;
        project_found(id, changed)
    }

    pub fn set_project_github_repository(&self, id: &str, owner: &str, repo: &str) -> Result<()> {
        use schema::local_projects;
        let changed = diesel::update(local_projects::table.find(id))
            .set((
                local_projects::github_owner.eq(owner),
                local_projects::github_repo.eq(repo),
                local_projects::github_sync_enabled.eq(false),
                local_projects::updated_at.eq(now_ms()),
            ))
            .execute(&mut *self.conn())?;
        project_found(id, changed)
    }

    pub fn set_project_github_sync(&self, id: &str, enabled: bool) -> Result<()> {
        use schema::local_projects;
        let changed = diesel::update(local_projects::table.find(id))
            .set((
                local_projects::github_sync_enabled.eq(enabled),
                local_projects::updated_at.eq(now_ms()),
            ))
            .execute(&mut *self.conn())?;
        project_found(id, changed)
    }

    pub fn create_local_experiment(&self, e: &LocalExperiment) -> Result<()> {
        use schema::local_experiments;
        let tx = self.begin_immediate()?;
        let monitor = match &e.parent_experiment_id {
            Some(parent) => local_experiments::table
                .find(parent)
                .select(local_experiments::run_monitor_json)
                .first::<Option<serde_json::Value>>(&mut *self.conn())
                .optional()?
                .flatten(),
            None => None,
        };
        diesel::insert_into(local_experiments::table)
            .values((
                rows::ExperimentRow::from(e),
                local_experiments::run_monitor_json.eq(monitor),
            ))
            .execute(&mut *self.conn())?;
        tx.commit()
    }

    pub fn get_local_experiment(&self, id: &str) -> Result<Option<LocalExperiment>> {
        use schema::local_experiments;
        Ok(local_experiments::table
            .find(id)
            .select(rows::ExperimentRow::as_select())
            .first(&mut *self.conn())
            .optional()?
            .map(LocalExperiment::from))
    }

    pub fn list_experiments_by_project(&self, project_id: &str) -> Result<Vec<LocalExperiment>> {
        use schema::local_experiments;
        Ok(local_experiments::table
            .filter(local_experiments::project_id.eq(project_id))
            .order(local_experiments::created_at.asc())
            .select(rows::ExperimentRow::as_select())
            .load(&mut *self.conn())?
            .into_iter()
            .map(LocalExperiment::from)
            .collect())
    }

    pub fn list_experiments_by_chat_session(
        &self,
        session_id: &str,
    ) -> Result<Vec<SessionExperiment>> {
        #[derive(QueryableByName)]
        struct Related {
            #[diesel(embed)]
            experiment: rows::ExperimentRow,
            #[diesel(sql_type = diesel::sql_types::Text)]
            project_name: String,
            #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Text>)]
            current_run_id: Option<String>,
        }
        let related = diesel::sql_query(
            "WITH related AS (
                 SELECT id AS related_id FROM local_experiments WHERE chat_session_id = ?1
                 UNION SELECT experiment_id FROM runs WHERE chat_session_id = ?1
                 UNION SELECT runs.experiment_id FROM chat_runs c
                       JOIN runs ON runs.id = c.run_id WHERE c.chat_session_id = ?1
                       AND (c.subscribed_at IS NOT NULL OR c.woken_at IS NOT NULL)
             ), headline AS (
                 SELECT experiment_id AS current_experiment_id, id AS current_run_id, status AS current_status,
                        created_at AS current_created_at, ended_at AS current_ended_at,
                        ROW_NUMBER() OVER (
                            PARTITION BY experiment_id
                            ORDER BY status IN ('submitting', 'starting', 'running') DESC, created_at DESC, id DESC
                        ) AS current_rank
                 FROM runs WHERE experiment_id IN (SELECT related_id FROM related)
             )
             SELECT e.*, project_name, current_run_id
             FROM local_experiments e
             JOIN related ON related_id = e.id
             JOIN (SELECT id AS owner_id, name AS project_name FROM local_projects)
                  ON owner_id = e.project_id
             LEFT JOIN headline ON current_experiment_id = e.id AND current_rank = 1
             ORDER BY COALESCE(current_status IN ('submitting', 'starting', 'running'), 0) DESC,
                      e.archived ASC,
                      COALESCE(current_ended_at, current_created_at, e.created_at) DESC,
                      e.id ASC",
        )
        .bind::<diesel::sql_types::Text, _>(session_id)
        .load::<Related>(&mut *self.conn())?;
        related
            .into_iter()
            .map(|row| {
                let current_run = row
                    .current_run_id
                    .map(|id| self.get_run(&id))
                    .transpose()?
                    .flatten();
                Ok(SessionExperiment {
                    experiment: row.experiment.into(),
                    project_name: row.project_name,
                    current_run,
                })
            })
            .collect()
    }

    pub fn update_local_experiment(&self, e: &LocalExperiment) -> Result<()> {
        use schema::local_experiments;
        diesel::update(local_experiments::table.find(&e.id))
            .set((
                local_experiments::slug.eq(&e.slug),
                local_experiments::branch_name.eq(&e.branch_name),
                local_experiments::title.eq(&e.title),
                local_experiments::description.eq(&e.description),
                local_experiments::run_command.eq(&e.run_command),
                local_experiments::agent_status.eq(&e.agent_status),
                local_experiments::updated_at.eq(now_ms()),
            ))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn set_experiment_parent(&self, id: &str, parent: Option<&str>) -> Result<()> {
        diesel::sql_query(
            "UPDATE local_experiments SET parent_experiment_id = ?2, updated_at = MAX(updated_at + 1, ?3) WHERE id = ?1",
        )
        .bind::<diesel::sql_types::Text, _>(id)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(parent)
        .bind::<diesel::sql_types::BigInt, _>(now_ms())
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn set_experiments_archived(&self, ids: &[String], archived: bool) -> Result<Vec<String>> {
        let tx = self.begin_immediate()?;
        let mut changed = Vec::new();
        for id in ids {
            let rows = diesel::sql_query(
                "UPDATE local_experiments SET archived = ?2, updated_at = MAX(updated_at + 1, ?3) WHERE id = ?1 AND archived != ?2",
            )
            .bind::<diesel::sql_types::Text, _>(id)
            .bind::<diesel::sql_types::Bool, _>(archived)
            .bind::<diesel::sql_types::BigInt, _>(now_ms())
            .execute(&mut *self.conn())?;
            if rows > 0 {
                changed.push(id.clone());
            }
        }
        tx.commit()?;
        Ok(changed)
    }

    pub fn create_chat_session(&self, s: &StoredChatSession) -> Result<()> {
        use schema::chat_sessions as c;
        let acp_state = self.acp_launch_for_session(s)?;
        let transaction = acp_state
            .is_some()
            .then(|| self.begin_immediate())
            .transpose()?;
        diesel::insert_into(c::table)
            .values((
                c::id.eq(&s.id),
                c::project_id.eq(&s.project_id),
                c::harness.eq(&s.harness),
                c::native_session_id.eq(&s.native_session_id),
                c::title.eq(&s.title),
                c::title_source.eq(&s.title_source),
                c::model.eq(&s.model),
                c::service_tier.eq(&s.service_tier),
                c::permission_mode.eq(&s.permission_mode),
                c::plan_mode.eq(s.plan_mode),
                c::plan_reset_pending.eq(s.plan_reset_pending),
                c::reasoning_level.eq(&s.reasoning_level),
                c::archived.eq(s.archived),
                c::bootstrap_context.eq(&s.bootstrap_context),
                c::active_leaf_id.eq(&s.active_leaf_id),
                c::created_at.eq(s.created_at),
                c::updated_at.eq(s.updated_at),
                c::side_parent_session_id.eq(&s.side_parent_session_id),
                c::side_parent_leaf_id.eq(&s.side_parent_leaf_id),
                c::profile_id.eq(&s.profile_id),
            ))
            .execute(&mut *self.conn())?;
        if let Some(state) = acp_state {
            self.save_acp_session_state(&s.id, &state)?;
        }
        if let Some(transaction) = transaction {
            transaction.commit()?;
        }
        Ok(())
    }

    pub fn get_chat_session(&self, id: &str) -> Result<Option<StoredChatSession>> {
        use schema::chat_sessions;
        Ok(chat_sessions::table
            .find(id)
            .select(ChatSessionRow::as_select())
            .first(&mut *self.conn())
            .optional()?
            .map(StoredChatSession::from))
    }

    pub fn get_sidebar_chat_session(&self, id: &str) -> Result<Option<StoredChatSession>> {
        Ok(diesel::sql_query(format!(
            "SELECT * FROM chat_sessions WHERE id = ?1 AND {TOP_LEVEL_CHATS}"
        ))
        .bind::<Text, _>(id)
        .get_result::<ChatSessionRow>(&mut *self.conn())
        .optional()?
        .map(StoredChatSession::from))
    }

    pub fn chat_session_awaiting_input(&self, session_id: &str, busy: bool) -> Result<bool> {
        #[derive(QueryableByName)]
        struct Awaiting {
            #[diesel(sql_type = Bool)]
            awaiting: bool,
        }
        Ok(diesel::sql_query(AWAITING_INPUT_SQL)
            .bind::<Text, _>(session_id)
            .bind::<Bool, _>(busy)
            .get_result::<Awaiting>(&mut *self.conn())?
            .awaiting)
    }

    pub fn list_chat_sessions_by_project(
        &self,
        project_id: &str,
    ) -> Result<Vec<StoredChatSession>> {
        use schema::chat_sessions;
        Ok(chat_sessions::table
            .filter(chat_sessions::project_id.eq(project_id))
            .order(chat_sessions::updated_at.desc())
            .select(ChatSessionRow::as_select())
            .load(&mut *self.conn())?
            .into_iter()
            .map(StoredChatSession::from)
            .collect())
    }

    pub fn chat_session_ids_for_agent(
        &self,
        harness: &str,
        executable: &str,
    ) -> Result<Vec<String>> {
        Ok(diesel::sql_query(
            "SELECT id FROM chat_sessions
             WHERE harness IN (?1, ?2)
                OR (harness LIKE 'acp:%' AND json_extract(acp_launch, '$.executable') = ?2)",
        )
        .bind::<Text, _>(harness)
        .bind::<Text, _>(executable)
        .load::<ChatIdRow>(&mut *self.conn())?
        .into_iter()
        .map(|row| row.id)
        .collect())
    }

    pub fn list_all_chat_sessions(&self) -> Result<Vec<StoredChatSession>> {
        Ok(diesel::sql_query(format!(
            "SELECT * FROM chat_sessions WHERE {TOP_LEVEL_CHATS}
             ORDER BY updated_at DESC LIMIT 500"
        ))
        .load::<ChatSessionRow>(&mut *self.conn())?
        .into_iter()
        .map(StoredChatSession::from)
        .collect())
    }

    pub fn list_sidebar_chat_sessions(
        &self,
        archived: Option<bool>,
        before: Option<(i64, &str)>,
    ) -> Result<Vec<StoredChatSession>> {
        Ok(diesel::sql_query(format!(
            "SELECT * FROM chat_sessions
             WHERE {TOP_LEVEL_CHATS} AND (?1 IS NULL OR archived = ?1)
               AND (?2 IS NULL OR updated_at < ?2 OR (updated_at = ?2 AND id < ?3))
             ORDER BY updated_at DESC, id DESC LIMIT 51"
        ))
        .bind::<Nullable<Bool>, _>(archived)
        .bind::<Nullable<BigInt>, _>(before.map(|cursor| cursor.0))
        .bind::<Nullable<Text>, _>(before.map(|cursor| cursor.1))
        .load::<ChatSessionRow>(&mut *self.conn())?
        .into_iter()
        .map(StoredChatSession::from)
        .collect())
    }

    pub fn count_sidebar_chat_sessions(&self, archived: Option<bool>) -> Result<i64> {
        #[derive(QueryableByName)]
        struct Count {
            #[diesel(sql_type = BigInt)]
            count: i64,
        }
        Ok(diesel::sql_query(format!(
            "SELECT COUNT(*) AS count FROM chat_sessions
             WHERE {TOP_LEVEL_CHATS} AND (?1 IS NULL OR archived = ?1)"
        ))
        .bind::<Nullable<Bool>, _>(archived)
        .get_result::<Count>(&mut *self.conn())?
        .count)
    }

    pub fn sidebar_chat_sessions_at_work(
        &self,
        archived: Option<bool>,
        live: &[&str],
    ) -> Result<Vec<StoredChatSession>> {
        Ok(diesel::sql_query(format!(
            "SELECT * FROM chat_sessions
             WHERE {TOP_LEVEL_CHATS} AND (?1 IS NULL OR archived = ?1)
               AND (id IN (
                 SELECT chat_session_id FROM runs
                 WHERE status IN ('submitting', 'starting', 'running')
                 UNION SELECT s.chat_session_id FROM chat_runs s
                 JOIN runs r ON r.id = s.run_id
                 WHERE s.subscribed_at IS NOT NULL
                   AND r.status IN ('submitting', 'starting', 'running')
                 UNION SELECT session_id FROM swarms
                 WHERE status = 'running'
               ) OR id IN (SELECT value FROM json_each(?2)))
             ORDER BY updated_at DESC, id DESC"
        ))
        .bind::<Nullable<Bool>, _>(archived)
        .bind::<Text, _>(serde_json::to_string(live)?)
        .load::<ChatSessionRow>(&mut *self.conn())?
        .into_iter()
        .map(StoredChatSession::from)
        .collect())
    }

    pub fn side_chats_of(&self, parent_id: &str) -> Result<Vec<String>> {
        use schema::chat_sessions;
        Ok(chat_sessions::table
            .filter(chat_sessions::side_parent_session_id.eq(parent_id))
            .select(chat_sessions::id)
            .load(&mut *self.conn())?)
    }

    pub fn chat_worktree_owner(&self, id: &str) -> Result<String> {
        Ok(diesel::sql_query(
            "WITH RECURSIVE chain(id, depth) AS (
                 SELECT ?1, 0
                 UNION ALL
                 SELECT parent.id, chain.depth + 1 FROM chain
                 JOIN chat_sessions side ON side.id = chain.id
                 JOIN chat_sessions parent ON parent.id = side.side_parent_session_id
             )
             SELECT id FROM chain ORDER BY depth DESC LIMIT 1",
        )
        .bind::<Text, _>(id)
        .get_result::<ChatIdRow>(&mut *self.conn())?
        .id)
    }

    pub fn list_chat_session_project_ids(&self) -> Result<Vec<(String, String)>> {
        use schema::chat_sessions;
        Ok(chat_sessions::table
            .select((chat_sessions::id, chat_sessions::project_id))
            .load(&mut *self.conn())?)
    }

    pub fn chat_agents_used(&self) -> Result<Vec<(String, Option<String>)>> {
        #[derive(QueryableByName)]
        struct AgentUsed {
            #[diesel(sql_type = Text)]
            harness: String,
            #[diesel(sql_type = Nullable<Text>)]
            profile_id: Option<String>,
        }
        Ok(diesel::sql_query(
            "SELECT harness, profile_id FROM chat_sessions AS s
             WHERE native_session_id IS NOT NULL
                OR EXISTS (SELECT 1 FROM chat_turns WHERE session_id = s.id)
             UNION
             SELECT m.native_harness, NULL FROM chat_messages AS m
             JOIN chat_sessions AS s ON s.id = m.session_id
             WHERE m.native_harness IS NOT NULL AND m.native_harness != s.harness",
        )
        .load::<AgentUsed>(&mut *self.conn())?
        .into_iter()
        .map(|agent| (agent.harness, agent.profile_id))
        .collect())
    }

    pub fn list_project_activity_summaries(&self) -> Result<Vec<ProjectActivitySummary>> {
        #[derive(QueryableByName)]
        struct Summary {
            #[diesel(sql_type = Text)]
            project_id: String,
            #[diesel(sql_type = BigInt)]
            total_agents: i64,
            #[diesel(sql_type = BigInt)]
            running_experiments: i64,
            #[diesel(sql_type = BigInt)]
            total_experiments: i64,
            #[diesel(sql_type = Nullable<BigInt>)]
            last_message_at: Option<i64>,
            #[diesel(sql_type = BigInt)]
            last_activity_at: i64,
        }
        let summaries = diesel::sql_query(
            format!(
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
             SELECT local_projects.id AS project_id,
                    COALESCE(agent_counts.total_agents, 0) AS total_agents,
                    COALESCE(running_experiment_counts.running_experiments, 0)
                        AS running_experiments,
                    COALESCE(experiment_counts.total_experiments, 0) AS total_experiments,
                    latest_messages.last_message_at AS last_message_at,
                    latest_activity.last_activity_at AS last_activity_at
             FROM local_projects
             LEFT JOIN agent_counts ON agent_counts.project_id = local_projects.id
             LEFT JOIN experiment_counts ON experiment_counts.project_id = local_projects.id
             LEFT JOIN running_experiment_counts
               ON running_experiment_counts.project_id = local_projects.id
             LEFT JOIN latest_messages ON latest_messages.project_id = local_projects.id
             JOIN latest_activity ON latest_activity.project_id = local_projects.id"
            ),
        )
        .load::<Summary>(&mut *self.conn())?;
        Ok(summaries
            .into_iter()
            .map(|summary| ProjectActivitySummary {
                project_id: summary.project_id,
                total_agents: summary.total_agents as usize,
                running_experiments: summary.running_experiments as usize,
                total_experiments: summary.total_experiments as usize,
                last_message_at: summary.last_message_at,
                last_activity_at: summary.last_activity_at,
            })
            .collect())
    }

    pub fn lock_native_deletion(&self) -> Result<crate::file_lock::FileLock> {
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(
                self.data_dir
                    .join(LEGACY_STORE_FILE)
                    .with_extension("native-deletion.lock"),
            )?;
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
        #[derive(QueryableByName)]
        struct NativeRef {
            #[diesel(sql_type = Text)]
            native_id: String,
            #[diesel(sql_type = Bool)]
            belongs_to_chat: bool,
            #[diesel(sql_type = Bool)]
            shared: bool,
        }
        let refs = diesel::sql_query(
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
             SELECT native_id,
                 MAX(chat_id IN (SELECT value FROM json_each(?1))) AS belongs_to_chat,
                 MAX(chat_id NOT IN (SELECT value FROM json_each(?1))) AS shared FROM refs
             WHERE native_id IS NOT NULL GROUP BY native_id",
        )
        .bind::<Text, _>(serde_json::to_string(chat_ids)?)
        .bind::<Text, _>(serde_json::to_string(harnesses)?)
        .load::<NativeRef>(&mut *self.conn())?;
        let mut deleting = std::collections::BTreeSet::new();
        let mut retained = std::collections::BTreeSet::new();
        for NativeRef {
            native_id,
            belongs_to_chat,
            shared,
        } in refs
        {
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
        use diesel::sql_types::{BigInt, Text};
        use schema::project_moves;
        let state = jsonb(state_json)?;
        let tx = self.begin_immediate()?;
        let unfinished = diesel::select(diesel::dsl::exists(project_moves::table.find(project_id)))
            .get_result::<bool>(&mut *self.conn())?;
        if unfinished {
            return Err(anyhow!(
                "An earlier move of this project didn't finish. Restart OpenResearch to finish or undo it, then try again."
            ));
        }
        let taken = diesel::sql_query(
            "UPDATE chat_sessions SET project_move = NULL
             WHERE id = ?1 AND project_move ->> '$.requested_at' = ?2",
        )
        .bind::<Text, _>(session_id)
        .bind::<BigInt, _>(requested_at)
        .execute(&mut *self.conn())?;
        if taken == 0 {
            return Ok(false);
        }
        diesel::insert_into(project_moves::table)
            .values((
                project_moves::project_id.eq(project_id),
                project_moves::state.eq(&state),
            ))
            .execute(&mut *self.conn())?;
        tx.commit()?;
        Ok(true)
    }

    pub fn end_project_move(&self, project_id: &str) -> Result<()> {
        use schema::project_moves;
        diesel::delete(project_moves::table.find(project_id)).execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn project_moves_in_flight(&self) -> Result<Vec<(String, String)>> {
        use schema::project_moves;
        Ok(project_moves::table
            .select((project_moves::project_id, project_moves::state))
            .load::<(String, serde_json::Value)>(&mut *self.conn())?
            .into_iter()
            .map(|(project_id, state)| (project_id, state.to_string()))
            .collect())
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
        diesel::update(schema::chat_sessions::table.find(session_id))
            .set(schema::chat_sessions::project_move.eq(serde_json::json!({
                "name": name,
                "path": path,
                "requested_at": requested_at,
                "proposal_id": proposal,
                "scratch": scratch,
            })))
            .execute(&mut *self.conn())?;
        Ok(requested_at)
    }

    pub fn chat_project_move(&self, session_id: &str) -> Result<Option<ChatProjectMove>> {
        use schema::chat_sessions;
        chat_sessions::table
            .find(session_id)
            .select(chat_sessions::project_move)
            .first::<Option<serde_json::Value>>(&mut *self.conn())
            .optional()?
            .flatten()
            .map(ChatProjectMove::from_json)
            .transpose()
    }

    pub fn chat_project_move_sessions(&self) -> Result<Vec<String>> {
        use schema::chat_sessions;
        Ok(chat_sessions::table
            .filter(chat_sessions::project_move.is_not_null())
            .select(chat_sessions::id)
            .load(&mut *self.conn())?)
    }

    pub fn take_chat_project_move(
        &self,
        session_id: &str,
        requested_at: Option<i64>,
    ) -> Result<Option<ChatProjectMove>> {
        let tx = self.begin_immediate()?;
        let Some(taken) = self
            .chat_project_move(session_id)?
            .filter(|taken| requested_at.is_none_or(|at| at == taken.requested_at))
        else {
            return Ok(None);
        };
        diesel::update(schema::chat_sessions::table.find(session_id))
            .set(schema::chat_sessions::project_move.eq(None::<serde_json::Value>))
            .execute(&mut *self.conn())?;
        tx.commit()?;
        Ok(Some(taken))
    }

    pub fn create_local_project_for_chats(
        &self,
        p: &LocalProject,
        session_ids: &[String],
    ) -> Result<()> {
        use schema::chat_sessions;
        let tx = self.begin_immediate()?;
        insert_local_project(&mut self.conn(), p)?;
        diesel::update(chat_sessions::table.filter(chat_sessions::id.eq_any(session_ids)))
            .set(chat_sessions::project_id.eq(&p.id))
            .execute(&mut *self.conn())?;
        tx.commit()
    }

    pub fn delete_chat_session(&self, id: &str) -> Result<()> {
        use schema::chat_sessions;
        let tx = self.begin_immediate()?;
        let has_children = diesel::select(diesel::dsl::exists(
            chat_sessions::table.filter(chat_sessions::side_parent_session_id.eq(id)),
        ))
        .get_result::<bool>(&mut *self.conn())?;
        if has_children {
            return Err(anyhow!("delete side chats before deleting their parent"));
        }
        let attachments = self
            .chat_attachment_names_where("m.session_id = ?1", Some(id))
            .unwrap_or_default();
        diesel::delete(chat_sessions::table.find(id)).execute(&mut *self.conn())?;
        tx.commit()?;
        self.remove_unreferenced_chat_attachments(attachments);
        Ok(())
    }

    fn chat_attachment_names_where(
        &self,
        filter: &'static str,
        id: Option<&str>,
    ) -> Result<std::collections::HashSet<String>> {
        #[derive(QueryableByName)]
        struct Attachment {
            #[diesel(sql_type = Text)]
            name: String,
        }
        let mut query = diesel::sql_query(format!(
            "SELECT DISTINCT json_extract(p.value, '$.text') AS name
             FROM chat_messages m, json_each(m.parts_json) p
             WHERE m.role = 'user' AND json_extract(p.value, '$.type') = 'image'
               AND json_extract(p.value, '$.text') IS NOT NULL AND {filter}"
        ))
        .into_boxed();
        if let Some(id) = id {
            query = query.bind::<Text, _>(id);
        }
        Ok(query
            .load::<Attachment>(&mut *self.conn())?
            .into_iter()
            .map(|attachment| attachment.name)
            .collect())
    }

    fn remove_unreferenced_chat_attachments(&self, names: std::collections::HashSet<String>) {
        if names.is_empty() {
            return;
        }
        let Ok(Some(_move_hold)) = self.hold_off_data_dir_move() else {
            return;
        };
        let Ok(referenced) = self.chat_attachment_names_where("1", None) else {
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
                None => referenced.insert(self.chat_attachment_names_where("1", None)?),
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
        #[derive(QueryableByName)]
        struct NativeId {
            #[diesel(sql_type = Text)]
            native_id: String,
        }
        let ids = diesel::sql_query(
            "SELECT native_session_id AS native_id FROM chat_sessions
             WHERE native_session_id IS NOT NULL AND id NOT IN (SELECT value FROM json_each(?1))
             UNION SELECT base_native_session_id FROM chat_messages
             WHERE base_native_session_id IS NOT NULL
               AND session_id NOT IN (SELECT value FROM json_each(?1))
             UNION SELECT result_native_session_id FROM chat_messages
             WHERE result_native_session_id IS NOT NULL
               AND session_id NOT IN (SELECT value FROM json_each(?1))",
        )
        .bind::<Text, _>(serde_json::to_string(chat_ids)?)
        .load::<NativeId>(&mut *self.conn())?;
        Ok(ids.into_iter().map(|id| id.native_id).collect())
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
        use schema::chat_sessions;
        diesel::update(chat_sessions::table.find(id))
            .set((
                chat_sessions::native_session_id.eq(native_id),
                chat_sessions::native_fork_at.eq(fork_at),
                chat_sessions::updated_at.eq(now_ms()),
            ))
            .execute(&mut *self.conn())?;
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
        use schema::chat_sessions;
        let tx = self.begin_immediate()?;
        diesel::sql_query(
            "UPDATE chat_messages SET native_harness = (SELECT harness FROM chat_sessions WHERE id = ?1)
             WHERE session_id = ?1 AND native_harness IS NULL
               AND (role = 'user' OR base_native_session_id IS NOT NULL OR result_native_session_id IS NOT NULL)",
        )
        .bind::<diesel::sql_types::Text, _>(id)
        .execute(&mut *self.conn())?;
        upsert_chat_message_with(&mut self.conn(), marker)?;
        diesel::update(chat_sessions::table.find(id))
            .set((
                chat_sessions::harness.eq(&agent.harness),
                chat_sessions::model.eq(agent.model.as_deref()),
                chat_sessions::service_tier.eq(agent.service_tier.as_deref()),
                chat_sessions::permission_mode.eq(agent.permission_mode.as_deref()),
                chat_sessions::reasoning_level.eq(agent.reasoning_level.as_deref()),
                chat_sessions::native_session_id.eq(native_id),
                chat_sessions::context_usage_json.eq(None::<serde_json::Value>),
                chat_sessions::active_leaf_id.eq(&marker.id),
                chat_sessions::plan_mode.eq(plan_mode),
                chat_sessions::plan_reset_pending
                    .eq(agent.harness == "codex" && native_id.is_some() && !plan_mode),
                chat_sessions::updated_at.eq(now_ms()),
                chat_sessions::native_fork_at.eq(fork_at),
                chat_sessions::profile_id.eq(agent.profile.as_deref()),
            ))
            .execute(&mut *self.conn())?;
        tx.commit()?;
        Ok(())
    }

    pub fn set_chat_session_active_leaf(&self, id: &str, leaf_id: Option<&str>) -> Result<()> {
        use schema::chat_sessions;
        diesel::update(chat_sessions::table.find(id))
            .set(chat_sessions::active_leaf_id.eq(leaf_id))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn set_chat_session_model(&self, id: &str, model: &str) -> Result<()> {
        self.set_chat_session_model_value(id, Some(model))
    }

    pub fn set_chat_session_model_value(&self, id: &str, model: Option<&str>) -> Result<()> {
        use schema::chat_sessions;
        diesel::update(chat_sessions::table.find(id))
            .set((
                chat_sessions::model.eq(model),
                chat_sessions::updated_at.eq(now_ms()),
            ))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn set_chat_session_service_tier(&self, id: &str, tier: Option<&str>) -> Result<()> {
        use schema::chat_sessions;
        diesel::update(chat_sessions::table.find(id))
            .set((
                chat_sessions::service_tier.eq(tier),
                chat_sessions::updated_at.eq(now_ms()),
            ))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn set_chat_session_context_usage(&self, id: &str, json: &str) -> Result<()> {
        use schema::chat_sessions;
        diesel::update(chat_sessions::table.find(id))
            .set(chat_sessions::context_usage_json.eq(jsonb(json)?))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn chat_session_for_native_id(&self, native_id: &str) -> Result<Option<StoredChatSession>> {
        Ok(diesel::sql_query(
            "SELECT * FROM chat_sessions WHERE native_session_id = ?1
             OR id IN (SELECT session_id FROM chat_messages
                 WHERE base_native_session_id = ?1 OR result_native_session_id = ?1)
             ORDER BY created_at LIMIT 1",
        )
        .bind::<diesel::sql_types::Text, _>(native_id)
        .get_result::<rows::ChatSessionRow>(&mut *self.conn())
        .optional()?
        .map(StoredChatSession::from))
    }

    pub fn set_chat_session_goal(&self, id: &str, goal: Option<&str>) -> Result<()> {
        use schema::chat_sessions;
        diesel::update(chat_sessions::table.find(id))
            .set((
                chat_sessions::goal.eq(goal),
                chat_sessions::updated_at.eq(now_ms()),
            ))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn clear_chat_session_context_usage(&self, id: &str) -> Result<()> {
        use schema::chat_sessions;
        diesel::update(chat_sessions::table.find(id))
            .set(chat_sessions::context_usage_json.eq(None::<serde_json::Value>))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn set_chat_session_bootstrap_context(
        &self,
        id: &str,
        context: Option<&str>,
    ) -> Result<()> {
        use schema::chat_sessions;
        diesel::update(chat_sessions::table.find(id))
            .set(chat_sessions::bootstrap_context.eq(context))
            .execute(&mut *self.conn())?;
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
        use schema::chat_sessions;
        diesel::update(chat_sessions::table.find(id))
            .set((
                chat_sessions::permission_mode.eq(mode),
                chat_sessions::updated_at.eq(now_ms()),
            ))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn set_chat_session_plan_state(
        &self,
        id: &str,
        plan_mode: bool,
        reset_pending: bool,
    ) -> Result<()> {
        use schema::chat_sessions;
        diesel::update(chat_sessions::table.find(id))
            .set((
                chat_sessions::plan_mode.eq(plan_mode),
                chat_sessions::plan_reset_pending.eq(reset_pending),
                chat_sessions::updated_at.eq(now_ms()),
            ))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn clear_chat_session_plan_reset(&self, id: &str) -> Result<()> {
        use schema::chat_sessions;
        diesel::update(chat_sessions::table.find(id))
            .set(chat_sessions::plan_reset_pending.eq(false))
            .execute(&mut *self.conn())?;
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
        use schema::chat_sessions;
        diesel::update(chat_sessions::table.find(id))
            .set((
                chat_sessions::reasoning_level.eq(level),
                chat_sessions::updated_at.eq(now_ms()),
            ))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn set_chat_session_archived(&self, id: &str, archived: bool) -> Result<()> {
        use schema::chat_sessions;
        diesel::update(chat_sessions::table.find(id))
            .set(chat_sessions::archived.eq(archived))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn set_chat_session_title(&self, id: &str, title: &str, source: &str) -> Result<()> {
        use schema::chat_sessions;
        diesel::update(chat_sessions::table.find(id))
            .set((
                chat_sessions::title.eq(title),
                chat_sessions::title_source.eq(source),
                chat_sessions::updated_at.eq(now_ms()),
            ))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn set_chat_session_title_if_placeholder(&self, id: &str, title: &str) -> Result<bool> {
        let n = diesel::sql_query(
            "UPDATE chat_sessions SET title = ?2, title_source = 'generated', updated_at = ?3 \
             WHERE id = ?1 AND (title IS NULL OR trim(title) = '' OR title_source = 'fallback')",
        )
        .bind::<Text, _>(id)
        .bind::<Text, _>(title)
        .bind::<BigInt, _>(now_ms())
        .execute(&mut *self.conn())?;
        Ok(n > 0)
    }

    pub fn touch_chat_session(&self, id: &str) -> Result<()> {
        use schema::chat_sessions;
        diesel::update(chat_sessions::table.find(id))
            .set(chat_sessions::updated_at.eq(now_ms()))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn upsert_chat_message(&self, m: &StoredChatMessage) -> Result<()> {
        upsert_chat_message_with(&mut self.conn(), m)
    }

    pub fn upsert_chat_message_on_branch(&self, m: &StoredChatMessage) -> Result<Option<String>> {
        self.upsert_chat_message_with_checkpoint(m, TurnCheckpointWrite::Keep)
    }

    pub fn upsert_chat_message_with_checkpoint(
        &self,
        m: &StoredChatMessage,
        checkpoint: TurnCheckpointWrite<'_>,
    ) -> Result<Option<String>> {
        use schema::{chat_messages, chat_sessions};
        let tx = self.begin_immediate()?;
        write_turn_checkpoint(&mut self.conn(), checkpoint)?;
        let known: Option<Option<String>> = chat_messages::table
            .find(&m.id)
            .select(chat_messages::parent_id)
            .first(&mut *self.conn())
            .optional()?;
        let parent = match &known {
            Some(parent) => parent.clone(),
            None => chat_sessions::table
                .find(&m.session_id)
                .select(chat_sessions::active_leaf_id)
                .first::<Option<String>>(&mut *self.conn())
                .optional()?
                .flatten(),
        };
        upsert_chat_message_with(
            &mut self.conn(),
            &StoredChatMessage {
                parent_id: parent.clone(),
                ..m.clone()
            },
        )?;
        if known.is_none() {
            diesel::update(chat_sessions::table.find(&m.session_id))
                .set(chat_sessions::active_leaf_id.eq(&m.id))
                .execute(&mut *self.conn())?;
        }
        tx.commit()?;
        Ok(parent)
    }

    pub fn reattach_root_recovery_cards(&self) -> Result<()> {
        diesel::sql_query(
            "UPDATE chat_messages AS m SET parent_id = (
                   SELECT p.id FROM chat_messages p
                   WHERE p.session_id = m.session_id
                     AND (p.created_at, p.rowid) < (m.created_at, m.rowid)
                   ORDER BY p.created_at DESC, p.rowid DESC LIMIT 1
               )
               WHERE m.parent_id IS NULL AND m.role = 'assistant'
                 AND EXISTS (SELECT 1 FROM json_each(m.parts_json)
                     WHERE value ->> '$.id' = 'turn-recovery')",
        )
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn upsert_chat_recovery_message_if_actionable(
        &self,
        turn_id: &str,
        message: &StoredChatMessage,
    ) -> Result<bool> {
        use schema::{chat_messages, chat_sessions, chat_turns};
        let transaction = self.begin_immediate()?;
        let actionable: bool = diesel::select(diesel::dsl::exists(
            chat_turns::table
                .find(turn_id)
                .filter(chat_turns::state.eq("failed"))
                .filter(chat_turns::recovery_action.is_not_null())
                .filter(chat_turns::recovered_by_turn_id.is_null()),
        ))
        .get_result(&mut *self.conn())?;
        if actionable {
            let exists: bool =
                diesel::select(diesel::dsl::exists(chat_messages::table.find(&message.id)))
                    .get_result(&mut *self.conn())?;
            upsert_chat_message_with(&mut self.conn(), message)?;
            if !exists {
                diesel::update(chat_sessions::table.find(&message.session_id))
                    .set(chat_sessions::active_leaf_id.eq(&message.id))
                    .execute(&mut *self.conn())?;
            }
        }
        transaction.commit()?;
        Ok(actionable)
    }

    pub(crate) fn append_chat_turn(
        &self,
        user_message: Option<&StoredChatMessage>,
        turn: &StoredChatTurn,
    ) -> Result<ChatTurnAdmission> {
        use schema::{chat_sessions, chat_steer_receipts, chat_turns};
        let session_exists: bool =
            diesel::select(diesel::dsl::exists(chat_sessions::table.find(&turn.session_id)))
                .get_result(&mut *self.conn())?;
        if !session_exists {
            return Err(anyhow!("chat session not found"));
        }
        if let Some(existing) =
            self.get_chat_turn_by_client_id(&turn.session_id, &turn.client_turn_id)?
        {
            return Ok(if existing.request_hash == turn.request_hash {
                ChatTurnAdmission::Existing(Box::new(existing))
            } else {
                ChatTurnAdmission::Conflict
            });
        }
        let steer_exists: bool = diesel::select(diesel::dsl::exists(
            chat_steer_receipts::table.find((&turn.session_id, &turn.client_turn_id)),
        ))
        .get_result(&mut *self.conn())?;
        if steer_exists {
            return Ok(ChatTurnAdmission::Conflict);
        }
        if let Some(message) = user_message {
            diesel::sql_query(
                "INSERT INTO chat_messages
                 (id, session_id, role, parts_json, created_at, parent_id,
                  base_native_session_id, result_native_session_id, completed_at, native_harness)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9,
                         COALESCE(?10, (SELECT harness FROM chat_sessions WHERE id = ?2
                             AND (?7 IS NOT NULL OR ?8 IS NOT NULL))))",
            )
            .bind::<Text, _>(&message.id)
            .bind::<Text, _>(&message.session_id)
            .bind::<Text, _>(&message.role)
            .bind::<Jsonb, _>(jsonb(&message.parts_json)?)
            .bind::<BigInt, _>(message.created_at)
            .bind::<Nullable<Text>, _>(message.parent_id.as_deref())
            .bind::<Nullable<Text>, _>(message.base_native_session_id.as_deref())
            .bind::<Nullable<Text>, _>(message.result_native_session_id.as_deref())
            .bind::<Nullable<BigInt>, _>(message.completed_at)
            .bind::<Nullable<Text>, _>(message.native_harness.as_deref())
            .execute(&mut *self.conn())?;
            diesel::update(chat_sessions::table.find(&message.session_id))
                .set(chat_sessions::active_leaf_id.eq(&message.id))
                .execute(&mut *self.conn())?;
        }
        diesel::insert_into(chat_turns::table)
            .values((
                chat_turns::id.eq(&turn.id),
                chat_turns::session_id.eq(&turn.session_id),
                chat_turns::user_message_id.eq(turn.user_message_id.as_deref()),
                chat_turns::assistant_message_id.eq(&turn.assistant_message_id),
                chat_turns::client_turn_id.eq(&turn.client_turn_id),
                chat_turns::request_hash.eq(&turn.request_hash),
                chat_turns::prepared_input.eq(&turn.prepared_input),
                chat_turns::settings_json.eq(jsonb(&turn.settings_json)?),
                chat_turns::state.eq(&turn.state),
                chat_turns::delivery_state.eq(&turn.delivery_state),
                chat_turns::attempt_count.eq(turn.attempt_count),
                chat_turns::next_retry_at.eq(turn.next_retry_at),
                chat_turns::error_kind.eq(turn.error_kind.as_deref()),
                chat_turns::error_message.eq(turn.error_message.as_deref()),
                chat_turns::recovery_action.eq(turn.recovery_action.as_deref()),
                chat_turns::recovered_by_turn_id.eq(turn.recovered_by_turn_id.as_deref()),
                chat_turns::created_at.eq(turn.created_at),
                chat_turns::updated_at.eq(turn.updated_at),
                chat_turns::flag_input.eq(turn.flag_input.as_deref()),
            ))
            .execute(&mut *self.conn())?;
        Ok(ChatTurnAdmission::Inserted)
    }

    pub fn get_chat_turn(&self, session_id: &str, turn_id: &str) -> Result<Option<StoredChatTurn>> {
        use schema::chat_turns;
        Ok(chat_turns::table
            .find(turn_id)
            .filter(chat_turns::session_id.eq(session_id))
            .select(rows::ChatTurnRow::as_select())
            .first(&mut *self.conn())
            .optional()?
            .map(StoredChatTurn::from))
    }

    pub fn chat_turn_for_user_message(
        &self,
        session_id: &str,
        message_id: &str,
    ) -> Result<Option<StoredChatTurn>> {
        Ok(diesel::sql_query(
            "SELECT * FROM chat_turns
             WHERE session_id = ?1 AND user_message_id = ?2
             ORDER BY created_at, rowid LIMIT 1",
        )
        .bind::<Text, _>(session_id)
        .bind::<Text, _>(message_id)
        .get_result::<rows::ChatTurnRow>(&mut *self.conn())
        .optional()?
        .map(StoredChatTurn::from))
    }

    pub fn recent_chat_turns(&self, session_id: &str, limit: usize) -> Result<Vec<StoredChatTurn>> {
        Ok(diesel::sql_query(
            "SELECT * FROM chat_turns WHERE session_id = ?1
             ORDER BY created_at DESC, rowid DESC LIMIT ?2",
        )
        .bind::<Text, _>(session_id)
        .bind::<BigInt, _>(limit as i64)
        .load::<rows::ChatTurnRow>(&mut *self.conn())?
        .into_iter()
        .map(StoredChatTurn::from)
        .collect())
    }

    pub fn latest_chat_turn(&self, session_id: &str) -> Result<Option<StoredChatTurn>> {
        Ok(self.recent_chat_turns(session_id, 1)?.pop())
    }

    pub(crate) fn steer_receipt(
        &self,
        session_id: &str,
        client_turn_id: &str,
    ) -> Result<Option<(String, bool)>> {
        use schema::chat_steer_receipts;
        Ok(chat_steer_receipts::table
            .find((session_id, client_turn_id))
            .select((
                chat_steer_receipts::request_hash,
                chat_steer_receipts::delivered,
            ))
            .first(&mut *self.conn())
            .optional()?)
    }

    pub(crate) fn claim_steer(
        &self,
        session_id: &str,
        client_turn_id: &str,
        request_hash: &str,
    ) -> Result<bool> {
        Ok(diesel::sql_query(
            "INSERT OR IGNORE INTO chat_steer_receipts (session_id, client_turn_id, request_hash)
             SELECT ?1, ?2, ?3 WHERE EXISTS (SELECT 1 FROM chat_sessions WHERE id = ?1)
             AND NOT EXISTS (SELECT 1 FROM chat_turns WHERE session_id = ?1 AND client_turn_id = ?2)
             AND NOT EXISTS (SELECT 1 FROM chat_queued_messages WHERE session_id = ?1 AND client_turn_id = ?2)",
        )
        .bind::<Text, _>(session_id)
        .bind::<Text, _>(client_turn_id)
        .bind::<Text, _>(request_hash)
        .execute(&mut *self.conn())?
            == 1)
    }

    pub(crate) fn finish_steer(&self, session_id: &str, client_turn_id: &str) -> Result<()> {
        use schema::chat_steer_receipts;
        diesel::update(chat_steer_receipts::table.find((session_id, client_turn_id)))
            .set(chat_steer_receipts::delivered.eq(true))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub(crate) fn discard_steer(&self, session_id: &str, client_turn_id: &str) -> Result<()> {
        use schema::chat_steer_receipts;
        diesel::delete(
            chat_steer_receipts::table
                .find((session_id, client_turn_id))
                .filter(chat_steer_receipts::delivered.eq(false)),
        )
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn get_chat_turn_by_client_id(
        &self,
        session_id: &str,
        client_turn_id: &str,
    ) -> Result<Option<StoredChatTurn>> {
        use schema::chat_turns;
        Ok(chat_turns::table
            .filter(chat_turns::session_id.eq(session_id))
            .filter(chat_turns::client_turn_id.eq(client_turn_id))
            .select(rows::ChatTurnRow::as_select())
            .first(&mut *self.conn())
            .optional()?
            .map(StoredChatTurn::from))
    }

    pub fn has_chat_submission(&self, session_id: &str, client_turn_id: &str) -> Result<bool> {
        use diesel::dsl::exists;
        use schema::{chat_queued_messages, chat_steer_receipts, chat_turns};
        Ok(diesel::select(
            exists(
                chat_queued_messages::table
                    .filter(chat_queued_messages::session_id.eq(session_id))
                    .filter(chat_queued_messages::client_turn_id.eq(client_turn_id)),
            )
            .or(exists(
                chat_turns::table
                    .filter(chat_turns::session_id.eq(session_id))
                    .filter(chat_turns::client_turn_id.eq(client_turn_id)),
            ))
            .or(exists(
                chat_steer_receipts::table
                    .find((session_id, client_turn_id))
                    .filter(chat_steer_receipts::delivered.eq(true)),
            )),
        )
        .get_result(&mut *self.conn())?)
    }

    pub fn chat_native_thread_has_named_model(
        &self,
        session_id: &str,
        native_session_id: &str,
    ) -> Result<bool> {
        use diesel::dsl::sql;
        use schema::{chat_messages, chat_turns};
        Ok(diesel::select(diesel::dsl::exists(
            chat_turns::table
                .inner_join(
                    chat_messages::table.on(chat_messages::id.eq(chat_turns::assistant_message_id)),
                )
                .filter(chat_turns::session_id.eq(session_id))
                .filter(chat_messages::result_native_session_id.eq(native_session_id))
                .filter(sql::<Bool>(
                    "json_extract(chat_turns.settings_json, '$.model') IS NOT NULL",
                )),
        ))
        .get_result(&mut *self.conn())?)
    }

    pub fn insert_queued_chat_message(&self, message: &StoredQueuedChatMessage) -> Result<()> {
        let changed = diesel::sql_query(
            "INSERT INTO chat_queued_messages
             (id, session_id, client_turn_id, request_hash, payload_json, created_at)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6
             WHERE EXISTS (SELECT 1 FROM chat_sessions WHERE id = ?2)
             AND NOT EXISTS (SELECT 1 FROM chat_steer_receipts WHERE session_id = ?2 AND client_turn_id = ?3)",
        )
        .bind::<Text, _>(&message.id)
        .bind::<Text, _>(&message.session_id)
        .bind::<Text, _>(&message.client_turn_id)
        .bind::<Text, _>(&message.request_hash)
        .bind::<Jsonb, _>(jsonb(&message.payload_json)?)
        .bind::<BigInt, _>(message.created_at)
        .execute(&mut *self.conn())?;
        if changed == 0 {
            return Err(anyhow!(
                "chat session not found or message already admitted as steering"
            ));
        }
        Ok(())
    }

    pub fn update_queued_chat_message(&self, id: &str, payload_json: &str) -> Result<()> {
        use schema::chat_queued_messages;
        diesel::update(chat_queued_messages::table.find(id))
            .set(chat_queued_messages::payload_json.eq(jsonb(payload_json)?))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn delete_queued_chat_message(&self, id: &str) -> Result<()> {
        use schema::chat_queued_messages;
        diesel::delete(chat_queued_messages::table.find(id)).execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn consume_queued_steer_message(&self, id: &str) -> Result<()> {
        use schema::chat_queued_messages;
        let tx = self.begin_immediate()?;
        diesel::sql_query(
            "INSERT OR IGNORE INTO chat_steer_receipts (session_id, client_turn_id, request_hash, delivered)
             SELECT session_id, client_turn_id, request_hash, 1
             FROM chat_queued_messages
             WHERE id = ?1",
        )
        .bind::<diesel::sql_types::Text, _>(id)
        .execute(&mut *self.conn())?;
        diesel::delete(chat_queued_messages::table.find(id)).execute(&mut *self.conn())?;
        tx.commit()?;
        Ok(())
    }

    pub fn delete_queued_chat_messages_for_session(&self, session_id: &str) -> Result<()> {
        use schema::chat_queued_messages;
        diesel::delete(
            chat_queued_messages::table.filter(chat_queued_messages::session_id.eq(session_id)),
        )
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn list_queued_chat_messages(&self) -> Result<Vec<StoredQueuedChatMessage>> {
        Ok(diesel::sql_query(
            "SELECT * FROM chat_queued_messages ORDER BY created_at ASC, rowid ASC",
        )
        .load::<QueuedChatMessageRow>(&mut *self.conn())?
        .into_iter()
        .map(StoredQueuedChatMessage::from)
        .collect())
    }

    pub fn list_queued_chat_messages_for_session(
        &self,
        session_id: &str,
    ) -> Result<Vec<StoredQueuedChatMessage>> {
        Ok(diesel::sql_query(
            "SELECT * FROM chat_queued_messages WHERE session_id = ?1
             ORDER BY created_at ASC, rowid ASC",
        )
        .bind::<diesel::sql_types::Text, _>(session_id)
        .load::<QueuedChatMessageRow>(&mut *self.conn())?
        .into_iter()
        .map(StoredQueuedChatMessage::from)
        .collect())
    }

    pub fn update_chat_turn_progress(
        &self,
        id: &str,
        state: &str,
        delivery_state: &str,
        attempt_count: i64,
        next_retry_at: Option<i64>,
    ) -> Result<()> {
        use schema::chat_turns;
        let tx = self.begin_immediate()?;
        let now = now_ms();
        let changed = diesel::update(
            chat_turns::table
                .find(id)
                .filter(chat_turns::state.eq_any(UNFINISHED_TURN_STATES)),
        )
        .set((
            chat_turns::state.eq(state),
            chat_turns::delivery_state.eq(delivery_state),
            chat_turns::attempt_count.eq(attempt_count),
            chat_turns::next_retry_at.eq(next_retry_at),
            chat_turns::updated_at.eq(now),
        ))
        .execute(&mut *self.conn())?;
        let accepted = changed != 0 && state == "running" && delivery_state == "accepted";
        if accepted {
            self.confirm_flag_wake_delivery(id, now)?;
        }
        tx.commit()?;
        if accepted {
            crate::commands::up::api_v2::flag_turn_changed(self, id);
        }
        Ok(())
    }

    pub fn complete_chat_turn(&self, id: &str) -> Result<bool> {
        use schema::chat_turns;
        let tx = self.begin_immediate()?;
        let now = now_ms();
        let changed = diesel::update(
            chat_turns::table
                .find(id)
                .filter(chat_turns::state.eq_any(UNFINISHED_TURN_STATES)),
        )
        .set((
            chat_turns::state.eq("completed"),
            chat_turns::delivery_state.eq("accepted"),
            chat_turns::next_retry_at.eq(None::<i64>),
            chat_turns::error_kind.eq(None::<String>),
            chat_turns::error_message.eq(None::<String>),
            chat_turns::recovery_action.eq(None::<String>),
            chat_turns::updated_at.eq(now),
        ))
        .execute(&mut *self.conn())?;
        if changed != 0 {
            self.confirm_flag_wake_delivery(id, now)?;
        }
        tx.commit()?;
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
        use schema::chat_turns;
        let changed = diesel::update(
            chat_turns::table
                .find(id)
                .filter(chat_turns::state.eq_any(UNFINISHED_TURN_STATES)),
        )
        .set((
            chat_turns::state.eq("failed"),
            chat_turns::delivery_state.eq(delivery_state),
            chat_turns::next_retry_at.eq(None::<i64>),
            chat_turns::error_kind.eq(error_kind),
            chat_turns::error_message.eq(error_message),
            chat_turns::recovery_action.eq(recovery_action),
            chat_turns::updated_at.eq(now_ms()),
        ))
        .execute(&mut *self.conn())?;
        Ok(changed > 0)
    }

    pub fn interrupt_chat_turn(&self, id: &str) -> Result<()> {
        use schema::chat_turns;
        diesel::update(
            chat_turns::table
                .find(id)
                .filter(chat_turns::state.eq_any(["preparing", "retrying", "running", "failed"]))
                .filter(chat_turns::recovered_by_turn_id.is_null()),
        )
        .set((
            chat_turns::state.eq("interrupted"),
            chat_turns::next_retry_at.eq(None::<i64>),
            chat_turns::recovery_action.eq(None::<String>),
            chat_turns::error_kind.eq("cancelled"),
            chat_turns::updated_at.eq(now_ms()),
        ))
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn mark_chat_turn_recovered(&self, id: &str, recovered_by: &str) -> Result<bool> {
        use schema::chat_turns;
        let changed = diesel::update(
            chat_turns::table
                .find(id)
                .filter(chat_turns::recovered_by_turn_id.is_null())
                .filter(chat_turns::state.eq("failed")),
        )
        .set((
            chat_turns::recovered_by_turn_id.eq(recovered_by),
            chat_turns::recovery_action.eq(None::<String>),
            chat_turns::updated_at.eq(now_ms()),
        ))
        .execute(&mut *self.conn())?;
        Ok(changed > 0)
    }

    pub fn mark_chat_turn_recovered_with_message(
        &self,
        id: &str,
        recovered_by: &str,
        message: &StoredChatMessage,
    ) -> Result<bool> {
        let transaction = self.begin_immediate()?;
        let changed = self.mark_chat_turn_recovered(id, recovered_by)?;
        if changed {
            upsert_chat_message_with(&mut self.conn(), message)?;
        }
        transaction.commit()?;
        Ok(changed)
    }

    pub fn reset_chat_turn_for_retry(&self, id: &str, started_at: i64) -> Result<bool> {
        use schema::{chat_messages, chat_turns};
        let transaction = self.begin_immediate()?;
        let changed = diesel::update(
            chat_turns::table
                .find(id)
                .filter(chat_turns::state.eq("failed"))
                .filter(chat_turns::recovery_action.eq("retry"))
                .filter(chat_turns::recovered_by_turn_id.is_null()),
        )
        .set((
            chat_turns::state.eq("preparing"),
            chat_turns::delivery_state.eq("not_sent"),
            chat_turns::attempt_count.eq(0),
            chat_turns::next_retry_at.eq(None::<i64>),
            chat_turns::error_kind.eq(None::<String>),
            chat_turns::error_message.eq(None::<String>),
            chat_turns::recovery_action.eq(None::<String>),
            chat_turns::updated_at.eq(started_at),
        ))
        .execute(&mut *self.conn())?;
        if changed > 0 {
            diesel::update(
                chat_messages::table.filter(
                    chat_messages::id.nullable().eq(chat_turns::table
                        .find(id)
                        .select(chat_turns::assistant_message_id)
                        .single_value()),
                ),
            )
            .set((
                chat_messages::completed_at.eq(None::<i64>),
                chat_messages::created_at.eq(started_at),
            ))
            .execute(&mut *self.conn())?;
        }
        transaction.commit()?;
        Ok(changed > 0)
    }

    pub fn set_chat_turn_settings(&self, id: &str, settings_json: &str) -> Result<()> {
        use schema::chat_turns;
        diesel::update(chat_turns::table.find(id))
            .set((
                chat_turns::settings_json.eq(jsonb(settings_json)?),
                chat_turns::updated_at.eq(now_ms()),
            ))
            .execute(&mut *self.conn())?;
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
        let (plan_mode, plan_reset_pending) = plan_state
            .map(|(mode, reset)| (Some(mode), Some(reset)))
            .unwrap_or((None, None));
        diesel::sql_query(
            "UPDATE chat_sessions
             SET model = ?2, service_tier = ?3, permission_mode = ?4,
                 plan_mode = COALESCE(?5, plan_mode),
                 plan_reset_pending = COALESCE(?6, plan_reset_pending),
                 reasoning_level = ?7, updated_at = ?8
             WHERE id = ?1",
        )
        .bind::<Text, _>(id)
        .bind::<Nullable<Text>, _>(model)
        .bind::<Nullable<Text>, _>(service_tier)
        .bind::<Nullable<Text>, _>(permission_mode)
        .bind::<Nullable<Bool>, _>(plan_mode)
        .bind::<Nullable<Bool>, _>(plan_reset_pending)
        .bind::<Nullable<Text>, _>(reasoning_level)
        .bind::<BigInt, _>(now_ms())
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn fail_chat_turn_for_quit(&self, turn_id: &str) -> Result<()> {
        diesel::sql_query(format!(
            "UPDATE chat_turns
             SET state = 'failed', error_kind = '{QUIT_ERROR_KIND}',
                 error_message = 'OpenResearch quit before this turn finished.',
                 recovery_action = {RECOVERY_ACTION_SQL},
                 next_retry_at = NULL, updated_at = ?1
             WHERE state IN ('preparing', 'retrying', 'running')
               AND id = ?2"
        ))
        .bind::<BigInt, _>(now_ms())
        .bind::<Text, _>(turn_id)
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn chat_turns_to_resume(&self) -> Result<Vec<StoredChatTurn>> {
        Ok(diesel::sql_query(format!(
            "SELECT * FROM chat_turns
             WHERE state = 'failed' AND error_kind = '{QUIT_ERROR_KIND}'
               AND recovery_action IS NOT NULL AND recovered_by_turn_id IS NULL
               AND NOT EXISTS (
                 SELECT 1 FROM chat_turns later
                 WHERE later.session_id = chat_turns.session_id
                   AND (later.created_at, later.rowid) > (chat_turns.created_at, chat_turns.rowid)
               )
             ORDER BY created_at ASC"
        ))
        .load::<rows::ChatTurnRow>(&mut *self.conn())?
        .into_iter()
        .map(StoredChatTurn::from)
        .collect())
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
        use schema::chat_turns;
        let now = now_ms();
        let leased = self.leased_chats(held)?;
        let transaction = self.begin_immediate()?;
        let newly_reconciled: std::collections::HashSet<String> = chat_turns::table
            .filter(chat_turns::state.eq_any(UNFINISHED_TURN_STATES))
            .filter(chat_turns::session_id.ne_all(&leased))
            .select(chat_turns::id)
            .load::<String>(&mut *self.conn())?
            .into_iter()
            .collect();
        diesel::sql_query(format!(
            "UPDATE chat_turns
             SET state = 'failed',
                 error_kind = CASE WHEN {RESTART_RETRY_SQL}
                     THEN 'server_quit' ELSE 'server_restarted' END,
                 restart_retried = restart_retried OR ({RESTART_RETRY_SQL}),
                 error_message = 'OpenResearch restarted before this turn finished.',
                 recovery_action = {RECOVERY_ACTION_SQL},
                 next_retry_at = NULL, updated_at = ?1
             WHERE state IN ('preparing', 'retrying', 'running')
               AND session_id NOT IN (SELECT value FROM json_each(?2))"
        ))
        .bind::<diesel::sql_types::BigInt, _>(now)
        .bind::<diesel::sql_types::Text, _>(serde_json::to_string(&leased)?)
        .execute(&mut *self.conn())?;
        transaction.commit()?;
        self.recover_terminal_usage(held)?;
        let failed = chat_turns::table
            .filter(chat_turns::state.eq("failed"))
            .filter(chat_turns::recovery_action.is_not_null())
            .filter(chat_turns::recovered_by_turn_id.is_null())
            .order(chat_turns::created_at.asc())
            .select(rows::ChatTurnRow::as_select())
            .load(&mut *self.conn())?
            .into_iter()
            .map(StoredChatTurn::from);
        if include_existing_failures {
            Ok(failed.collect())
        } else {
            Ok(failed
                .filter(|turn| newly_reconciled.contains(&turn.id))
                .collect())
        }
    }

    pub fn list_chat_messages(&self, session_id: &str) -> Result<Vec<StoredChatMessage>> {
        self.list_chat_messages_since(session_id, i64::MIN)
    }

    pub fn unconfirmed_chat_replies(
        &self,
        session_id: &str,
    ) -> Result<std::collections::HashSet<String>> {
        use schema::chat_turns;
        Ok(chat_turns::table
            .filter(chat_turns::session_id.eq(session_id))
            .filter(chat_turns::state.ne("completed"))
            .filter(chat_turns::delivery_state.ne("accepted"))
            .select(chat_turns::assistant_message_id)
            .load::<String>(&mut *self.conn())?
            .into_iter()
            .collect())
    }

    pub fn list_chat_messages_since(
        &self,
        session_id: &str,
        since: i64,
    ) -> Result<Vec<StoredChatMessage>> {
        Ok(diesel::sql_query(
            // rowid tiebreak: a user message and its reply can share a millisecond.
            "SELECT * FROM chat_messages
             WHERE session_id = ?1 AND created_at >= ?2 ORDER BY created_at ASC, rowid ASC",
        )
        .bind::<diesel::sql_types::Text, _>(session_id)
        .bind::<diesel::sql_types::BigInt, _>(since)
        .load::<rows::ChatMessageRow>(&mut *self.conn())?
        .into_iter()
        .map(StoredChatMessage::from)
        .collect())
    }

    pub fn has_chat_messages(&self, session_id: &str) -> Result<bool> {
        use schema::chat_messages;
        Ok(diesel::select(diesel::dsl::exists(
            chat_messages::table.filter(chat_messages::session_id.eq(session_id)),
        ))
        .get_result(&mut *self.conn())?)
    }

    pub fn chat_message_ids_with_prefix(&self, hex: &str) -> Result<Vec<String>> {
        use schema::chat_messages;
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(Vec::new());
        }
        Ok(chat_messages::table
            .filter(diesel::dsl::sql::<Bool>("id GLOB ").bind::<Text, _>(format!("msg_{hex}*")))
            .select(chat_messages::id)
            .limit(2)
            .load(&mut *self.conn())?)
    }

    pub fn get_chat_message(&self, id: &str) -> Result<Option<StoredChatMessage>> {
        use schema::chat_messages;
        Ok(chat_messages::table
            .find(id)
            .select(rows::ChatMessageRow::as_select())
            .first(&mut *self.conn())
            .optional()?
            .map(StoredChatMessage::from))
    }

    pub fn overleaf_link(&self, project_id: &str, tex_path: &str) -> Result<Option<OverleafLink>> {
        use schema::overleaf_links as o;
        let row: Option<(String, String, String, serde_json::Value, String)> = o::table
            .filter(o::project_id.eq(project_id))
            .filter(o::tex_path.eq(tex_path))
            .select((o::overleaf_project_id, o::host, o::head, o::baseline, o::root))
            .first(&mut *self.conn())
            .optional()?;
        Ok(row.map(
            |(overleaf_project_id, host, head, baseline, root)| OverleafLink {
                overleaf_project_id,
                host,
                head,
                root,
                baseline: serde_json::from_value(baseline).unwrap_or_default(),
            },
        ))
    }

    pub fn set_overleaf_link(
        &self,
        project_id: &str,
        tex_path: &str,
        link: &OverleafLink,
    ) -> Result<()> {
        use diesel::upsert::excluded;
        use schema::overleaf_links as o;
        diesel::insert_into(o::table)
            .values((
                o::project_id.eq(project_id),
                o::tex_path.eq(tex_path),
                o::overleaf_project_id.eq(&link.overleaf_project_id),
                o::host.eq(&link.host),
                o::head.eq(&link.head),
                o::baseline.eq(serde_json::to_value(&link.baseline)?),
                o::root.eq(&link.root),
            ))
            .on_conflict((o::project_id, o::tex_path))
            .do_update()
            .set((
                o::overleaf_project_id.eq(excluded(o::overleaf_project_id)),
                o::host.eq(excluded(o::host)),
                o::head.eq(excluded(o::head)),
                o::baseline.eq(excluded(o::baseline)),
                o::root.eq(excluded(o::root)),
            ))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn clear_overleaf_link(&self, project_id: &str, tex_path: &str) -> Result<()> {
        use schema::overleaf_links as o;
        diesel::delete(
            o::table
                .filter(o::project_id.eq(project_id))
                .filter(o::tex_path.eq(tex_path)),
        )
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn upsert_ssh_host_test(&self, t: &SshHostTest) -> Result<()> {
        use diesel::upsert::excluded;
        use schema::hosts as h;
        diesel::insert_into(h::table)
            .values((
                h::alias.eq(&t.host),
                h::reachable.eq(t.reachable),
                h::tools_found.eq(t.tools_found),
                h::missing_tools.eq(t.missing_tools.join(",")),
                h::test_error.eq(t.error.as_deref()),
                h::tested_at.eq(t.tested_at),
            ))
            .on_conflict(h::alias)
            .do_update()
            .set((
                h::reachable.eq(excluded(h::reachable)),
                h::tools_found.eq(excluded(h::tools_found)),
                h::missing_tools.eq(excluded(h::missing_tools)),
                h::test_error.eq(excluded(h::test_error)),
                h::tested_at.eq(excluded(h::tested_at)),
            ))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn list_ssh_host_tests(&self) -> Result<Vec<SshHostTest>> {
        use schema::hosts as h;
        let rows: Vec<(String, bool, bool, String, Option<String>, i64)> = h::table
            .filter(h::tested_at.is_not_null())
            .select((
                h::alias,
                h::reachable.assume_not_null(),
                h::tools_found.assume_not_null(),
                h::missing_tools.assume_not_null(),
                h::test_error,
                h::tested_at.assume_not_null(),
            ))
            .load(&mut *self.conn())?;
        Ok(rows
            .into_iter()
            .map(
                |(host, reachable, tools_found, missing_tools, error, tested_at)| SshHostTest {
                    host,
                    reachable,
                    tools_found,
                    missing_tools: missing_tools
                        .split(',')
                        .filter(|tool| !tool.is_empty())
                        .map(str::to_string)
                        .collect(),
                    error,
                    tested_at,
                },
            )
            .collect())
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
    fn from_json(value: serde_json::Value) -> Result<Self> {
        #[derive(Deserialize)]
        struct Stored {
            name: String,
            path: String,
            requested_at: i64,
            proposal_id: Option<String>,
            scratch: Option<bool>,
        }
        let stored: Stored = serde_json::from_value(value)
            .context("internal: a chat's pending project move in the store is malformed")?;
        Ok(Self {
            name: stored.name,
            path: stored.path,
            proposal: stored.proposal_id,
            requested_at: stored.requested_at,
            scratch: stored.scratch,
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

fn write_turn_checkpoint(
    conn: &mut SqliteConnection,
    checkpoint: TurnCheckpointWrite<'_>,
) -> Result<()> {
    use schema::chat_turns;
    match checkpoint {
        TurnCheckpointWrite::Keep => {}
        TurnCheckpointWrite::Set {
            turn_id,
            keep_id,
            offset,
            state_json,
        } => {
            diesel::update(chat_turns::table.find(turn_id))
                .set((
                    chat_turns::checkpoint_keep_id.eq(keep_id),
                    chat_turns::checkpoint_offset.eq(offset as i64),
                    chat_turns::checkpoint_state.eq(jsonb(state_json)?),
                    chat_turns::checkpoint_updated_at.eq(now_ms()),
                ))
                .execute(conn)?;
        }
        TurnCheckpointWrite::Clear { turn_id } => {
            diesel::update(chat_turns::table.find(turn_id))
                .set((
                    chat_turns::checkpoint_keep_id.eq(None::<String>),
                    chat_turns::checkpoint_offset.eq(None::<i64>),
                    chat_turns::checkpoint_state.eq(None::<serde_json::Value>),
                    chat_turns::checkpoint_updated_at.eq(None::<i64>),
                ))
                .execute(conn)?;
        }
    }
    Ok(())
}

fn upsert_chat_message_with(conn: &mut SqliteConnection, m: &StoredChatMessage) -> Result<()> {
    diesel::sql_query(
        "INSERT INTO chat_messages
                 (id, session_id, role, parts_json, created_at, parent_id,
                  base_native_session_id, result_native_session_id, completed_at, native_harness,
                  result_native_message_id)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9,
                     COALESCE(?10, (SELECT harness FROM chat_sessions WHERE id = ?2
                         AND (?7 IS NOT NULL OR ?8 IS NOT NULL))), ?11
             WHERE EXISTS (SELECT 1 FROM chat_sessions WHERE id = ?2)
             ON CONFLICT(id) DO UPDATE SET
                 parts_json = excluded.parts_json,
                 completed_at = COALESCE(excluded.completed_at, completed_at),
                 result_native_session_id = COALESCE(
                     excluded.result_native_session_id, result_native_session_id),
                 result_native_message_id = COALESCE(
                     excluded.result_native_message_id, result_native_message_id),
                 native_harness = COALESCE(excluded.native_harness, native_harness)",
    )
    .bind::<Text, _>(&m.id)
    .bind::<Text, _>(&m.session_id)
    .bind::<Text, _>(&m.role)
    .bind::<Jsonb, _>(jsonb(&m.parts_json)?)
    .bind::<BigInt, _>(m.created_at)
    .bind::<Nullable<Text>, _>(m.parent_id.as_deref())
    .bind::<Nullable<Text>, _>(m.base_native_session_id.as_deref())
    .bind::<Nullable<Text>, _>(m.result_native_session_id.as_deref())
    .bind::<Nullable<BigInt>, _>(m.completed_at)
    .bind::<Nullable<Text>, _>(m.native_harness.as_deref())
    .bind::<Nullable<Text>, _>(m.result_native_message_id.as_deref())
    .execute(conn)?;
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

#[derive(QueryableByName)]
#[diesel(table_name = schema::chat_queued_messages, check_for_backend(diesel::sqlite::Sqlite))]
struct QueuedChatMessageRow {
    id: String,
    session_id: String,
    client_turn_id: String,
    request_hash: String,
    payload_json: serde_json::Value,
    created_at: i64,
}

impl From<QueuedChatMessageRow> for StoredQueuedChatMessage {
    fn from(row: QueuedChatMessageRow) -> Self {
        Self {
            id: row.id,
            session_id: row.session_id,
            client_turn_id: row.client_turn_id,
            request_hash: row.request_hash,
            payload_json: row.payload_json.to_string(),
            created_at: row.created_at,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatTurnAdmission {
    Inserted,
    Existing(Box<StoredChatTurn>),
    Conflict,
}


const TOP_LEVEL_CHATS: &str = "side_parent_session_id IS NULL
     AND delegate_parent_id IS NULL
     AND id NOT IN (SELECT session_id FROM swarm_members)
     AND id NOT IN (SELECT companion_session_id FROM swarms WHERE companion_session_id IS NOT NULL)";

#[derive(QueryableByName)]
struct ChatIdRow {
    #[diesel(sql_type = Text)]
    id: String,
}

const RUN_NOTICE_RETRY_WINDOW_MS: i64 = 24 * 60 * 60 * 1000;

impl Store {
    pub(crate) fn engine_host_auth(
        &self,
        alias: &str,
    ) -> Result<crate::engine::transport::AuthState> {
        use schema::hosts as h;
        let auth: Option<Option<serde_json::Value>> = h::table
            .find(alias)
            .select(h::auth)
            .first(&mut *self.conn())
            .optional()?;
        Ok(auth
            .flatten()
            .map(serde_json::from_value)
            .transpose()?
            .unwrap_or_default())
    }

    pub(crate) fn save_engine_host_auth(
        &self,
        alias: &str,
        state: &crate::engine::transport::AuthState,
    ) -> Result<()> {
        use diesel::upsert::excluded;
        use schema::hosts as h;
        diesel::insert_into(h::table)
            .values((h::alias.eq(alias), h::auth.eq(serde_json::to_value(state)?)))
            .on_conflict(h::alias)
            .do_update()
            .set(h::auth.eq(excluded(h::auth)))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn engine_hosts(
        &self,
    ) -> Result<Vec<(String, String, crate::engine::transport::HostState)>> {
        use schema::host_roots as r;
        let roots: Vec<(String, String)> = r::table
            .filter(r::state.is_not_null())
            .order((r::alias, r::root))
            .select((r::alias, r::root))
            .load(&mut *self.conn())?;
        roots
            .into_iter()
            .map(|(alias, root)| {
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
        use schema::host_roots as r;
        let state: Option<Option<serde_json::Value>> = r::table
            .find((alias, root))
            .select(r::state)
            .first(&mut *self.conn())
            .optional()?;
        Ok(state.flatten().map(serde_json::from_value).transpose()?)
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
        let tx = self.begin_immediate()?;
        {
            use diesel::upsert::excluded;
            use schema::{host_roots as r, hosts as h};
            let mut conn = self.conn();
            diesel::insert_into(h::table)
                .values(h::alias.eq(alias))
                .on_conflict_do_nothing()
                .execute(&mut *conn)?;
            diesel::insert_into(r::table)
                .values((r::alias.eq(alias), r::root.eq(root), r::state.eq(json)))
                .on_conflict((r::alias, r::root))
                .do_update()
                .set(r::state.eq(excluded(r::state)))
                .execute(&mut *conn)?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn forget_engine_host(&self, alias: &str) -> Result<()> {
        use schema::{host_roots as r, hosts as h};
        let tx = self.begin_immediate()?;
        {
            let mut conn = self.conn();
            diesel::update(r::table.filter(r::alias.eq(alias)))
                .set(r::state.eq(None::<serde_json::Value>))
                .execute(&mut *conn)?;
            diesel::delete(
                r::table
                    .filter(r::alias.eq(alias))
                    .filter(r::sweep_due_at.is_null()),
            )
            .execute(&mut *conn)?;
            diesel::update(h::table.find(alias))
                .set(h::auth.eq(None::<serde_json::Value>))
                .execute(&mut *conn)?;
            diesel::delete(
                h::table
                    .filter(h::alias.eq(alias))
                    .filter(h::tested_at.is_null())
                    .filter(diesel::dsl::not(diesel::dsl::exists(
                        r::table.filter(r::alias.eq(alias)),
                    ))),
            )
            .execute(&mut *conn)?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn insert_submitting_run(&self, run: SubmittingRun<'_>) -> Result<()> {
        let backend_json = crate::engine::handle::backend_json(run.id, None, run.metadata)?;
        diesel::insert_into(schema::runs::table)
            .values((
                schema::runs::id.eq(run.id),
                schema::runs::experiment_id.eq(run.experiment_id),
                schema::runs::project_id.eq(run.project_id),
                schema::runs::status.eq("submitting"),
                schema::runs::backend_json.eq(jsonb(&backend_json)?),
                schema::runs::command.eq(run.command),
                schema::runs::created_at.eq(run.created_at),
                schema::runs::updated_at.eq(run.created_at),
                schema::runs::commit_sha.eq(run.commit_sha),
                schema::runs::chat_session_id.eq(run.chat_session_id),
                schema::runs::spec_digest.eq(run.spec_digest),
                schema::runs::launch_spec.eq(serde_json::to_value(run.launch)?),
                schema::runs::monitor_config_json.eq(jsonb_opt(run.monitor_config)?),
            ))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub(crate) fn run_monitor_config(&self, run_id: &str) -> Result<Option<String>> {
        let config: Option<Option<serde_json::Value>> = schema::runs::table
            .find(run_id)
            .select(schema::runs::monitor_config_json)
            .first(&mut *self.conn())
            .optional()?;
        Ok(json_text(config.flatten()))
    }

    pub fn engine_run_state(&self, run_id: &str) -> Result<Option<EngineRunState>> {
        use schema::runs as r;
        type Row = (
            Option<serde_json::Value>,
            Option<String>,
            i64,
            Option<serde_json::Value>,
            Option<i64>,
            Option<serde_json::Value>,
            Option<serde_json::Value>,
            Option<serde_json::Value>,
            Option<i64>,
            String,
            Option<String>,
        );

        fn json<T: serde::de::DeserializeOwned>(
            value: Option<serde_json::Value>,
        ) -> Result<Option<T>> {
            Ok(value.map(serde_json::from_value).transpose()?)
        }

        let row: Option<Row> = r::table
            .find(run_id)
            .select((
                r::contact,
                r::spec_digest,
                r::submission_attempt,
                r::submission_fence,
                r::cancel_accepted_at,
                r::launch_spec,
                r::notify_cursor,
                r::cancel_unconfirmed,
                r::started_at,
                r::status,
                r::waiting_reason,
            ))
            .first(&mut *self.conn())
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
            status,
            waiting_reason,
        )) = row
        else {
            return Ok(None);
        };
        let submission_attempt = u32::try_from(submission_attempt).with_context(|| {
            format!("Run {run_id}'s submission attempt {submission_attempt} is out of range")
        })?;
        Ok(Some(EngineRunState {
            started_at,
            contact: json(contact)?.unwrap_or(Contact::Live),
            cancel_unconfirmed: json(cancel_unconfirmed)?,
            waiting_reason: waiting_reason
                .filter(|_| matches!(status.as_str(), "submitting" | "starting")),
            spec_digest,
            submission_attempt,
            submission_fence: json(fence)?,
            cancel_accepted_at,
            launch: json(launch)?,
            notify_cursor: json(notify)?,
        }))
    }

    pub fn set_notify_cursor(&self, run_id: &str, cursor: &NotifyCursor) -> Result<()> {
        use schema::runs as r;
        diesel::update(r::table.find(run_id))
            .set(r::notify_cursor.eq(serde_json::to_value(cursor)?))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn last_notice_at(&self, run_id: &str, kind: &str) -> Result<Option<i64>> {
        use schema::run_notices as n;
        Ok(n::table
            .filter(n::run_id.eq(run_id))
            .filter(n::kind.eq(kind))
            .select(diesel::dsl::max(n::created_at))
            .first(&mut *self.conn())?)
    }

    pub fn set_run_contact(&self, run_id: &str, contact: &Contact) -> Result<bool> {
        use schema::runs as r;
        let json = match contact {
            Contact::Live => None,
            _ => Some(serde_json::to_value(contact)?),
        };
        Ok(diesel::update(r::table.find(run_id))
            .set(r::contact.eq(json))
            .execute(&mut *self.conn())?
            == 1)
    }

    pub fn set_submission_fence(
        &self,
        run_id: &str,
        attempt: u32,
        fence: &SubmissionFence,
    ) -> Result<bool> {
        use schema::runs as r;
        Ok(diesel::update(
            r::table
                .filter(r::id.eq(run_id))
                .filter(r::status.eq("submitting"))
                .filter(r::submission_attempt.eq(i64::from(attempt)))
                .filter(r::submission_fence.is_null())
                .filter(r::cancel_accepted_at.is_null()),
        )
        .set(r::submission_fence.eq(serde_json::to_value(fence)?))
        .execute(&mut *self.conn())?
            == 1)
    }

    pub fn clear_submission_fence(&self, run_id: &str, attempt: u32) -> Result<bool> {
        use schema::runs as r;
        Ok(diesel::update(
            r::table
                .filter(r::id.eq(run_id))
                .filter(r::status.eq("submitting"))
                .filter(r::submission_attempt.eq(i64::from(attempt))),
        )
        .set(r::submission_fence.eq(None::<serde_json::Value>))
        .execute(&mut *self.conn())?
            == 1)
    }

    pub fn advance_submission_attempt(&self, run_id: &str, attempt: u32) -> Result<bool> {
        use schema::runs as r;
        Ok(diesel::update(
            r::table
                .filter(r::id.eq(run_id))
                .filter(r::status.eq("submitting"))
                .filter(r::submission_attempt.eq(i64::from(attempt)))
                .filter(r::submission_attempt.lt(i64::from(u32::MAX)))
                .filter(r::cancel_accepted_at.is_null()),
        )
        .set((
            r::submission_attempt.eq(r::submission_attempt + 1),
            r::submission_fence.eq(None::<serde_json::Value>),
        ))
        .execute(&mut *self.conn())?
            == 1)
    }

    pub fn record_run_handle(
        &self,
        run_id: &str,
        attempt: u32,
        handle: &crate::engine::handle::Handle,
    ) -> Result<bool> {
        use diesel::sql_types::{BigInt, Jsonb, Text};
        let tx = self.begin_immediate()?;
        let run = self
            .get_run(run_id)?
            .ok_or_else(|| anyhow!("Run {run_id} not found"))?;
        let metadata = crate::jobs::BackendDescriptor::parse(&run.backend_json)?;
        let json = crate::engine::handle::backend_json(run_id, Some(handle), &metadata)?;
        let changed = diesel::sql_query(
            "UPDATE runs SET backend_json = ?3,
               status = CASE WHEN status = 'submitting' THEN 'starting' ELSE status END,
               updated_at = ?4
             WHERE id = ?1 AND submission_attempt = ?2 AND submission_fence IS NOT NULL
               AND json_extract(backend_json, '$.handle') IS NULL
               AND (status = 'submitting' OR
                 (status IN ('done','failed','cancelled','lost') AND contact IS NOT NULL))",
        )
        .bind::<Text, _>(run_id)
        .bind::<BigInt, _>(i64::from(attempt))
        .bind::<Jsonb, _>(jsonb(&json)?)
        .bind::<BigInt, _>(now_ms())
        .execute(&mut *self.conn())?;
        if changed == 1
            && crate::engine::Phase::parse(&run.status)
                .is_some_and(crate::engine::Phase::is_terminal)
        {
            self.queue_log_collection(run_id)?;
            self.queue_signal_collection(run_id)?;
        }
        tx.commit()?;
        Ok(changed == 1)
    }

    pub fn record_submitter(
        &self,
        run_id: &str,
        attempt: u32,
        fence: &SubmissionFence,
    ) -> Result<bool> {
        use schema::runs as r;
        Ok(diesel::update(
            r::table
                .filter(r::id.eq(run_id))
                .filter(r::status.eq("submitting"))
                .filter(r::submission_attempt.eq(i64::from(attempt)))
                .filter(r::submission_fence.is_not_null()),
        )
        .set(r::submission_fence.eq(serde_json::to_value(fence)?))
        .execute(&mut *self.conn())?
            == 1)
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
        use diesel::sql_types::{BigInt, Nullable, Text};
        let changed = diesel::sql_query(
            "UPDATE runs SET status = ?3, updated_at = ?4, ended_at = COALESCE(?5, ended_at),
                             exit_code = COALESCE(?6, exit_code),
                             started_at = COALESCE(started_at, ?7)
             WHERE id = ?1 AND status = ?2",
        )
        .bind::<Text, _>(run_id)
        .bind::<Text, _>(from)
        .bind::<Text, _>(to)
        .bind::<BigInt, _>(now_ms())
        .bind::<Nullable<BigInt>, _>(ended_at)
        .bind::<Nullable<BigInt>, _>(exit_code)
        .bind::<Nullable<BigInt>, _>(started_at)
        .execute(&mut *self.conn())?
            == 1;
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
        use schema::run_notices as n;
        let dedupe = self.outage_dedupe(run_id, chat, ATTENTION)?;
        let mut conn = self.conn();
        let withdrawn = diesel::delete(
            n::table
                .filter(n::run_id.eq(run_id))
                .filter(n::chat_session_id.eq(chat))
                .filter(n::kind.ne("flag_wake"))
                .filter(n::dedupe.eq(&dedupe))
                .filter(n::client_turn_id.is_null()),
        )
        .execute(&mut *conn)?;
        diesel::sql_query(
            "UPDATE run_notices SET dedupe = 'retired:' || client_turn_id || ':' || dedupe
             WHERE run_id = ?1 AND chat_session_id = ?2 AND dedupe = ?3 AND retired_at IS NOT NULL
               AND kind != 'flag_wake'",
        )
        .bind::<diesel::sql_types::Text, _>(run_id)
        .bind::<diesel::sql_types::Text, _>(chat)
        .bind::<diesel::sql_types::Text, _>(&dedupe)
        .execute(&mut *conn)?;
        Ok(withdrawn == 0
            && diesel::select(diesel::dsl::exists(
                n::table
                    .filter(n::run_id.eq(run_id))
                    .filter(n::chat_session_id.eq(chat))
                    .filter(n::kind.ne("flag_wake"))
                    .filter(n::dedupe.eq(&dedupe)),
            ))
            .get_result::<bool>(&mut *conn)?)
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
        use diesel::sql_types::{BigInt, Jsonb, Nullable, Text};

        #[derive(QueryableByName)]
        struct Accepted {
            #[diesel(sql_type = BigInt)]
            cancel_accepted_at: i64,
        }

        let now = now_ms();
        let stop = stop.map(serde_json::to_value).transpose()?;
        let accepted = diesel::sql_query(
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
        )
        .bind::<Text, _>(run_id)
        .bind::<BigInt, _>(now)
        .bind::<Nullable<Text>, _>(reason)
        .bind::<Nullable<Jsonb>, _>(stop)
        .get_result::<Accepted>(&mut *self.conn())
        .optional()?;
        Ok(accepted.map(|row| row.cancel_accepted_at))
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
        let contact: Option<Option<serde_json::Value>> = schema::runs::table
            .filter(schema::runs::id.eq(run_id))
            .filter(schema::runs::status.eq("running"))
            .filter(schema::runs::cancel_requested.eq(false))
            .filter(schema::runs::cancel_accepted_at.is_null())
            .select(schema::runs::contact)
            .first(&mut *self.conn())
            .optional()?;
        let Some(contact) = contact else {
            return Ok(None);
        };
        if contact
            .map(serde_json::from_value::<Contact>)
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
        diesel::update(schema::runs::table.find(run_id))
            .set(schema::runs::monitor_state.eq(serde_json::Value::Object(state)))
            .execute(&mut *self.conn())?;
        self.append_flags(flags, now)?;
        tx.commit()?;
        Ok(accepted)
    }

    pub(crate) fn record_revision(&self, run_id: &str, turn: &str) -> Result<()> {
        use diesel::sql_types::{BigInt, Jsonb, Text};
        let tx = self.begin_immediate()?;
        let now = now_ms();
        let body = serde_json::json!({"turnId": turn});
        diesel::sql_query(
            "INSERT INTO run_monitor_events (run_id, seq, kind, created_at, body_json)
             VALUES (?1, (SELECT COALESCE(MAX(seq), 0) + 1 FROM run_monitor_events WHERE run_id = ?1),
                     'revision', ?2, ?3)",
        )
        .bind::<Text, _>(run_id)
        .bind::<BigInt, _>(now)
        .bind::<Jsonb, _>(body)
        .execute(&mut *self.conn())?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn run_revising(&self, run: &StoredRun) -> Result<bool> {
        use diesel::sql_types::{BigInt, Bool, Text};
        use schema::run_monitor_events as e;

        #[derive(QueryableByName)]
        struct Revising {
            #[diesel(sql_type = Bool)]
            revising: bool,
        }

        if run.status != "cancelled" {
            return Ok(false);
        }
        let revision: Option<serde_json::Value> = e::table
            .filter(e::run_id.eq(&run.id))
            .filter(e::kind.eq("revision"))
            .order(e::seq.desc())
            .select(e::body_json)
            .first(&mut *self.conn())
            .optional()?;
        let Some(revision) = revision else {
            return Ok(false);
        };
        let turn = revision["turnId"].as_str().unwrap_or_default();
        Ok(diesel::sql_query(
            "SELECT EXISTS(SELECT 1 FROM chat_turns WHERE id = ?1
                             AND state IN ('preparing', 'retrying', 'running'))
                    AND NOT EXISTS(SELECT 1 FROM runs WHERE experiment_id = ?2 AND id != ?3
                                     AND created_at >= ?4) AS revising",
        )
        .bind::<Text, _>(turn)
        .bind::<Text, _>(&run.experiment_id)
        .bind::<Text, _>(&run.id)
        .bind::<BigInt, _>(run.created_at)
        .get_result::<Revising>(&mut *self.conn())?
        .revising)
    }

    pub(crate) fn active_chat_turn(&self, chat: &str) -> Result<Option<String>> {
        use schema::chat_turns as t;
        Ok(t::table
            .filter(t::session_id.eq(chat))
            .filter(t::state.eq_any(["preparing", "retrying", "running"]))
            .order(t::created_at.desc())
            .select(t::id)
            .first(&mut *self.conn())
            .optional()?)
    }

    pub(crate) fn run_stop(&self, run_id: &str) -> Result<Option<StopContext>> {
        use schema::runs as r;
        let row: Option<(Option<serde_json::Value>, Option<i64>)> = r::table
            .find(run_id)
            .select((r::stop_context_json, r::cancel_accepted_at))
            .first(&mut *self.conn())
            .optional()?;
        let Some((Some(value), at)) = row else {
            return Ok(None);
        };
        let mut stop: StopContext = serde_json::from_value(value)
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
        use diesel::sql_types::{BigInt, Text};
        diesel::sql_query(
            "INSERT INTO chat_runs (chat_session_id, run_id, subscribed_at)
             SELECT ?2, ?1, ?3
             WHERE EXISTS (SELECT 1 FROM runs WHERE id = ?1)
               AND EXISTS (SELECT 1 FROM chat_sessions WHERE id = ?2)
             ON CONFLICT(chat_session_id, run_id) DO UPDATE SET
               subscribed_at = COALESCE(chat_runs.subscribed_at, excluded.subscribed_at)",
        )
        .bind::<Text, _>(run_id)
        .bind::<Text, _>(chat_session_id)
        .bind::<BigInt, _>(created_at)
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn run_subscribers(&self, run_id: &str) -> Result<Vec<String>> {
        #[derive(QueryableByName)]
        struct Subscriber {
            #[diesel(sql_type = diesel::sql_types::Text)]
            chat_session_id: String,
        }

        let rows = diesel::sql_query(
            "SELECT chat_session_id FROM runs WHERE id = ?1 AND chat_session_id IS NOT NULL
             UNION SELECT chat_session_id FROM chat_runs
                   WHERE run_id = ?1 AND subscribed_at IS NOT NULL
             ORDER BY chat_session_id",
        )
        .bind::<diesel::sql_types::Text, _>(run_id)
        .load::<Subscriber>(&mut *self.conn())?;
        Ok(rows.into_iter().map(|row| row.chat_session_id).collect())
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
        use diesel::sql_types::{BigInt, Text};
        Ok(diesel::sql_query(
            "INSERT INTO run_notices (run_id, chat_session_id, kind, dedupe, body, created_at)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6 WHERE NOT EXISTS (
                SELECT 1 FROM run_notices WHERE run_id = ?1 AND chat_session_id = ?2
                  AND kind <> 'flag_wake' AND dedupe = 'chat-done'
             ) AND EXISTS (SELECT 1 FROM runs WHERE id = ?1)
               AND EXISTS (SELECT 1 FROM chat_sessions WHERE id = ?2)
             ON CONFLICT(run_id, chat_session_id, flag_id, dedupe) DO NOTHING",
        )
        .bind::<Text, _>(run_id)
        .bind::<Text, _>(chat_session_id)
        .bind::<Text, _>(kind)
        .bind::<Text, _>(dedupe)
        .bind::<Text, _>(body)
        .bind::<BigInt, _>(created_at)
        .execute(&mut *self.conn())?
            == 1)
    }

    pub(crate) fn dismiss_run_notices(&self, run_id: &str, chat: &str, now: i64) -> Result<()> {
        use diesel::sql_types::{BigInt, Text};
        use schema::run_notices as n;
        let tx = self.begin_immediate()?;
        {
            let mut conn = self.conn();
            diesel::sql_query(
                "INSERT INTO run_notices (run_id, chat_session_id, kind, dedupe, body, created_at, delivered_at)
                 SELECT ?1, ?2, 'chat-done', 'chat-done', '', ?3, ?3
                 WHERE EXISTS (SELECT 1 FROM runs WHERE id = ?1)
                   AND EXISTS (SELECT 1 FROM chat_sessions WHERE id = ?2)
                 ON CONFLICT(run_id, chat_session_id, flag_id, dedupe) DO NOTHING",
            )
            .bind::<Text, _>(run_id)
            .bind::<Text, _>(chat)
            .bind::<BigInt, _>(now)
            .execute(&mut *conn)?;
            diesel::delete(
                n::table
                    .filter(n::run_id.eq(run_id))
                    .filter(n::chat_session_id.eq(chat))
                    .filter(n::kind.ne("flag_wake"))
                    .filter(n::delivered_at.is_null())
                    .filter(n::client_turn_id.is_null()),
            )
            .execute(&mut *conn)?;
            diesel::update(
                n::table
                    .filter(n::run_id.eq(run_id))
                    .filter(n::chat_session_id.eq(chat))
                    .filter(n::kind.ne("flag_wake"))
                    .filter(n::delivered_at.is_null())
                    .filter(n::retired_at.is_null()),
            )
            .set((
                n::retired_at.eq(now),
                n::next_delivery_at.eq(None::<i64>),
                n::delivery_error.eq(None::<String>),
            ))
            .execute(&mut *conn)?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn result_read_by_agent(&self, run_id: &str, chat: &str, now: i64) -> Result<bool> {
        use diesel::sql_types::{BigInt, Text};
        Ok(diesel::sql_query(
            "UPDATE run_notices SET delivered_at = ?3, next_delivery_at = NULL
             WHERE run_id = ?1 AND chat_session_id = ?2 AND kind = ?4 AND delivered_at IS NULL
               AND client_turn_id IS NULL AND retired_at IS NULL
               AND EXISTS (SELECT 1 FROM runs WHERE id = ?1
                           AND status IN ('done', 'failed', 'cancelled', 'lost'))",
        )
        .bind::<Text, _>(run_id)
        .bind::<Text, _>(chat)
        .bind::<BigInt, _>(now)
        .bind::<Text, _>(TERMINAL)
        .execute(&mut *self.conn())?
            > 0)
    }

    pub(crate) fn queue_cancel_settled_notice(
        &self,
        run_id: &str,
        chat: &str,
        now: i64,
    ) -> Result<bool> {
        use schema::run_notices as n;
        let notified: bool = diesel::select(diesel::dsl::exists(
            n::table
                .filter(n::run_id.eq(run_id))
                .filter(n::chat_session_id.eq(chat))
                .filter(n::kind.eq(TERMINAL)),
        ))
        .get_result(&mut *self.conn())?;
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
        #[derive(QueryableByName)]
        struct Session {
            #[diesel(sql_type = diesel::sql_types::Text)]
            chat_session_id: String,
        }

        let rows = diesel::sql_query(format!(
            "SELECT DISTINCT n.chat_session_id FROM run_notices n
             WHERE {PENDING_NOTICE}
               AND (n.next_delivery_at IS NULL OR n.next_delivery_at <= ?1)
             ORDER BY n.chat_session_id"
        ))
        .bind::<diesel::sql_types::BigInt, _>(now_ms())
        .load::<Session>(&mut *self.conn())?;
        Ok(rows.into_iter().map(|row| row.chat_session_id).collect())
    }

    pub fn record_run_notice_failure(
        &self,
        chat: &str,
        client_turn_id: &str,
        reason: &str,
        permanent: bool,
        now: i64,
    ) -> Result<Option<i64>> {
        use schema::run_notices as n;
        let tx = self.begin_immediate()?;
        let prior: Option<(i64, Option<i64>)> = n::table
            .filter(n::chat_session_id.eq(chat))
            .filter(n::client_turn_id.eq(client_turn_id))
            .filter(n::delivered_at.is_null())
            .filter(n::retired_at.is_null())
            .select((n::delivery_failures, n::first_failure_at))
            .first(&mut *self.conn())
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
        diesel::update(
            n::table
                .filter(n::chat_session_id.eq(chat))
                .filter(n::client_turn_id.eq(client_turn_id))
                .filter(n::delivered_at.is_null())
                .filter(n::retired_at.is_null()),
        )
        .set((
            n::delivery_failures.eq(failures + 1),
            n::first_failure_at.eq(first),
            n::next_delivery_at.eq(next),
            n::delivery_error.eq(&reason),
            n::retired_at.eq(retired),
        ))
        .execute(&mut *self.conn())?;
        tx.commit()?;
        Ok(Some(failures + 1))
    }

    pub(crate) fn run_notice_error(&self, run_id: &str) -> Result<Option<String>> {
        use schema::run_notices as n;
        let error: Option<Option<String>> = n::table
            .filter(n::run_id.eq(run_id))
            .filter(n::retired_at.is_not_null())
            .filter(n::delivery_error.is_not_null())
            .order((n::retired_at.desc(), n::id.desc()))
            .select(n::delivery_error)
            .first(&mut *self.conn())
            .optional()?;
        Ok(error.flatten())
    }

    pub fn expire_run_notice_batches(&self, now: i64) -> Result<()> {
        use diesel::sql_types::BigInt;
        diesel::sql_query(
            "UPDATE run_notices SET retired_at = ?1, next_delivery_at = NULL,
             delivery_error = 'Retry window expired after 24 hours: ' || delivery_error
             WHERE delivered_at IS NULL AND retired_at IS NULL
             AND first_failure_at <= ?1 - ?2",
        )
        .bind::<BigInt, _>(now)
        .bind::<BigInt, _>(RUN_NOTICE_RETRY_WINDOW_MS)
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn run_notice_batch(&self, chat_session_id: &str) -> Result<Vec<RunNotice>> {
        self.run_notice_batch_at(chat_session_id, now_ms())
    }

    pub fn run_notice_batch_at(&self, chat_session_id: &str, now: i64) -> Result<Vec<RunNotice>> {
        use diesel::sql_types::{BigInt, Bool, Nullable, Text};
        use schema::run_notices as n;

        #[derive(QueryableByName)]
        struct Next {
            #[diesel(sql_type = Bool)]
            is_flag: bool,
            #[diesel(sql_type = Nullable<Text>)]
            client_turn_id: Option<String>,
        }

        let tx = self.begin_immediate()?;
        self.expire_run_notice_batches(now)?;
        self.retire_unadmitted_flag_wakes(now)?;
        let next = diesel::sql_query(format!(
            "SELECT is_flag, client_turn_id FROM (
                 SELECT n.kind = 'flag_wake' AS is_flag, n.client_turn_id, n.created_at, n.id,
                        ROW_NUMBER() OVER (
                            PARTITION BY n.kind = 'flag_wake' ORDER BY n.client_turn_id IS NULL, n.id
                        ) AS oldest
                 FROM run_notices n
                 WHERE n.chat_session_id = ?1 AND {PENDING_NOTICE}
                   AND (n.next_delivery_at IS NULL OR n.next_delivery_at <= ?2)
             ) WHERE oldest = 1
             ORDER BY client_turn_id IS NULL, created_at, id, is_flag LIMIT 1"
        ))
        .bind::<Text, _>(chat_session_id)
        .bind::<BigInt, _>(now)
        .get_result::<Next>(&mut *self.conn())
        .optional()?;
        let Some(Next {
            is_flag,
            client_turn_id: assigned,
        }) = next
        else {
            tx.commit()?;
            return Ok(Vec::new());
        };
        let client_turn_id = match assigned {
            Some(id) => id,
            None => {
                let prefix = if is_flag {
                    FLAG_WAKE_TURN
                } else {
                    RUN_NOTICE_TURN
                };
                let id = format!("{prefix}{}", uuid::Uuid::new_v4());
                diesel::sql_query(format!(
                    "UPDATE run_notices SET client_turn_id = ?2 WHERE id IN (
                         SELECT n.id FROM run_notices n WHERE n.chat_session_id = ?1
                           AND (n.kind = 'flag_wake') = ?3 AND n.client_turn_id IS NULL
                           AND {PENDING_NOTICE}
                     )"
                ))
                .bind::<Text, _>(chat_session_id)
                .bind::<Text, _>(&id)
                .bind::<Bool, _>(is_flag)
                .execute(&mut *self.conn())?;
                id
            }
        };
        let notices = {
            let mut query = n::table
                .filter(n::chat_session_id.eq(chat_session_id))
                .filter(n::client_turn_id.eq(&client_turn_id))
                .filter(n::delivered_at.is_null())
                .into_boxed();
            if is_flag {
                query = query.filter(n::retired_at.is_null());
            }
            let rows: Vec<(i64, String, String, String, String, String, i64, String)> = query
                .order(n::id)
                .select((
                    n::id,
                    n::run_id,
                    n::chat_session_id,
                    n::kind,
                    n::dedupe,
                    n::body,
                    n::created_at,
                    n::client_turn_id.assume_not_null(),
                ))
                .load(&mut *self.conn())?;
            rows.into_iter()
                .map(
                    |(id, run_id, chat_session_id, kind, dedupe, body, created_at, client_turn_id)| {
                        RunNotice {
                            id,
                            run_id,
                            chat_session_id,
                            kind: if is_flag { WATCH_FLAG.to_owned() } else { kind },
                            dedupe,
                            body,
                            created_at,
                            client_turn_id,
                        }
                    },
                )
                .collect::<Vec<_>>()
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
        use schema::run_notices as n;
        diesel::update(
            n::table
                .filter(n::chat_session_id.eq(chat_session_id))
                .filter(n::client_turn_id.eq(client_turn_id))
                .filter(n::delivered_at.is_null()),
        )
        .set((
            n::delivered_at.eq(delivered_at),
            n::next_delivery_at.eq(None::<i64>),
        ))
        .execute(&mut *self.conn())?;
        Ok(())
    }

    fn acknowledge_covered_signal_notice(&self, notice: &RunNotice, cause: &str) -> Result<bool> {
        use diesel::sql_types::{BigInt, Text};
        let details = RunNotice::terminal_signal_details(&notice.run_id, cause);
        Ok(diesel::sql_query(
            "UPDATE run_notices AS pending SET delivered_at = ?2, next_delivery_at = NULL
             WHERE pending.id = ?1 AND pending.delivered_at IS NULL AND pending.kind <> 'flag_wake'
               AND NOT EXISTS (
                   SELECT 1 FROM chat_turns t WHERE t.session_id = pending.chat_session_id
                     AND t.client_turn_id = pending.client_turn_id
               )
               AND EXISTS (
                   SELECT 1 FROM run_notices n JOIN chat_turns t
                     ON t.session_id = n.chat_session_id AND t.client_turn_id = n.client_turn_id
                   WHERE n.run_id = pending.run_id AND n.chat_session_id = pending.chat_session_id
                     AND n.kind <> 'flag_wake' AND n.dedupe = 'terminal' AND t.delivery_state = 'accepted'
                     AND instr(t.prepared_input, ?3) > 0
               )",
        )
        .bind::<BigInt, _>(notice.id)
        .bind::<BigInt, _>(now_ms())
        .bind::<Text, _>(format!("{SIGNAL_AVAILABILITY_PREFIX}{details}"))
        .execute(&mut *self.conn())?
            == 1)
    }

    pub fn outage_dedupe(&self, run_id: &str, chat: &str, kind: &str) -> Result<String> {
        use schema::run_notices as n;
        let generation: i64 = n::table
            .filter(n::run_id.eq(run_id))
            .filter(n::chat_session_id.eq(chat))
            .filter(n::kind.eq(RECOVERED))
            .count()
            .get_result(&mut *self.conn())?;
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
     OR contact ->> '$.type' = 'stopping')";

const OPEN_FLAG: &str = "(f.kind = 'flag' AND r.cancel_requested = 0
     AND NOT EXISTS (SELECT 1 FROM run_monitor_events c WHERE c.run_id = r.id AND c.kind = 'choice'
                     AND json_extract(c.body_json, '$.flagId') = json_extract(f.body_json, '$.id')
                     AND json_extract(c.body_json, '$.c') IN ('keep', 'stop')))";

/// Finds open cards through `idx_chat_messages_prompts` first, so the branch walk runs only for a
/// chat that has one; the `instr` must match the index's condition for the index to apply.
const AWAITING_INPUT_SQL: &str = "WITH RECURSIVE open_cards(id) AS (
        SELECT m.id FROM chat_messages m, json_each(m.parts_json) p
        WHERE m.session_id = ?1 AND instr(m.parts_json, 'prompt') > 0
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
     SELECT EXISTS (SELECT 1 FROM active WHERE id IN open_cards) AS awaiting";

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
             UNION SELECT s.chat_session_id, s.run_id FROM chat_runs s
                   WHERE s.subscribed_at IS NOT NULL
                     AND s.run_id IN (SELECT id FROM runs WHERE {UNSETTLED_RUN})
             UNION SELECT r.chat_session_id, r.id FROM run_monitor_events f
                   JOIN runs r ON r.id = f.run_id
                   WHERE r.chat_session_id IS NOT NULL AND {OPEN_FLAG}
             UNION SELECT s.chat_session_id, s.run_id FROM run_monitor_events f
                   JOIN runs r ON r.id = f.run_id
                   JOIN chat_runs s ON s.run_id = r.id AND s.subscribed_at IS NOT NULL
                   WHERE {OPEN_FLAG}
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
         SELECT a.chat, COALESCE(e.title, e.slug) AS experiment_name,
                COALESCE(e.slug, r.experiment_id) AS experiment_slug,
                (SELECT COUNT(*) FROM runs o WHERE o.experiment_id = r.experiment_id
                    AND (o.created_at, o.id) <= (r.created_at, r.id)) AS run_no,
                (SELECT COUNT(*) FROM runs o WHERE o.experiment_id = r.experiment_id) AS run_count,
                r.id, r.experiment_id, r.project_id, r.status, r.backend_json, r.command,
                r.created_at, r.updated_at, r.ended_at, r.exit_code, r.commit_sha,
                CASE WHEN r.status IN ('failed', 'lost') THEN r.result_markdown END
                    AS result_markdown,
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
          OR EXISTS (SELECT 1 FROM chat_runs sub
                     WHERE sub.run_id = {run}.id AND sub.chat_session_id = {chat}
                       AND sub.subscribed_at IS NOT NULL))"
    )
}

fn kept(run: &str, chat: &str) -> String {
    format!(
        "({followed}
          AND NOT EXISTS (SELECT 1 FROM chat_runs d
                          WHERE d.run_id = {run}.id AND d.chat_session_id = {chat}
                            AND d.dismissed)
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

fn project_found(id: &str, changed: usize) -> Result<()> {
    if changed == 0 {
        return Err(anyhow!("Project {id} was not found."));
    }
    Ok(())
}

fn insert_local_project(conn: &mut SqliteConnection, p: &LocalProject) -> Result<()> {
    diesel::insert_into(schema::local_projects::table)
        .values(rows::NewProject::from(p))
        .execute(conn)?;
    Ok(())
}

#[derive(QueryableByName)]
struct Holds {
    #[diesel(sql_type = diesel::sql_types::Bool)]
    holds: bool,
}

#[derive(QueryableByName)]
struct JobRun {
    #[diesel(sql_type = diesel::sql_types::Text)]
    run_id: String,
}

#[derive(QueryableByName)]
struct JobAttempts {
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    attempts: i64,
}

#[derive(Insertable)]
#[diesel(table_name = schema::runs)]
struct NewRun<'a> {
    id: &'a str,
    experiment_id: &'a str,
    project_id: &'a str,
    status: &'a str,
    backend_json: serde_json::Value,
    command: &'a str,
    created_at: i64,
    updated_at: i64,
    ended_at: Option<i64>,
    exit_code: Option<i64>,
    commit_sha: Option<&'a str>,
    result_markdown: Option<&'a str>,
    cancel_requested: bool,
    chat_session_id: Option<&'a str>,
}

impl<'a> NewRun<'a> {
    fn from_stored(run: &'a StoredRun) -> Result<Self> {
        Ok(Self {
            id: &run.id,
            experiment_id: &run.experiment_id,
            project_id: &run.project_id,
            status: &run.status,
            backend_json: jsonb(&run.backend_json)?,
            command: &run.command,
            created_at: run.created_at,
            updated_at: run.updated_at,
            ended_at: run.ended_at,
            exit_code: run.exit_code,
            commit_sha: run.commit_sha.as_deref(),
            result_markdown: run.result_markdown.as_deref(),
            cancel_requested: run.cancel_requested,
            chat_session_id: run.chat_session_id.as_deref(),
        })
    }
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
