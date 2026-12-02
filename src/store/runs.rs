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
    #[cfg(test)]
    const ALL: [RunStatus; 6] = [
        Self::Starting,
        Self::Running,
        Self::Done,
        Self::Failed,
        Self::Cancelled,
        Self::Lost,
    ];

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

    /// What a 0.2.x CLI does when its supervisor spawn fails; the reason stays.
    #[cfg(test)]
    pub fn withdraw_cancel(&self, run_id: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE runs SET cancel_requested = 0, updated_at = ?2 WHERE id = ?1",
            params![run_id, now_ms()],
        )?;
        Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::*;

    #[test]
    fn a_failed_statement_rolls_back_the_preceding_write() {
        let dir = crate::local::git::TemporaryDirectory::new("orx-statement-rollback").unwrap();
        let store = Store::open_at(dir.path().to_path_buf()).unwrap();
        let other = Store::open_at_with_move_lock(
            dir.path().to_path_buf(),
            dir.path().join(".orx-data-dir-move.lock"),
            Duration::ZERO,
        )
        .unwrap();
        let run = run_fixture("run", "running", None);
        let write = || -> Result<()> {
            let tx = store.begin_immediate()?;
            store.upsert_run(&run)?;
            tx.execute("UPDATE runs SET nonexistent = 1", [])?;
            tx.commit()?;
            Ok(())
        };
        let error = write().unwrap_err();
        assert!(format!("{error:#}").contains("no such column: nonexistent"));
        assert!(store.get_run(&run.id).unwrap().is_none());
        other.upsert_run(&run).unwrap();
    }

    #[test]
    fn pending_runs_say_what_quitting_does_to_them() {
        let dir = std::env::temp_dir().join(format!("orx-pending-{}", uuid::Uuid::new_v4()));
        let store = Store::open_at(dir.clone()).unwrap();
        let engine = |kind: &str| Some(serde_json::json!({ "kind": kind }).to_string());
        let handle = r#"{"kind":"engine","handle":{"type":"Local","dir":"/run"}}"#;
        let runs = [
            (
                "a",
                "running",
                handle,
                engine("local_job"),
                AfterQuit::NeedsApp,
            ),
            (
                "b",
                "running",
                handle,
                engine("tinker_job"),
                AfterQuit::NeedsApp,
            ),
            (
                "c",
                "starting",
                handle,
                engine("vercel_job"),
                AfterQuit::NeedsApp,
            ),
            (
                "d",
                "running",
                handle,
                engine("openresearch_job"),
                AfterQuit::NeedsApp,
            ),
            (
                "e",
                "submitting",
                r#"{"kind":"engine"}"#,
                engine("hf_job"),
                AfterQuit::Continues,
            ),
            (
                "f",
                "running",
                handle,
                engine("ssh_job"),
                AfterQuit::Continues,
            ),
            // Detached supervisors from 0.2.x outlive the app and finish these themselves.
            (
                "g",
                "running",
                r#"{"kind":"vercel_job","jobId":"box"}"#,
                None,
                AfterQuit::Continues,
            ),
            (
                "h",
                "running",
                r#"{"kind":"engine","handle":{"type":"Legacy","descriptor":{"kind":"openresearch_job"}}}"#,
                engine("openresearch_job"),
                AfterQuit::Continues,
            ),
            (
                "i",
                "running",
                r#"{"kind":"local_job","jobId":"1"}"#,
                None,
                AfterQuit::NeedsApp,
            ),
        ];
        for (index, (id, status, backend, launch, _)) in runs.iter().enumerate() {
            store
                .conn
                .execute(
                    "INSERT INTO runs (id, experiment_id, project_id, status, backend_json, launch_spec, created_at, updated_at)
                     VALUES (?1, 'experiment', 'project', ?2, ?3, ?4, ?5, 1)",
                    params![id, status, backend, launch, index as i64],
                )
                .unwrap();
        }
        store
            .conn
            .execute(
                "INSERT INTO runs (id, experiment_id, project_id, status, backend_json, created_at, updated_at)
                 VALUES ('finished', 'experiment', 'project', 'done', '{\"kind\":\"engine\"}', 99, 1)",
                [],
            )
            .unwrap();

        let pending = store.pending_work(&[]).unwrap();
        assert!(pending.agents.is_empty());
        assert!(pending.blocks_quit());
        let fates = pending
            .runs
            .into_iter()
            .map(|run| (run.run_id, run.after_quit));
        let expected = runs
            .into_iter()
            .map(|(id, .., fate)| (id.to_string(), fate));
        assert!(fates.eq(expected));
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn pending_work_names_each_chat_and_run_and_where_it_opens() {
        let dir = std::env::temp_dir().join(format!("orx-pending-{}", uuid::Uuid::new_v4()));
        let store = Store::open_at(dir.clone()).unwrap();
        store
            .conn
            .execute_batch(
                "INSERT INTO local_projects (id, name, slug, github_owner, github_repo, repo_path, created_at, updated_at)
                 VALUES ('project', 'Scaling laws', 'scaling', '', '', '/repo', 1, 1);
                 INSERT INTO chat_sessions (id, project_id, harness, title, created_at, updated_at)
                 VALUES ('chat', 'project', 'codex', 'Tune the schedule', 1, 1),
                        ('side', 'project', 'claude-code', '  ', 1, 2),
                        ('idle', 'project', 'codex', 'Done', 1, 3);
                 UPDATE chat_sessions SET side_parent_session_id = 'chat' WHERE id = 'side';
                 INSERT INTO local_experiments (id, project_id, slug, branch_name, title, run_command,
                                                created_at, updated_at, chat_session_id)
                 VALUES ('experiment', 'project', 'lr-sweep', 'b', '', 'python train.py', 1, 1, 'chat');
                 INSERT INTO runs (id, experiment_id, project_id, status, backend_json, created_at, updated_at)
                 VALUES ('run', 'experiment', 'project', 'running', '{\"kind\":\"modal_job\"}', 1, 1);",
            )
            .unwrap();

        let working = ["chat".to_string(), "side".to_string()];
        let pending = store.pending_work(&working).unwrap();
        assert_eq!(
            pending.agents,
            [
                PendingAgent {
                    project_id: "project".into(),
                    project: Some("Scaling laws".into()),
                    session_id: "side".into(),
                    side_parent_id: Some("chat".into()),
                    harness: "claude-code".into(),
                    title: None,
                    resumes_after_restart: false,
                },
                PendingAgent {
                    project_id: "project".into(),
                    project: Some("Scaling laws".into()),
                    session_id: "chat".into(),
                    side_parent_id: None,
                    harness: "codex".into(),
                    title: Some("Tune the schedule".into()),
                    resumes_after_restart: false,
                },
            ]
        );
        assert_eq!(
            pending.runs,
            [PendingRun {
                project_id: "project".into(),
                project: Some("Scaling laws".into()),
                experiment_id: "experiment".into(),
                run_id: "run".into(),
                session_id: Some("chat".into()),
                name: "lr-sweep".into(),
                backend: Some("modal_job".into()),
                after_quit: AfterQuit::Continues,
            }]
        );
        assert!(!pending.blocks_quit());
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_rented_box_keeps_the_gpu_it_was_launched_with() {
        let launch = LaunchSpec {
            kind: "openresearch_job".into(),
            target: Some("org".into()),
            options: serde_json::json!({"flavor": "l40s", "timeout_seconds": 7200}),
        };
        let stored = r#"{"kind":"engine","jobId":"box","handle":{"type":"OpenResearch","descriptor":{"kind":"openresearch_job","namespace":"org","jobId":"box","sshHost":"10.0.0.1"}}}"#;
        let public = public_backend(stored, Some(&launch)).unwrap();
        assert_eq!(public["kind"], "openresearch_job");
        assert_eq!(public["flavor"], "l40s");
        assert_eq!(public["sshHost"], "10.0.0.1");
        let unlaunched = public_backend(r#"{"kind":"engine"}"#, Some(&launch)).unwrap();
        assert_eq!(unlaunched["kind"], "openresearch_job");
        assert_eq!(unlaunched["flavor"], "l40s");
    }

    #[test]
    fn an_engine_slurm_run_reads_as_the_descriptor_exp_status_shows() {
        let launch = LaunchSpec {
            kind: "slurm_job".into(),
            target: Some("login".into()),
            options: serde_json::json!({
                "timeout_seconds": 3600,
                "directives": {"cpus-per-task": "4", "mem": "32G", "ntasks": "1"},
            }),
        };
        let stored = r#"{"kind":"engine","jobId":"7","handle":{"type":"Slurm","host":"login","root":"~/.orx/engine","job":"7"}}"#;
        let public = public_backend(stored, Some(&launch)).unwrap();
        let descriptor = crate::jobs::BackendDescriptor::parse(&public.to_string()).unwrap();
        assert_eq!(descriptor.kind, "slurm_job");
        assert_eq!(descriptor.slurm_ref().unwrap(), ("login", "7"));
        assert_eq!(descriptor.timeout_secs, Some(3600));
        assert_eq!(
            crate::local::slurm::status_resources(&descriptor),
            "requested cpus 4  mem 32G"
        );
        assert_eq!(public_backend(stored, None).unwrap()["kind"], "engine");
    }

    /// An ended run in `chat` whose terminal notice was carried by `turn` (if any) and delivered at `delivered_at`.
    fn ended_run_with_notice(
        store: &Store,
        chat: &str,
        id: &str,
        turn: Option<&str>,
        delivered_at: Option<i64>,
    ) {
        let mut run = run_fixture(id, "done", Some(chat));
        run.experiment_id = format!("exp_{id}");
        store.upsert_run(&run).unwrap();
        store
            .insert_run_notice(id, chat, TERMINAL, TERMINAL, "finished", 1)
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE run_notices SET delivered_at = ?2, client_turn_id = ?3 WHERE run_id = ?1",
                params![id, delivered_at, turn.map(|turn| format!("{chat}:{turn}"))],
            )
            .unwrap();
    }

    /// A turn of `chat` begun at `created_at` that is now `state` as of `updated_at`.
    fn chat_turn(
        store: &Store,
        chat: &str,
        id: &str,
        state: &str,
        created_at: i64,
        updated_at: i64,
    ) {
        let mut turn = chat_turn_fixture(&format!("{chat}:{id}"), &format!("{chat}:{id}"));
        turn.session_id = chat.into();
        store.admit_chat_turn(None, &turn).unwrap();
        store
            .conn
            .execute(
                "UPDATE chat_turns SET state = ?2, created_at = ?3, updated_at = ?4 WHERE id = ?1",
                params![turn.id, state, created_at, updated_at],
            )
            .unwrap();
    }

    #[test]
    fn shown_runs_wait_for_the_notices_reply_across_restart() {
        for outcome in ["completed", "failed", "interrupted"] {
            let dir =
                std::env::temp_dir().join(format!("orx-store-shown-{}", uuid::Uuid::new_v4()));
            let store = Store::open_at(dir.clone()).unwrap();
            store
                .create_chat_session(&chat_session_fixture("chat_1"))
                .unwrap();
            store
                .create_chat_session(&chat_session_fixture("watcher"))
                .unwrap();
            let mut run = run_fixture("r1", "running", Some("chat_1"));
            store.upsert_run(&run).unwrap();
            store.subscribe_run("r1", "watcher", 1).unwrap();
            assert_eq!(store.chat_shown_runs().unwrap().len(), 2);
            run.status = "done".into();
            run.ended_at = Some(10);
            store.upsert_run(&run).unwrap();
            assert!(store.chat_active_runs().unwrap().is_empty());
            for chat in ["chat_1", "watcher"] {
                store
                    .insert_run_notice("r1", chat, TERMINAL, TERMINAL, "finished", 10)
                    .unwrap();
            }
            let notices = store.run_notice_batch_at("chat_1", 11).unwrap();
            let client = &notices[0].client_turn_id;
            let turn = chat_turn_fixture("result", client);
            store.admit_chat_turn(None, &turn).unwrap();
            store
                .mark_run_notice_batch_delivered("chat_1", client, 11)
                .unwrap();
            assert_eq!(
                store.chat_shown_runs().unwrap().len(),
                2,
                "accepted is not completed"
            );
            drop(store);
            let store = Store::open_at(dir.clone()).unwrap();
            assert_eq!(store.chat_shown_runs().unwrap().len(), 2);
            match outcome {
                "completed" => {
                    store.complete_chat_turn(&turn.id).unwrap();
                }
                "failed" => {
                    store
                        .fail_chat_turn(&turn.id, "accepted", "agent", "failed", None)
                        .unwrap();
                }
                _ => store.interrupt_chat_turn(&turn.id).unwrap(),
            }
            let rows = store.chat_shown_runs().unwrap();
            assert_eq!(rows.len(), if outcome == "completed" { 1 } else { 2 });
            assert!(
                rows.iter().any(|row| row.session_id == "watcher"),
                "each chat needs its own reply"
            );
            drop(store);
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn a_flag_raised_after_the_reply_brings_an_ended_run_back_until_someone_settles_it() {
        let dir = std::env::temp_dir().join(format!("orx-store-shown-{}", uuid::Uuid::new_v4()));
        let store = Store::open_at(dir.clone()).unwrap();
        store
            .create_chat_session(&chat_session_fixture("chat"))
            .unwrap();
        ended_run_with_notice(&store, "chat", "r1", Some("result"), Some(20));
        chat_turn(&store, "chat", "result", "completed", 15, 30);
        assert!(
            shown_ids(&store, "chat").is_empty(),
            "the reply answered it"
        );

        let flag = NewFlag {
            run_id: "r1".into(),
            body: serde_json::json!({"id": "f1", "source": "look", "text": "correct 0"}),
            wakes: Vec::new(),
            noted: Vec::new(),
            only_if_clear: true,
        };
        store.raise_flags(&[flag], 40).unwrap();
        assert_eq!(shown_ids(&store, "chat"), ["r1"]);

        let keep = FlagChoice {
            run_id: "r1".into(),
            body: serde_json::json!({"flagId": "f1", "c": "keep", "by": "user"}),
            wakes: Vec::new(),
        };
        store.record_flag_choices(&[keep], None, 50).unwrap();
        assert!(
            shown_ids(&store, "chat").is_empty(),
            "a kept flag lets it go"
        );
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_ended_run_leaves_once_a_reply_completes_after_its_notice() {
        let dir = std::env::temp_dir().join(format!("orx-store-shown-{}", uuid::Uuid::new_v4()));
        let store = Store::open_at(dir.clone()).unwrap();
        for chat in [
            "own_reply",
            "own_reply_marked_late",
            "reply_before_delivery",
            "turn_running",
            "failed_then_continue",
            "failed_then_unrelated",
            "failed_only",
            "message_outside_a_turn",
            "not_delivered",
            "retired",
            "retired_then_continue",
            "retired_recovery_running",
            "retired_retried",
            "retired_retry_running",
            "retired_then_unrelated",
            "attention_notice",
            "batch",
            "legacy_answered",
            "legacy_unanswered",
        ] {
            store
                .create_chat_session(&chat_session_fixture(chat))
                .unwrap();
        }
        ended_run_with_notice(&store, "own_reply", "own_reply", Some("t1"), Some(11));
        chat_turn(&store, "own_reply", "t1", "completed", 10, 12);

        // The turn that carried the notice can finish before the notice is marked delivered.
        ended_run_with_notice(
            &store,
            "own_reply_marked_late",
            "late",
            Some("t1"),
            Some(13),
        );
        chat_turn(&store, "own_reply_marked_late", "t1", "completed", 10, 12);

        ended_run_with_notice(&store, "reply_before_delivery", "before", None, Some(11));
        chat_turn(&store, "reply_before_delivery", "t0", "completed", 3, 5);

        ended_run_with_notice(&store, "turn_running", "running", Some("t1"), Some(11));
        chat_turn(&store, "turn_running", "t1", "running", 10, 12);

        ended_run_with_notice(
            &store,
            "failed_then_continue",
            "continued",
            Some("t1"),
            Some(11),
        );
        chat_turn(&store, "failed_then_continue", "t1", "failed", 10, 12);
        assert_eq!(shown_ids(&store, "failed_then_continue"), ["continued"]);
        chat_turn(
            &store,
            "failed_then_continue",
            "recovery",
            "completed",
            15,
            20,
        );

        ended_run_with_notice(
            &store,
            "failed_then_unrelated",
            "unrelated",
            Some("t1"),
            Some(11),
        );
        chat_turn(&store, "failed_then_unrelated", "t1", "failed", 10, 12);
        chat_turn(
            &store,
            "failed_then_unrelated",
            "later",
            "completed",
            29,
            30,
        );

        ended_run_with_notice(&store, "failed_only", "failed_only", Some("t1"), Some(11));
        chat_turn(&store, "failed_only", "t1", "failed", 10, 12);

        // A completed assistant message that no turn produced, such as a compaction marker, is no reply.
        ended_run_with_notice(
            &store,
            "message_outside_a_turn",
            "marker",
            Some("t1"),
            Some(11),
        );
        chat_turn(
            &store,
            "message_outside_a_turn",
            "t1",
            "interrupted",
            10,
            12,
        );
        store
            .upsert_chat_message(&StoredChatMessage {
                id: "marker".into(),
                session_id: "message_outside_a_turn".into(),
                role: "assistant".into(),
                parts_json: "[]".into(),
                created_at: 20,
                completed_at: Some(21),
                parent_id: None,
                base_native_session_id: None,
                result_native_session_id: None,
                result_native_message_id: None,
                native_harness: None,
            })
            .unwrap();

        ended_run_with_notice(&store, "not_delivered", "undelivered", None, None);
        chat_turn(&store, "not_delivered", "t0", "completed", 98, 99);

        ended_run_with_notice(&store, "retired", "retired", None, None);
        store
            .conn
            .execute("UPDATE run_notices SET retired_at = 2", [])
            .unwrap();
        chat_turn(&store, "retired", "t0", "completed", 98, 99);

        // A crashed agent leaves the notice undelivered and retired; Continue gives the agent the notice again.
        for (chat, recovery) in [
            ("retired_then_continue", "completed"),
            ("retired_recovery_running", "running"),
        ] {
            ended_run_with_notice(&store, chat, chat, Some("t1"), None);
            store
                .conn
                .execute(
                    "UPDATE run_notices SET retired_at = 2 WHERE run_id = ?1",
                    [chat],
                )
                .unwrap();
            chat_turn(&store, chat, "t1", "failed", 10, 12);
            chat_turn(&store, chat, "recovery", recovery, 15, 20);
            store
                .conn
                .execute(
                    "UPDATE chat_turns SET recovered_by_turn_id = ?2 WHERE id = ?1",
                    params![format!("{chat}:t1"), format!("{chat}:recovery")],
                )
                .unwrap();
        }

        // Retry reuses the turn that carried the notice instead of starting a recovery turn.
        for (chat, retry) in [
            ("retired_retried", "completed"),
            ("retired_retry_running", "running"),
        ] {
            ended_run_with_notice(&store, chat, chat, Some("t1"), None);
            store
                .conn
                .execute(
                    "UPDATE run_notices SET retired_at = 2 WHERE run_id = ?1",
                    [chat],
                )
                .unwrap();
            chat_turn(&store, chat, "t1", retry, 10, 20);
        }

        // Only Continue links a later turn to a retired notice; any other reply never saw it.
        ended_run_with_notice(
            &store,
            "retired_then_unrelated",
            "retired_unrelated",
            Some("t1"),
            None,
        );
        store
            .conn
            .execute(
                "UPDATE run_notices SET retired_at = 2 WHERE run_id = 'retired_unrelated'",
                [],
            )
            .unwrap();
        chat_turn(&store, "retired_then_unrelated", "t1", "failed", 10, 12);
        chat_turn(
            &store,
            "retired_then_unrelated",
            "later",
            "completed",
            29,
            30,
        );

        ended_run_with_notice(&store, "attention_notice", "attention", None, None);
        store
            .conn
            .execute(
                "UPDATE run_notices SET kind = ?1 WHERE run_id = 'attention'",
                [ATTENTION],
            )
            .unwrap();

        for id in ["b1", "b2", "b3"] {
            ended_run_with_notice(&store, "batch", id, Some("t1"), Some(11));
        }
        chat_turn(&store, "batch", "t1", "completed", 10, 12);

        // Shaped like v0.2.26 history: delivered with no turn linked to the notice.
        ended_run_with_notice(&store, "legacy_answered", "legacy_a", None, Some(11));
        chat_turn(&store, "legacy_answered", "t0", "completed", 39, 40);
        ended_run_with_notice(&store, "legacy_unanswered", "legacy_u", None, Some(11));
        store
            .upsert_run(&run_fixture("no_notice", "done", Some("legacy_unanswered")))
            .unwrap();

        let shown = |chat: &str| shown_ids(&store, chat);
        assert!(shown("own_reply").is_empty());
        assert!(shown("own_reply_marked_late").is_empty());
        assert_eq!(shown("reply_before_delivery"), ["before"]);
        assert_eq!(shown("turn_running"), ["running"]);
        assert!(shown("failed_then_continue").is_empty());
        assert!(shown("failed_then_unrelated").is_empty());
        assert_eq!(shown("failed_only"), ["failed_only"]);
        assert_eq!(shown("message_outside_a_turn"), ["marker"]);
        assert_eq!(shown("not_delivered"), ["undelivered"]);
        assert_eq!(shown("retired"), ["retired"]);
        assert!(shown("retired_then_continue").is_empty());
        assert_eq!(
            shown("retired_recovery_running"),
            ["retired_recovery_running"]
        );
        assert!(shown("retired_retried").is_empty());
        assert_eq!(shown("retired_retry_running"), ["retired_retry_running"]);
        assert_eq!(shown("retired_then_unrelated"), ["retired_unrelated"]);
        assert!(shown("attention_notice").is_empty());
        assert!(shown("batch").is_empty());
        assert!(shown("legacy_answered").is_empty());
        assert_eq!(shown("legacy_unanswered"), ["legacy_u"]);
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn runs_launched_in_one_turn_stay_shown_together_until_each_is_answered() {
        let dir = std::env::temp_dir().join(format!("orx-store-shown-{}", uuid::Uuid::new_v4()));
        let mut store = Store::open_at(dir.clone()).unwrap();
        store
            .create_chat_session(&chat_session_fixture("chat_1"))
            .unwrap();
        chat_turn(&store, "chat_1", "launch", "completed", 10, 20);
        for (id, at) in [("lr_a", 11), ("lr_b", 12), ("lr_c", 13)] {
            let mut run = run_fixture(id, "running", Some("chat_1"));
            run.experiment_id = format!("exp_{id}");
            run.created_at = at;
            store.upsert_run(&run).unwrap();
        }
        fn answer(store: &Store, id: &str, turn: &str, at: i64) {
            let mut run = store.get_run(id).unwrap().unwrap();
            run.status = "done".into();
            run.ended_at = Some(at);
            store.upsert_run(&run).unwrap();
            store
                .insert_run_notice(id, "chat_1", TERMINAL, TERMINAL, "finished", at)
                .unwrap();
            store
                .conn
                .execute(
                    "UPDATE run_notices SET delivered_at = ?2, client_turn_id = ?3 WHERE run_id = ?1",
                    params![id, at, format!("chat_1:{turn}")],
                )
                .unwrap();
            chat_turn(store, "chat_1", turn, "completed", at, at + 5);
        }

        answer(&store, "lr_a", "result_a", 30);
        assert_eq!(
            shown_ids(&store, "chat_1"),
            ["lr_a", "lr_b", "lr_c"],
            "an answered run stays beside the runs launched with it"
        );
        let mut later = run_fixture("later", "running", Some("chat_1"));
        later.experiment_id = "exp_later".into();
        later.created_at = 31;
        store.upsert_run(&later).unwrap();
        answer(&store, "lr_b", "result_b", 40);
        assert_eq!(
            shown_ids(&store, "chat_1"),
            ["later", "lr_a", "lr_b", "lr_c"]
        );
        store.dismiss_chat_run("chat_1", "lr_a").unwrap();
        assert_eq!(shown_ids(&store, "chat_1"), ["later", "lr_b", "lr_c"]);

        answer(&store, "lr_c", "result_c", 50);
        assert_eq!(
            shown_ids(&store, "chat_1"),
            ["later"],
            "once every result is answered they go, and a run launched later keeps no one"
        );

        store
            .create_chat_session(&chat_session_fixture("chat_2"))
            .unwrap();
        let mut elsewhere = run_fixture("followed", "running", Some("chat_2"));
        elsewhere.experiment_id = "exp_followed".into();
        elsewhere.created_at = 15;
        store.upsert_run(&elsewhere).unwrap();
        store.subscribe_run("followed", "chat_1", 51).unwrap();
        assert_eq!(
            shown_ids(&store, "chat_1"),
            ["followed", "later"],
            "a run the chat only follows brings back none of the chat's answered runs"
        );
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn shown_runs_supersede_per_chat_and_only_ended_runs() {
        let dir = std::env::temp_dir().join(format!("orx-store-shown-{}", uuid::Uuid::new_v4()));
        let store = Store::open_at(dir.clone()).unwrap();
        for chat in ["chat_1", "chat_2", "watcher", "follower"] {
            store
                .create_chat_session(&chat_session_fixture(chat))
                .unwrap();
        }
        store
            .create_local_experiment(&experiment_fixture("exp_1", None))
            .unwrap();
        for (id, status, at) in [
            ("ended", "done", 1),
            ("live", "running", 2),
            ("new", "starting", 3),
        ] {
            let mut run = run_fixture(id, status, Some("chat_1"));
            run.created_at = at;
            store.upsert_run(&run).unwrap();
        }
        store
            .insert_run_notice("ended", "chat_1", TERMINAL, TERMINAL, "finished", 1)
            .unwrap();
        let rows = store.chat_shown_runs().unwrap();
        assert_eq!(
            rows.iter().map(|r| r.run.id.as_str()).collect::<Vec<_>>(),
            ["live", "new"]
        );
        assert_eq!(
            (rows[0].run_no, rows[1].run_no, rows[1].run_count),
            (2, 3, 3)
        );
        assert_eq!(rows[0].experiment_slug, "exp-exp_1");
        store
            .upsert_run(&run_fixture("live", "failed", Some("chat_1")))
            .unwrap();
        store
            .insert_run_notice("live", "chat_1", TERMINAL, TERMINAL, "failed", 2)
            .unwrap();
        assert_eq!(shown_ids(&store, "chat_1"), ["new"]);

        // Another chat, or a watcher of the old run, does not lose its line to a launch it never saw.
        let mut elsewhere = run_fixture("elsewhere", "running", Some("chat_2"));
        elsewhere.created_at = 4;
        store.upsert_run(&elsewhere).unwrap();
        store.subscribe_run("live", "watcher", 5).unwrap();
        store
            .insert_run_notice("live", "watcher", TERMINAL, TERMINAL, "failed", 5)
            .unwrap();
        assert_eq!(shown_ids(&store, "chat_2"), ["elsewhere"]);
        assert_eq!(shown_ids(&store, "watcher"), ["live"]);
        assert_eq!(shown_ids(&store, "chat_1"), ["new"]);

        // A newer run the chat only subscribed to supersedes just the same.
        ended_run_with_notice(&store, "follower", "seen", None, None);
        assert_eq!(shown_ids(&store, "follower"), ["seen"]);
        let mut later = run_fixture("later", "done", None);
        later.experiment_id = "exp_seen".into();
        later.created_at = 9;
        store.upsert_run(&later).unwrap();
        store.subscribe_run("later", "follower", 10).unwrap();
        assert!(shown_ids(&store, "follower").is_empty());
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn processes_not_known_gone_keep_the_line_after_the_reply() {
        let dir = std::env::temp_dir().join(format!("orx-store-shown-{}", uuid::Uuid::new_v4()));
        let store = Store::open_at(dir.clone()).unwrap();
        for chat in ["stopping", "unconfirmed", "watcher"] {
            store
                .create_chat_session(&chat_session_fixture(chat))
                .unwrap();
        }
        for chat in ["stopping", "unconfirmed"] {
            ended_run_with_notice(&store, chat, chat, Some("t1"), Some(11));
        }
        store.subscribe_run("stopping", "watcher", 1).unwrap();
        store
            .insert_run_notice("stopping", "watcher", TERMINAL, TERMINAL, "finished", 1)
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE run_notices SET delivered_at = 11, client_turn_id = 'watcher:t1' WHERE chat_session_id = 'watcher'",
                [],
            )
            .unwrap();
        for chat in ["stopping", "unconfirmed", "watcher"] {
            chat_turn(&store, chat, "t1", "completed", 10, 12);
            assert!(shown_ids(&store, chat).is_empty(), "{chat} was answered");
        }

        store
            .conn
            .execute(
                "UPDATE runs SET status = 'cancelled', contact = ?1 WHERE id = 'stopping'",
                [serde_json::to_string(&Contact::Stopping { since: 1, count: 1 }).unwrap()],
            )
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE runs SET cancel_unconfirmed = '[123]' WHERE id = 'unconfirmed'",
                [],
            )
            .unwrap();
        assert_eq!(shown_ids(&store, "stopping"), ["stopping"]);
        assert_eq!(shown_ids(&store, "unconfirmed"), ["unconfirmed"]);
        assert_eq!(shown_ids(&store, "watcher"), ["stopping"]);

        store
            .conn
            .execute(
                "UPDATE runs SET contact = NULL, cancel_unconfirmed = NULL",
                [],
            )
            .unwrap();
        for chat in ["stopping", "unconfirmed", "watcher"] {
            assert!(shown_ids(&store, chat).is_empty(), "{chat} was settled");
        }
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_run_with_a_contact_that_is_not_json_can_still_be_written_and_shown() {
        let dir = std::env::temp_dir().join(format!("orx-store-shown-{}", uuid::Uuid::new_v4()));
        let store = Store::open_at(dir.clone()).unwrap();
        store
            .create_chat_session(&chat_session_fixture("chat_1"))
            .unwrap();
        ended_run_with_notice(&store, "chat_1", "r1", None, None);
        store
            .conn
            .execute("UPDATE runs SET contact = 'not json' WHERE id = 'r1'", [])
            .unwrap();
        store
            .upsert_run(&run_fixture("r1", "done", Some("chat_1")))
            .unwrap();
        assert_eq!(shown_ids(&store, "chat_1"), ["r1"]);
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_a_lost_run_shows_why_it_ended() {
        let dir = std::env::temp_dir().join(format!("orx-store-shown-{}", uuid::Uuid::new_v4()));
        let store = Store::open_at(dir.clone()).unwrap();
        store
            .create_chat_session(&chat_session_fixture("chat_1"))
            .unwrap();
        for (id, status) in [("lost", "lost"), ("done", "done")] {
            ended_run_with_notice(&store, "chat_1", id, None, None);
            store
                .conn
                .execute(
                    "UPDATE runs SET status = ?2, result_markdown = ?3 WHERE id = ?1",
                    params![id, status, format!("{id} result")],
                )
                .unwrap();
        }
        let reasons: Vec<_> = store
            .chat_shown_runs()
            .unwrap()
            .into_iter()
            .map(|row| (row.run.id, row.run.result_markdown))
            .collect();
        assert_eq!(
            reasons,
            [
                ("done".to_string(), None),
                ("lost".to_string(), Some("lost result".to_string()))
            ]
        );
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn shown_runs_cost_follows_what_is_live_not_history() {
        const CHATS: usize = 20;
        const OLD_RUNS: usize = 3000;
        const TURNS_PER_CHAT: usize = 300;
        let dir = std::env::temp_dir().join(format!("orx-store-shown-{}", uuid::Uuid::new_v4()));
        let store = Store::open_at(dir.clone()).unwrap();
        for chat in 0..CHATS {
            store
                .create_chat_session(&chat_session_fixture(&format!("chat_{chat}")))
                .unwrap();
        }
        for chat in 0..CHATS {
            chat_turn(
                &store,
                &format!("chat_{chat}"),
                "answer",
                "completed",
                19,
                20,
            );
        }
        store
            .conn
            .execute(
                "WITH RECURSIVE n(value) AS (SELECT 0 UNION ALL SELECT value + 1 FROM n WHERE value < ?1)
                 INSERT INTO chat_turns (id, session_id, assistant_message_id, client_turn_id, request_hash,
                                         prepared_input, settings_json, state, delivery_state, created_at, updated_at)
                 SELECT 'long_' || c.id || '_' || n.value, c.id, 'assistant', 'long_' || n.value, 'hash',
                        'prepared', '{}', 'completed', 'accepted', 1 + n.value % 15, 2 + n.value % 15
                 FROM chat_sessions c, n",
                [TURNS_PER_CHAT as i64 - 1],
            )
            .unwrap();
        store.conn.execute_batch("BEGIN").unwrap();
        for n in 0..OLD_RUNS {
            let chat = format!("chat_{}", n % CHATS);
            let mut run = run_fixture(&format!("old_{n}"), "done", Some(&chat));
            run.experiment_id = format!("exp_{}", n % 50);
            run.created_at = n as i64;
            run.result_markdown = Some("long result ".repeat(100));
            store.upsert_run(&run).unwrap();
            store
                .insert_run_notice(&run.id, &chat, TERMINAL, TERMINAL, "finished", 1)
                .unwrap();
        }
        store
            .conn
            .execute("UPDATE run_notices SET delivered_at = 10", [])
            .unwrap();
        store.conn.execute_batch("COMMIT").unwrap();
        store
            .upsert_run(&run_fixture("live", "running", Some("chat_0")))
            .unwrap();
        store.subscribe_run("live", "chat_1", 1).unwrap();

        let mut stmt = store.conn.prepare(&shown_runs_sql()).unwrap();
        let mut shown = Vec::new();
        let mut rows = stmt.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            shown.push((
                row.get::<_, String>(0).unwrap(),
                row.get::<_, String>(5).unwrap(),
            ));
        }
        drop(rows);
        assert_eq!(
            shown,
            [
                ("chat_0".to_string(), "live".to_string()),
                ("chat_1".to_string(), "live".to_string())
            ]
        );
        let plan: Vec<String> = store
            .conn
            .prepare(&format!("EXPLAIN QUERY PLAN {}", shown_runs_sql()))
            .unwrap()
            .query_map([], |row| row.get::<_, String>(3))
            .unwrap()
            .collect::<std::result::Result<_, _>>()
            .unwrap();
        for step in plan.iter().filter(|step| step.starts_with("SCAN")) {
            let bounded = [
                "chat_sessions",
                "idx_runs_unsettled",
                "idx_run_notices_pending",
                // A flag is raised only on trouble, and once per cause a run.
                "idx_run_monitor_flags",
            ]
            .iter()
            .any(|name| step.contains(name));
            assert!(bounded || step == "SCAN a", "walks history: {step}");
        }
        let replies: Vec<_> = plan
            .iter()
            .filter(|step| step.starts_with("SEARCH reply"))
            .collect();
        assert!(!replies.is_empty());
        for step in replies {
            assert!(
                step.contains("idx_chat_turns_completed"),
                "walks a long chat's turns: {step}"
            );
        }
        assert_eq!(stmt.get_status(rusqlite::StatementStatus::AutoIndex), 0);
        // The chats, and the shown runs once more to find the runs launched beside each.
        assert!(
            stmt.get_status(rusqlite::StatementStatus::FullscanStep)
                <= (CHATS + shown.len()) as i32,
            "walked {} rows of a table",
            stmt.get_status(rusqlite::StatementStatus::FullscanStep)
        );

        drop(stmt);
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn shown_run_dismissal_is_shared_idempotent_and_checks_containment() {
        let dir = std::env::temp_dir().join(format!("orx-store-shown-{}", uuid::Uuid::new_v4()));
        let mut store = Store::open_at(dir.clone()).unwrap();
        let other = Store::open_at(dir.clone()).unwrap();
        store
            .create_chat_session(&chat_session_fixture("chat_1"))
            .unwrap();
        store
            .create_chat_session(&chat_session_fixture("other"))
            .unwrap();
        store
            .upsert_run(&run_fixture("r1", "running", Some("chat_1")))
            .unwrap();
        assert!(matches!(
            store.dismiss_chat_run("chat_1", "r1").unwrap(),
            RunDismissal::Refused(_)
        ));
        assert_eq!(
            store.dismiss_chat_run("other", "r1").unwrap(),
            RunDismissal::NotAssociated
        );
        store
            .upsert_run(&run_fixture("r1", "cancelled", Some("chat_1")))
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE runs SET contact = ?1 WHERE id = 'r1'",
                [serde_json::to_string(&Contact::Stopping { since: 1, count: 1 }).unwrap()],
            )
            .unwrap();
        assert!(matches!(
            store.dismiss_chat_run("chat_1", "r1").unwrap(),
            RunDismissal::Refused(_)
        ));
        store
            .conn
            .execute(
                "UPDATE runs SET contact = '{\"type\":\"quarantined\"}' WHERE id = 'r1'",
                [],
            )
            .unwrap();
        assert!(matches!(
            store.dismiss_chat_run("chat_1", "r1").unwrap(),
            RunDismissal::Refused(_)
        ));
        store
            .conn
            .execute(
                "UPDATE runs SET contact = NULL, cancel_unconfirmed = '[123]' WHERE id = 'r1'",
                [],
            )
            .unwrap();
        assert!(matches!(
            store.dismiss_chat_run("chat_1", "r1").unwrap(),
            RunDismissal::Refused(_)
        ));
        store
            .conn
            .execute(
                "UPDATE runs SET cancel_unconfirmed = NULL WHERE id = 'r1'",
                [],
            )
            .unwrap();
        store
            .insert_run_notice("r1", "chat_1", TERMINAL, TERMINAL, "stopped", 1)
            .unwrap();
        assert_eq!(other.chat_shown_runs().unwrap().len(), 1);
        assert_eq!(
            store.dismiss_chat_run("chat_1", "r1").unwrap(),
            RunDismissal::Dismissed
        );
        assert_eq!(
            store.dismiss_chat_run("chat_1", "r1").unwrap(),
            RunDismissal::Dismissed
        );
        assert!(other.chat_shown_runs().unwrap().is_empty());
        store
            .conn
            .execute("DELETE FROM runs WHERE id = 'r1'", [])
            .unwrap();
        assert_eq!(
            store
                .conn
                .query_row("SELECT COUNT(*) FROM run_dismissals", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            0
        );
        store
            .upsert_run(&run_fixture("r2", "done", Some("chat_1")))
            .unwrap();
        store.dismiss_chat_run("chat_1", "r2").unwrap();
        store.delete_chat_session("chat_1").unwrap();
        assert_eq!(
            store
                .conn
                .query_row("SELECT COUNT(*) FROM run_dismissals", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            0
        );
        drop(other);
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Every (from, to) pair, checked against the lifecycle diagram on
    /// [`RunStatus`] rather than the implementation, so this fails if
    /// `can_transition_to` and the documented state machine ever drift apart.
    #[test]
    fn run_status_transition_table_matches_the_documented_lifecycle() {
        use RunStatus::*;
        let legal: &[(RunStatus, RunStatus)] = &[
            (Starting, Starting),
            (Starting, Running),
            (Starting, Done),
            (Starting, Failed),
            (Starting, Cancelled),
            (Starting, Lost),
            (Running, Running),
            (Running, Done),
            (Running, Failed),
            (Running, Cancelled),
            (Running, Lost),
        ];
        for from in RunStatus::ALL {
            for to in RunStatus::ALL {
                let expected = legal.contains(&(from, to));
                assert_eq!(
                    from.can_transition_to(to),
                    expected,
                    "{from} -> {to} should be {}",
                    if expected { "legal" } else { "illegal" }
                );
            }
        }
    }

    #[test]
    fn status_writers_enforce_every_transition_and_preserve_terminal_outcomes() {
        let dir =
            std::env::temp_dir().join(format!("orx-store-transitions-{}", uuid::Uuid::new_v4()));
        let store = Store::open_at(dir.clone()).unwrap();
        for from in RunStatus::ALL {
            for to in RunStatus::ALL {
                for upsert in [false, true] {
                    let id = format!("{from}-{to}-{upsert}");
                    let mut original = run_fixture(&id, from.as_str(), Some("owner"));
                    original.result_markdown = Some("original result".into());
                    original.ended_at = from.is_terminal().then_some(10);
                    original.exit_code = from.is_terminal().then_some(0);
                    original.cancel_requested = true;
                    store.upsert_run(&original).unwrap();
                    let before = store.get_run(&id).unwrap().unwrap();
                    let expected = from == RunStatus::Starting
                        || (from == RunStatus::Running && to != RunStatus::Starting);
                    if upsert {
                        let mut incoming = run_fixture(&id, to.as_str(), None);
                        incoming.backend_json = "{\"job_id\":\"late-handle\"}".into();
                        incoming.ended_at = Some(20);
                        incoming.exit_code = Some(1);
                        incoming.result_markdown = Some("new result".into());
                        store.upsert_run(&incoming).unwrap();
                    } else {
                        assert_eq!(
                            store.update_status(&id, to, Some(20), Some(1)).unwrap(),
                            expected,
                        );
                    }
                    let after = store.get_run(&id).unwrap().unwrap();
                    assert_eq!(
                        after.status,
                        if expected { to } else { from }.as_str(),
                        "{id}"
                    );
                    assert_eq!(after.chat_session_id, before.chat_session_id);
                    assert!(after.cancel_requested);
                    if expected {
                        assert_eq!(after.ended_at, Some(20));
                        assert_eq!(after.exit_code, Some(1));
                    } else {
                        assert_eq!(after.ended_at, before.ended_at);
                        assert_eq!(after.exit_code, before.exit_code);
                        assert_eq!(after.updated_at, before.updated_at);
                        assert_eq!(after.result_markdown, before.result_markdown);
                    }
                    if upsert {
                        assert!(after.backend_json.contains("late-handle"));
                        if expected {
                            assert_eq!(after.result_markdown.as_deref(), Some("new result"));
                        }
                    }
                }
            }
        }
        assert!(store
            .upsert_run(&run_fixture("invalid", "unknown", None))
            .is_err());
        assert!(store.get_run("invalid").unwrap().is_none());
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn terminal_statuses_are_exactly_the_absorbing_ones() {
        for from in RunStatus::ALL {
            let absorbing = RunStatus::ALL
                .into_iter()
                .all(|to| !from.can_transition_to(to));
            assert_eq!(from.is_terminal(), absorbing, "{from}");
        }
    }

    /// Rows written by every shipped version hold these strings.
    #[test]
    fn run_status_stored_strings_are_stable() {
        use RunStatus::*;
        let stored = [
            (Starting, "starting"),
            (Running, "running"),
            (Done, "done"),
            (Failed, "failed"),
            (Cancelled, "cancelled"),
            (Lost, "lost"),
        ];
        assert_eq!(stored.map(|(status, _)| status), RunStatus::ALL);
        for (status, text) in stored {
            assert_eq!(status.as_str(), text);
            assert_eq!(RunStatus::parse(text), Some(status));
        }
        assert_eq!(RunStatus::parse("not-a-real-status"), None);
        assert!(!is_terminal_status("not-a-real-status"));
    }

    /// Test scenario: "concurrent status updates" / "agent wake while a run
    /// is finishing" — many independent connections (as separate supervisor
    /// processes would be) race to finalize the same run with different
    /// terminal outcomes. Exactly one write must win, and the row must land
    /// on a real terminal state rather than a torn/partial one.
    #[test]
    fn concurrent_terminal_writes_from_separate_connections_settle_on_exactly_one_outcome() {
        let dir =
            std::env::temp_dir().join(format!("orx-store-concurrent-{}", uuid::Uuid::new_v4()));
        // Open once first so schema creation isn't itself racing below.
        let setup = Store::open_at(dir.clone()).unwrap();
        setup
            .upsert_run(&run_fixture("run_1", "running", None))
            .unwrap();
        drop(setup);

        let outcomes = [RunStatus::Done, RunStatus::Failed, RunStatus::Cancelled];
        let handles: Vec<_> = outcomes
            .into_iter()
            .map(|outcome| {
                let dir = dir.clone();
                std::thread::spawn(move || {
                    // Each thread is its own connection, like independent
                    // supervisor processes sharing one SQLite file (WAL +
                    // busy_timeout, set in `open_at_with_move_lock`).
                    let store = Store::open_at(dir).unwrap();
                    store
                        .update_status("run_1", outcome, Some(1), None)
                        .unwrap()
                })
            })
            .collect();
        let applied: Vec<bool> = handles.into_iter().map(|h| h.join().unwrap()).collect();

        assert_eq!(
            applied.iter().filter(|ok| **ok).count(),
            1,
            "exactly one racing writer should win: {applied:?}"
        );
        let final_status = Store::open_at(dir.clone())
            .unwrap()
            .get_run("run_1")
            .unwrap()
            .unwrap()
            .status;
        assert!(
            RunStatus::parse(&final_status).is_some_and(RunStatus::is_terminal),
            "run must settle on a real terminal state, got {final_status:?}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn run_ownership_is_immutable_across_upserts() {
        let dir = std::env::temp_dir().join(format!("orx-store-runimmut-{}", uuid::Uuid::new_v4()));
        let store = Store::open_at(dir.clone()).unwrap();

        // Created by chat_A.
        store
            .upsert_run(&run_fixture("run_1", "starting", Some("chat_A")))
            .unwrap();
        // A later status upsert that carries a *different* (or absent) session
        // must NOT rewrite the owner — ownership is immutable.
        store
            .upsert_run(&run_fixture("run_1", "failed", Some("chat_B")))
            .unwrap();
        store
            .upsert_run(&run_fixture("run_1", "done", None))
            .unwrap();

        let run = store.get_run("run_1").unwrap().unwrap();
        assert_eq!(
            run.status, "failed",
            "terminal outcome survives later upserts"
        );
        assert_eq!(
            run.chat_session_id,
            Some("chat_A".to_string()),
            "the launching session is never overwritten by a later upsert"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
