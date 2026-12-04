use std::path::PathBuf;

use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Jsonb, Nullable, Text};
use serde::{Deserialize, Serialize};

use super::artifacts::CANCEL_LOCK;
use super::{
    bumped_updated_at, flags, now_ms, open_lifecycle_lock_at, schema, InvocationIdentity, NewFlag,
    Store,
};
use crate::error::{anyhow, Context, Result};

#[derive(
    Debug, Clone, PartialEq, Eq, Serialize, Queryable, QueryableByName, Selectable, Insertable,
)]
#[diesel(table_name = schema::runs, check_for_backend(diesel::sqlite::Sqlite))]
#[serde(rename_all = "camelCase")]
pub struct StoredRun {
    pub id: String,
    pub experiment_id: String,
    pub project_id: String,
    pub status: String,
    #[serde(serialize_with = "serialize_public_backend")]
    pub backend_json: serde_json::Value,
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
    pub monitor_config: Option<&'a serde_json::Value>,
    pub telemetry_identity: Option<&'a InvocationIdentity>,
    pub telemetry_report: Option<&'a serde_json::Value>,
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

impl Store {
    pub fn upsert_run(&self, run: &StoredRun) -> Result<()> {
        let status = RunStatus::parse(&run.status)
            .ok_or_else(|| anyhow!("Unknown run status: {}", run.status))?;
        let tx = self.begin_immediate()?;
        diesel::insert_into(schema::runs::table)
            .values(run)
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
        let tx = self.begin_immediate()?;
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
            .select(StoredRun::as_select())
            .first(&mut *self.conn())
            .optional()?;
        Ok(run)
    }

    pub fn list_runs(&self, limit: usize) -> Result<Vec<StoredRun>> {
        use schema::runs;
        let rows = runs::table
            .order(runs::created_at.desc())
            .limit(limit as i64)
            .select(StoredRun::as_select())
            .load(&mut *self.conn())?;
        Ok(rows)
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
            .select(StoredRun::as_select())
            .load(&mut *self.conn())?;
        Ok(rows)
    }

    pub fn list_active_runs(&self) -> Result<Vec<StoredRun>> {
        use schema::runs;
        let rows = runs::table
            .filter(runs::status.eq_any(["starting", "running"]))
            .order(runs::created_at.desc())
            .select(StoredRun::as_select())
            .load(&mut *self.conn())?;
        Ok(rows)
    }

    pub fn list_runs_by_project(&self, project_id: &str) -> Result<Vec<StoredRun>> {
        use schema::runs;
        let rows = runs::table
            .filter(runs::project_id.eq(project_id))
            .order(runs::created_at.desc())
            .select(StoredRun::as_select())
            .load(&mut *self.conn())?;
        Ok(rows)
    }

    pub fn list_runs_by_experiment(&self, experiment_id: &str) -> Result<Vec<StoredRun>> {
        use schema::runs;
        let rows = runs::table
            .filter(runs::experiment_id.eq(experiment_id))
            .order(runs::created_at.desc())
            .select(StoredRun::as_select())
            .load(&mut *self.conn())?;
        Ok(rows)
    }

    pub fn latest_run_for_experiment(&self, experiment_id: &str) -> Result<Option<StoredRun>> {
        use schema::runs;
        let run = runs::table
            .filter(runs::experiment_id.eq(experiment_id))
            .order(runs::created_at.desc())
            .select(StoredRun::as_select())
            .first(&mut *self.conn())
            .optional()?;
        Ok(run)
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

    pub fn set_backend_json(&self, run_id: &str, backend_json: &serde_json::Value) -> Result<()> {
        use schema::runs;
        diesel::update(runs::table.find(run_id))
            .set((
                runs::backend_json.eq(backend_json),
                runs::updated_at.eq(now_ms()),
            ))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub(crate) fn run_monitor_json(&self, experiment: &str) -> Result<Option<serde_json::Value>> {
        use schema::local_experiments;
        Ok(local_experiments::table
            .find(experiment)
            .select(local_experiments::run_monitor_json)
            .first::<Option<serde_json::Value>>(&mut *self.conn())
            .optional()?
            .flatten())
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
            Some((experiment, raw)) => {
                crate::engine::view::stored_patterns(&experiment, raw.as_ref())
            }
            None => Ok(orx_signals::Config::default()),
        }
    }

    pub(crate) fn patch_run_monitor_json(
        &self,
        experiment: &str,
        expected: &str,
        patch: impl FnOnce(Option<&serde_json::Value>) -> Result<serde_json::Value>,
    ) -> Result<Option<serde_json::Value>> {
        let tx = self.begin_immediate()?;
        let current = self.run_monitor_json(experiment)?;
        if crate::engine::view::etag(current.as_ref()) != expected {
            return Ok(None);
        }
        let next = patch(current.as_ref())?;
        diesel::update(schema::local_experiments::table.find(experiment))
            .set((
                schema::local_experiments::run_monitor_json.eq(&next),
                schema::local_experiments::updated_at.eq(bumped_updated_at()),
            ))
            .execute(&mut *self.conn())?;
        let desired = crate::engine::view::stored_patterns(experiment, Some(&next))?;
        if !crate::engine::view::stored_patterns(experiment, current.as_ref())
            .is_ok_and(|old| old == desired)
        {
            self.queue_signal_refolds(experiment)?;
        }
        tx.commit()?;
        Ok(Some(next))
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

    pub fn insert_submitting_run(&self, run: SubmittingRun<'_>) -> Result<()> {
        let backend_json = crate::engine::handle::backend_json(run.id, None, run.metadata)?;
        diesel::insert_into(schema::runs::table)
            .values((
                schema::runs::id.eq(run.id),
                schema::runs::experiment_id.eq(run.experiment_id),
                schema::runs::project_id.eq(run.project_id),
                schema::runs::status.eq("submitting"),
                schema::runs::backend_json.eq(backend_json),
                schema::runs::command.eq(run.command),
                schema::runs::created_at.eq(run.created_at),
                schema::runs::updated_at.eq(run.created_at),
                schema::runs::commit_sha.eq(run.commit_sha),
                schema::runs::chat_session_id.eq(run.chat_session_id),
                schema::runs::spec_digest.eq(run.spec_digest),
                schema::runs::launch_spec.eq(serde_json::to_value(run.launch)?),
                schema::runs::monitor_config_json.eq(run.monitor_config),
                schema::runs::telemetry_identity.eq(run
                    .telemetry_identity
                    .map(serde_json::to_value)
                    .transpose()?),
                schema::runs::telemetry_report.eq(run.telemetry_report),
            ))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub(crate) fn run_monitor_config(&self, run_id: &str) -> Result<Option<serde_json::Value>> {
        let config: Option<Option<serde_json::Value>> = schema::runs::table
            .find(run_id)
            .select(schema::runs::monitor_config_json)
            .first(&mut *self.conn())
            .optional()?;
        Ok(config.flatten())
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
        let tx = self.begin_immediate()?;
        let run = self
            .get_run(run_id)?
            .ok_or_else(|| anyhow!("Run {run_id} not found"))?;
        let metadata = crate::jobs::BackendDescriptor::from_value(&run.backend_json)?;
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
        .bind::<Jsonb, _>(json)
        .bind::<BigInt, _>(now_ms())
        .execute(&mut *self.conn())?;
        if changed == 1
            && crate::engine::Phase::parse(&run.status)
                .is_some_and(crate::engine::Phase::is_terminal)
        {
            self.queue_collections(run_id)?;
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

    pub(super) fn run_lock_path(&self, artifact: (&str, &str), run_id: &str) -> Result<PathBuf> {
        if run_id.is_empty()
            || !run_id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(anyhow!("Invalid run id: {run_id}"));
        }
        Ok(self.run_artifact_path(artifact, run_id))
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
        fresh: impl FnOnce(Option<&serde_json::Value>) -> Result<bool>,
    ) -> Result<Option<i64>> {
        let settings = self.run_monitor_json(&run.experiment_id)?;
        if !fresh(settings.as_ref())? {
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
        let body = serde_json::json!({"turnId": turn});
        self.append_monitor_event(run_id, "revision", now_ms(), &body)
    }

    pub(crate) fn run_revising(&self, run: &StoredRun) -> Result<bool> {
        use schema::run_monitor_events as e;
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
                                     AND created_at >= ?4) AS found",
        )
        .bind::<Text, _>(turn)
        .bind::<Text, _>(&run.experiment_id)
        .bind::<Text, _>(&run.id)
        .bind::<BigInt, _>(run.created_at)
        .get_result::<flags::Exists>(&mut *self.conn())?
        .found)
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
}

pub fn public_backend(value: &serde_json::Value, launch: Option<&LaunchSpec>) -> serde_json::Value {
    let mut backend = value.clone();
    let Some(fields) = backend.as_object_mut() else {
        return backend;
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
    backend
}

fn serialize_public_backend<S: serde::Serializer>(
    value: &serde_json::Value,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&public_backend(value, None).to_string())
}

pub fn is_terminal_status(status: &str) -> bool {
    RunStatus::parse(status).is_some_and(RunStatus::is_terminal)
}
