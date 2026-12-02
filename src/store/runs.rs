use super::*;

/// A locally tracked run. `backend_json` stores the backend descriptor used by
/// the detached supervisor.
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
    /// Unix millis.
    pub created_at: i64,
    pub updated_at: i64,
    pub ended_at: Option<i64>,
    pub exit_code: Option<i64>,
    pub commit_sha: Option<String>,
    pub result_markdown: Option<String>,
    /// Cancel intent polled by the detached supervisor.
    pub cancel_requested: bool,
    pub cancel_reason: Option<String>,
    /// The `orx up` chat session that launched this run, when it was started by
    /// an agent harness child (which exports `ORX_CHAT_SESSION_ID`). `None` for
    /// CLI-launched runs. This records attribution; wake-ups are
    /// separately and explicitly registered in `chat_run_wakeups`.
    pub chat_session_id: Option<String>,
}

/// The descriptor a run shows, without secrets. An engine run reads as the 0.2.x descriptor of
/// what it launched: its OpenResearch box's own, else the fields its launch intent decided.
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
        // A box's descriptor keeps where it runs, not what was rented; the launch says that.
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

/// Run lifecycle: active states can finish once; terminal outcomes never change.
/// Both status updates and submission upserts enforce these transitions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunStatus {
    /// Submitted to the backend; not yet observed running.
    Starting,
    /// The backend has confirmed the job is under way.
    Running,
    /// Terminal: the job ran to completion with a successful exit.
    Done,
    /// Terminal: the job errored, or was never observed as launched.
    Failed,
    /// Terminal: cancellation was requested and honored.
    Cancelled,
    /// Terminal: the rental ended before its execution outcome could be retrieved.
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

    /// Parses the stored/wire vocabulary. `None` for anything else — callers
    /// that only need "is this finished" should prefer [`is_terminal_status`],
    /// which treats an unrecognized string the same as a non-terminal one.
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

    /// A run in a terminal state is finished and will never change again.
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

/// What quitting `orx up` does to a pending run.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum AfterQuit {
    /// Already finished; only its result has not reached a chat.
    Reports,
    /// Its machine or service finishes it and keeps the outcome.
    Continues,
    /// Runs on this machine, or only the engine stops its sandbox or collects its outcome, so the app won't quit.
    NeedsApp,
}

/// A chat with a turn in flight.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PendingAgent {
    pub project_id: String,
    pub project: Option<String>,
    pub session_id: String,
    /// The chat a side chat branched from, which is where it opens.
    pub side_parent_id: Option<String>,
    pub harness: String,
    pub title: Option<String>,
    /// Its kept agent goes on with the turn after a restart into an update; a quit still stops it.
    pub resumes_after_restart: bool,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PendingRun {
    pub project_id: String,
    pub project: Option<String>,
    pub experiment_id: String,
    pub run_id: String,
    /// The chat its result goes to.
    pub session_id: Option<String>,
    /// The experiment's title, as the dashboard names it.
    pub name: String,
    /// The backend kind, such as `modal_job`.
    pub backend: Option<String>,
    pub after_quit: AfterQuit,
}

/// Chats with a turn in flight, and runs unfinished or with a result no chat has received.
/// A desktop window reads it from `GET /api/pending-work` of servers newer than itself.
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

/// Whether a stored run status string denotes a finished run. An unrecognized
/// string is treated as non-terminal (the conservative choice: it keeps a run
/// visible as active rather than silently dropping it from "in flight" views).
pub fn is_terminal_status(status: &str) -> bool {
    RunStatus::parse(status).is_some_and(RunStatus::is_terminal)
}

#[derive(Debug, PartialEq, Eq)]
pub enum RunDismissal {
    Dismissed,
    NotAssociated,
    Refused(&'static str),
}

pub struct StoredChatShownRun {
    pub session_id: String,
    pub run: StoredRun,
    pub experiment_name: Option<String>,
    pub experiment_slug: String,
    pub run_no: i64,
    pub run_count: i64,
}

pub(super) const SELECT_RUN: &str =
    "SELECT id, experiment_id, project_id, status, backend_json, command,
                                 created_at, updated_at, ended_at, exit_code,
                                 commit_sha, result_markdown, cancel_requested,
                                 chat_session_id, cancel_reason FROM runs";

/// A run whose line stays whatever was dismissed: in flight, or with processes not known gone.
pub(super) const UNSETTLED_RUN: &str = "(status NOT IN ('done', 'failed', 'cancelled', 'lost')
     OR cancel_unconfirmed IS NOT NULL
     OR CASE WHEN json_valid(contact) THEN json_extract(contact, '$.type') END = 'stopping')";

/// Run `r`'s flag `f` that no one has kept going or stopped on: it waits for someone, ended or not.
const OPEN_FLAG: &str = "(f.kind = 'flag' AND r.cancel_requested = 0
     AND NOT EXISTS (SELECT 1 FROM run_monitor_events c WHERE c.run_id = r.id AND c.kind = 'choice'
                     AND json_extract(c.body_json, '$.flagId') = json_extract(f.body_json, '$.id')
                     AND json_extract(c.body_json, '$.c') IN ('keep', 'stop')))";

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

/// Whether `run` is in `chat`: launched there or followed from it.
fn followed(run: &str, chat: &str) -> String {
    format!(
        "({run}.chat_session_id = {chat}
          OR EXISTS (SELECT 1 FROM run_subscriptions sub
                     WHERE sub.run_id = {run}.id AND sub.chat_session_id = {chat}))"
    )
}

/// Whether an ended `run` stays shown in `chat`: it is in the chat, not dismissed there, and no
/// newer run of its experiment in the chat superseded it.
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

/// The chat turn `run` was launched in: the chat's last turn to start before it. Null for a run
/// launched outside any turn of the chat, which is launched with no other.
fn launched_in(chat: &str, run: &str) -> String {
    format!(
        "(SELECT MAX(t.created_at) FROM chat_turns t
          WHERE t.session_id = {chat} AND t.created_at <= {run}.created_at)"
    )
}

pub(super) fn row_to_run(
    row: &rusqlite::Row<'_>,
) -> std::result::Result<StoredRun, rusqlite::Error> {
    row_to_run_at(row, 0)
}

/// A [`SELECT_RUN`] row whose columns start at `first`.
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

impl Store {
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
            // chat_session_id is deliberately absent from the DO UPDATE SET:
            // run ownership is immutable, so a later status upsert never
            // rewrites (or clears) the session that launched the run.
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
        // Late submission handles must survive even when their status update is stale.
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

    /// Atomically apply a legal transition; false leaves the outcome untouched.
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

    /// The newest run a chat launched, so its sidebar card can still say how it ended.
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

    /// Newest first (creation time).
    pub fn list_runs(&self, limit: usize) -> Result<Vec<StoredRun>> {
        let mut stmt = self
            .conn
            .prepare(&format!("{SELECT_RUN} ORDER BY created_at DESC LIMIT ?1"))?;
        let rows = stmt.query_map(params![limit as i64], row_to_run)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// What quitting would interrupt or leave unreported, given the chats with a turn in this process.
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

        // A run under a detached supervisor is finished by it, whatever its backend.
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

    /// Runs or local processes that prevent moving their working directory.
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

    /// Runs the engine may act on: in flight, or terminal with a kill still pending.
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

    /// The active runs each chat launched or subscribed to.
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

    /// The runs each chat shows above its composer: live ones, ones with a flag no one settled, and
    /// ended ones until a turn completes after the one that carried their terminal notice (the notice is marked delivered only after
    /// that turn is accepted, so its time is no anchor). Costs what is live and unanswered, not history.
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

    /// First requester wins; true when this call set the cancel intent.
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

    /// Update only the run's backend descriptor — for a supervisor learning
    /// more about its job mid-flight (e.g. the openresearch box's SSH
    /// endpoint) without clobbering status/markdown/cancel state.
    /// The descriptor an orx 0.2 launch wrote beside the store in case SQLite refused it.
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
}
