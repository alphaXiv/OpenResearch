use super::chat_runs::unsettled;
use super::rows::RunRow;
use super::schema;
use super::NewFlag;
use super::RunsDb;
use compute::Contact;
use compute::EngineRunState;
use compute::LaunchSpec;
use compute::NotifyCursor;
use compute::Phase;
use compute::StoredRun;
use compute::SubmissionFence;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Nullable, Text};
use serde::{Deserialize, Serialize};
use system::error::{anyhow, Context, Result};
use system::now_ms;

pub struct SubmittingRun<'a> {
    pub id: &'a str,
    pub experiment_id: &'a str,
    pub project_id: &'a str,
    pub backend_json: serde_json::Value,
    pub command: &'a str,
    pub created_at: i64,
    pub commit_sha: Option<&'a str>,
    pub chat_session_id: Option<&'a str>,
    pub spec_digest: &'a str,
    pub launch: &'a LaunchSpec,
    pub monitor_config: Option<&'a serde_json::Value>,
    pub telemetry_report: Option<&'a serde_json::Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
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

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum AfterQuit {
    Continues,
    NeedsApp,
}

#[derive(Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PendingAgent {
    pub project_id: String,
    pub project: Option<String>,
    pub session_id: String,
    pub side_parent_id: Option<String>,
    pub harness: agents::Harness,
    pub title: Option<String>,
    pub resumes_after_restart: bool,
}

#[derive(Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PendingRun {
    pub project_id: String,
    pub project: Option<String>,
    pub experiment_id: String,
    pub run_id: String,
    pub session_id: Option<String>,
    pub name: String,
    pub backend: Option<String>,
    pub after_quit: AfterQuit,
}

#[derive(Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PendingWork {
    pub agents: Vec<PendingAgent>,
    pub runs: Vec<PendingRun>,
    #[serde(default)]
    pub sessions: Vec<system::holds::PendingSession>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub writes: Vec<system::holds::PendingWrite>,
}

impl PendingWork {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub fn blocks_quit(&self) -> bool {
        self.runs
            .iter()
            .any(|run| run.after_quit == AfterQuit::NeedsApp)
            || self
                .sessions
                .iter()
                .any(|session| session.kind == system::holds::SessionKind::DataDirectoryMove)
    }
}

impl RunsDb<'_> {
    pub fn insert_run(self, run: &StoredRun) -> Result<()> {
        diesel::insert_into(schema::runs::table)
            .values(RunRow::from(run))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn get_run(self, run_id: &str) -> Result<Option<StoredRun>> {
        let run = schema::runs::table
            .find(run_id)
            .select(RunRow::as_select())
            .first::<RunRow>(&mut *self.conn())
            .optional()?
            .map(StoredRun::from);
        Ok(run)
    }

    pub fn list_runs(self, limit: usize) -> Result<Vec<StoredRun>> {
        use schema::runs;
        let rows = runs::table
            .order(runs::created_at.desc())
            .limit(limit as i64)
            .select(RunRow::as_select())
            .load::<RunRow>(&mut *self.conn())?
            .into_iter()
            .map(StoredRun::from)
            .collect();
        Ok(rows)
    }

    pub fn pending_work(
        self,
        owners: store::Owners,
        working: &[String],
        mut sessions: Vec<system::holds::PendingSession>,
    ) -> Result<PendingWork> {
        use diesel::sqlite::expression::dsl::json_extract_string;
        use schema::{local_experiments, runs};
        let agents = owners
            .chats
            .working_chats(self.0, working)?
            .into_iter()
            .map(
                |(project_id, project, session_id, side_parent_id, harness, title)| PendingAgent {
                    project_id,
                    project,
                    session_id,
                    side_parent_id,
                    harness,
                    title: title
                        .map(|title| title.trim_matches(' ').to_string())
                        .filter(|title| !title.is_empty()),
                    resumes_after_restart: false,
                },
            )
            .collect();
        let mut conn = self.conn();
        let rows = runs::table
            .left_join(local_experiments::table.on(local_experiments::id.eq(runs::experiment_id)))
            .order(runs::created_at)
            .select((
                runs::status,
                runs::project_id,
                ::projects::project_name(store_sql::fragment(runs::project_id)),
                runs::experiment_id,
                runs::id,
                runs::chat_session_id,
                local_experiments::chat_session_id.nullable(),
                local_experiments::title.nullable(),
                local_experiments::slug.nullable(),
                json_extract_string(runs::launch_spec, "$.kind"),
                json_extract_string(runs::backend_json, "$.handle.descriptor.kind"),
                json_extract_string(runs::backend_json, "$.kind"),
            ))
            .load::<(
                String,
                String,
                Option<String>,
                String,
                String,
                Option<String>,
                Option<String>,
                Option<String>,
                Option<String>,
                Option<String>,
                Option<String>,
                Option<String>,
            )>(&mut *conn)?;
        let mut runs = Vec::new();
        for (
            status,
            project_id,
            project,
            experiment_id,
            run_id,
            run_session,
            experiment_session,
            title,
            slug,
            launch_kind,
            handle_kind,
            backend_kind,
        ) in rows
        {
            let backend = launch_kind.or(handle_kind).or(backend_kind);
            let phase =
                Phase::parse(&status).ok_or_else(|| anyhow!("Unknown run status: {status}"))?;
            let after_quit = match (phase.is_terminal(), backend.as_deref()) {
                (true, _) => continue,
                (false, Some("local_job" | "tinker_job" | "vercel_job" | "openresearch_job")) => {
                    AfterQuit::NeedsApp
                }
                (false, _) => AfterQuit::Continues,
            };
            let name = title
                .filter(|title| !title.is_empty())
                .or(slug)
                .unwrap_or_else(|| run_id.clone());
            runs.push(PendingRun {
                project_id,
                project,
                experiment_id,
                run_id,
                session_id: run_session.or(experiment_session),
                name,
                backend,
                after_quit,
            });
        }
        for session in &mut sessions {
            if let Some(id) = &session.project_id {
                session.project =
                    diesel::select(::projects::project_name(store_sql::bound_text(id)))
                        .get_result::<Option<String>>(&mut *conn)?;
            }
        }
        Ok(PendingWork {
            agents,
            runs,
            sessions,
            writes: Vec::new(),
        })
    }

    pub fn list_engine_runs(self) -> Result<Vec<StoredRun>> {
        use schema::runs;
        let rows = runs::table
            .filter(
                runs::status
                    .eq_any(["submitting", "starting", "running"])
                    .or(runs::contact.is_not_null()),
            )
            .select(RunRow::as_select())
            .load::<RunRow>(&mut *self.conn())?
            .into_iter()
            .map(StoredRun::from)
            .collect();
        Ok(rows)
    }

    pub fn list_active_runs(self) -> Result<Vec<StoredRun>> {
        use schema::runs;
        let rows = runs::table
            .filter(unsettled())
            .filter(runs::status.eq_any(["starting", "running"]))
            .order(runs::created_at.desc())
            .select(RunRow::as_select())
            .load::<RunRow>(&mut *self.conn())?
            .into_iter()
            .map(StoredRun::from)
            .collect();
        Ok(rows)
    }

    pub fn list_runs_by_project(self, project_id: &str) -> Result<Vec<StoredRun>> {
        use schema::runs;
        let rows = runs::table
            .filter(runs::project_id.eq(project_id))
            .order(runs::created_at.desc())
            .select(RunRow::as_select())
            .load::<RunRow>(&mut *self.conn())?
            .into_iter()
            .map(StoredRun::from)
            .collect();
        Ok(rows)
    }

    pub fn list_runs_owned_by(self, chats: &[&str], since: i64) -> Result<Vec<StoredRun>> {
        use schema::runs;
        Ok(runs::table
            .filter(runs::chat_session_id.eq_any(chats))
            .filter(runs::created_at.ge(since))
            .order(runs::created_at.desc())
            .select(RunRow::as_select())
            .load::<RunRow>(&mut *self.conn())?
            .into_iter()
            .map(StoredRun::from)
            .collect())
    }

    pub fn list_runs_by_experiment(self, experiment_id: &str) -> Result<Vec<StoredRun>> {
        use schema::runs;
        let rows = runs::table
            .filter(runs::experiment_id.eq(experiment_id))
            .order(runs::created_at.desc())
            .select(RunRow::as_select())
            .load::<RunRow>(&mut *self.conn())?
            .into_iter()
            .map(StoredRun::from)
            .collect();
        Ok(rows)
    }

    pub fn latest_run_for_experiment(self, experiment_id: &str) -> Result<Option<StoredRun>> {
        use schema::runs;
        let run = runs::table
            .filter(runs::experiment_id.eq(experiment_id))
            .order(runs::created_at.desc())
            .select(RunRow::as_select())
            .first::<RunRow>(&mut *self.conn())
            .optional()?
            .map(StoredRun::from);
        Ok(run)
    }

    pub fn set_cancel_unconfirmed(
        self,
        run_id: &str,
        unconfirmed: Option<serde_json::Value>,
    ) -> Result<()> {
        use schema::runs;
        diesel::update(runs::table.find(run_id))
            .set(runs::cancel_unconfirmed.eq(unconfirmed))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn set_ended(
        self,
        run_id: &str,
        ended_at: Option<i64>,
        exit_code: Option<i64>,
    ) -> Result<()> {
        use schema::runs;
        diesel::update(runs::table.find(run_id))
            .set((
                runs::ended_at.eq(ended_at),
                exit_code.map(|code| runs::exit_code.eq(code)),
            ))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn set_waiting_reason(self, run_id: &str, waiting: &Option<String>) -> Result<()> {
        use schema::runs;
        diesel::update(runs::table.find(run_id))
            .set(runs::waiting_reason.eq(waiting))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn set_result_markdown(self, run_id: &str, markdown: &str) -> Result<()> {
        use schema::runs;
        diesel::update(runs::table.find(run_id))
            .set((
                runs::result_markdown.eq(markdown),
                runs::updated_at.eq(now_ms()),
            ))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn set_backend_json(self, run_id: &str, backend_json: &serde_json::Value) -> Result<()> {
        use schema::runs;
        diesel::update(runs::table.find(run_id))
            .set((
                runs::backend_json.eq(backend_json),
                runs::updated_at.eq(now_ms()),
            ))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn run_monitor_state(self, run_id: &str) -> Result<Option<serde_json::Value>> {
        use schema::runs;
        Ok(runs::table
            .find(run_id)
            .select(runs::monitor_state)
            .first::<Option<serde_json::Value>>(&mut *self.conn())
            .optional()?
            .flatten())
    }

    pub fn set_run_monitor_published(
        self,
        run_id: &str,
        published: &serde_json::Value,
    ) -> Result<bool> {
        let Some(predecessor) = published["summary"]["rev"]
            .as_i64()
            .and_then(|rev| rev.checked_sub(1))
        else {
            return Ok(false);
        };
        let tx = self.begin_immediate()?;
        let Some(state) = schema::runs::table
            .find(run_id)
            .select(schema::runs::monitor_state)
            .first::<Option<serde_json::Value>>(&mut *self.conn())
            .optional()?
        else {
            return Ok(false);
        };
        let rev = state
            .as_ref()
            .and_then(|state| state.pointer("/published/summary/rev"))
            .filter(|rev| !rev.is_null());
        let current = match rev {
            None => Some(0),
            Some(rev) => rev.as_i64(),
        };
        if current != Some(predecessor) {
            return Ok(false);
        }
        self.set_monitor_state_field(run_id, state, "published", published)?;
        tx.commit()?;
        Ok(true)
    }

    pub fn insert_submitting_run(self, run: SubmittingRun<'_>) -> Result<()> {
        diesel::insert_into(schema::runs::table)
            .values((
                schema::runs::id.eq(run.id),
                schema::runs::experiment_id.eq(run.experiment_id),
                schema::runs::project_id.eq(run.project_id),
                schema::runs::status.eq("submitting"),
                schema::runs::backend_json.eq(run.backend_json),
                schema::runs::command.eq(run.command),
                schema::runs::created_at.eq(run.created_at),
                schema::runs::updated_at.eq(run.created_at),
                schema::runs::commit_sha.eq(run.commit_sha),
                schema::runs::chat_session_id.eq(run.chat_session_id),
                schema::runs::spec_digest.eq(run.spec_digest),
                schema::runs::launch_spec.eq(serde_json::to_value(run.launch)?),
                schema::runs::monitor_config_json.eq(run.monitor_config),
                schema::runs::telemetry_report.eq(run.telemetry_report),
            ))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn run_monitor_config(self, run_id: &str) -> Result<Option<serde_json::Value>> {
        let config: Option<Option<serde_json::Value>> = schema::runs::table
            .find(run_id)
            .select(schema::runs::monitor_config_json)
            .first(&mut *self.conn())
            .optional()?;
        Ok(config.flatten())
    }

    pub fn engine_run_state(self, run_id: &str) -> Result<Option<EngineRunState>> {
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

    pub fn set_notify_cursor(self, run_id: &str, cursor: &NotifyCursor) -> Result<()> {
        use schema::runs as r;
        diesel::update(r::table.find(run_id))
            .set(r::notify_cursor.eq(serde_json::to_value(cursor)?))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn set_run_contact(self, run_id: &str, contact: &Contact) -> Result<bool> {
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
        self,
        run_id: &str,
        attempt: u32,
        fence: &SubmissionFence,
    ) -> Result<bool> {
        self.write_submission_fence(run_id, attempt, fence, false)
    }

    pub fn record_submitter(
        self,
        run_id: &str,
        attempt: u32,
        fence: &SubmissionFence,
    ) -> Result<bool> {
        self.write_submission_fence(run_id, attempt, fence, true)
    }

    fn write_submission_fence(
        self,
        run_id: &str,
        attempt: u32,
        fence: &SubmissionFence,
        taken: bool,
    ) -> Result<bool> {
        use schema::runs as r;
        Ok(diesel::update(
            r::table
                .filter(r::id.eq(run_id))
                .filter(r::status.eq("submitting"))
                .filter(r::submission_attempt.eq(i64::from(attempt)))
                .filter(r::submission_fence.is_not_null().eq(taken))
                .filter(
                    r::submission_fence
                        .is_not_null()
                        .or(r::cancel_accepted_at.is_null()),
                ),
        )
        .set(r::submission_fence.eq(serde_json::to_value(fence)?))
        .execute(&mut *self.conn())?
            == 1)
    }

    pub fn clear_submission_fence(self, run_id: &str, attempt: u32) -> Result<bool> {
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

    pub fn advance_submission_attempt(self, run_id: &str, attempt: u32) -> Result<bool> {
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
        self,
        run_id: &str,
        attempt: u32,
        started_at: Option<i64>,
        backend_json: impl FnOnce(&StoredRun) -> Result<serde_json::Value>,
    ) -> Result<bool> {
        use diesel::sqlite::expression::dsl::json_extract_string;
        use schema::runs;
        let tx = self.begin_immediate()?;
        let run = self
            .get_run(run_id)?
            .ok_or_else(|| anyhow!("Run {run_id} not found"))?;
        let json = backend_json(&run)?;
        let changed = diesel::update(
            runs::table
                .find(run_id)
                .filter(runs::submission_attempt.eq(i64::from(attempt)))
                .filter(runs::submission_fence.is_not_null())
                .filter(json_extract_string(runs::backend_json, "$.handle").is_null())
                .filter(
                    runs::status.eq("submitting").or(runs::status
                        .eq_any(["done", "failed", "cancelled", "lost"])
                        .and(runs::contact.is_not_null())),
                ),
        )
        .set((
            runs::backend_json.eq(json),
            runs::status.eq(diesel::dsl::case_when(
                runs::status.eq("submitting"),
                "starting".into_sql::<Text>(),
            )
            .otherwise(runs::status)),
            started_at.map(|at| runs::started_at.eq(at)),
            runs::updated_at.eq(now_ms()),
        ))
        .execute(&mut *self.conn())?;
        if changed == 1 && is_terminal_status(&run.status) {
            self.queue_collections(run_id)?;
        }
        tx.commit()?;
        Ok(changed == 1)
    }

    pub fn set_engine_phase(
        self,
        run_id: &str,
        from: &str,
        to: &str,
        ended_at: Option<i64>,
        exit_code: Option<i64>,
        started_at: Option<i64>,
    ) -> Result<bool> {
        use schema::runs;
        let changed = diesel::update(runs::table.find(run_id).filter(runs::status.eq(from)))
            .set((
                runs::status.eq(to),
                runs::updated_at.eq(now_ms()),
                ended_at.map(|at| runs::ended_at.eq(at)),
                exit_code.map(|code| runs::exit_code.eq(code)),
                started_at.map(|at| {
                    runs::started_at.eq(store_sql::coalesce_nullable(
                        runs::started_at,
                        Some(at).into_sql::<Nullable<BigInt>>(),
                    ))
                }),
            ))
            .execute(&mut *self.conn())?
            == 1;
        if changed && is_terminal_status(to) {
            self.stage_run_terminal(run_id, to)?;
        }
        Ok(changed)
    }

    fn stage_run_terminal(self, run_id: &str, status: &str) -> Result<()> {
        let report: Option<serde_json::Value> = schema::runs::table
            .find(run_id)
            .select(schema::runs::telemetry_report)
            .first::<Option<serde_json::Value>>(&mut *self.conn())
            .optional()?
            .flatten();
        if let Some(mut payload) = report {
            payload["events"][0]["properties"]["status"] = serde_json::json!(status);
            payload["events"][0]["occurredAt"] = serde_json::json!(system::iso8601_utc(now_ms()));
            let id = payload["events"][0]["eventId"]
                .as_str()
                .ok_or_else(|| anyhow!("Missing run telemetry event ID"))?
                .to_string();
            account::telemetry::stage(self.0, &id, &payload)?;
        }
        Ok(())
    }

    pub fn accept_run_stop(
        self,
        run_id: &str,
        reason: Option<&str>,
        stop: Option<&StopContext>,
    ) -> Result<Option<i64>> {
        use schema::runs;
        let now = now_ms();
        let stop = stop.map(serde_json::to_value).transpose()?;
        let tx = self.begin_immediate()?;
        let Some((requested, accepted_at)) = runs::table
            .find(run_id)
            .filter(runs::status.eq_any(["submitting", "starting", "running"]))
            .select((runs::cancel_requested, runs::cancel_accepted_at))
            .first::<(bool, Option<i64>)>(&mut *self.conn())
            .optional()?
        else {
            return Ok(None);
        };
        if let Some(accepted_at) = accepted_at {
            return Ok(Some(accepted_at));
        }
        if !requested && reason.is_none() {
            return Ok(None);
        }
        diesel::update(runs::table.find(run_id))
            .set((
                runs::cancel_accepted_at.eq(now),
                runs::updated_at.eq(now),
                reason
                    .filter(|_| !requested)
                    .map(|reason| runs::cancel_reason.eq(reason)),
                (!requested).then(|| runs::stop_context_json.eq(stop)),
            ))
            .execute(&mut *self.conn())?;
        tx.commit()?;
        Ok(Some(now))
    }

    pub fn record_rules(
        self,
        owners: store::Owners,
        run: &StoredRun,
        counts: &serde_json::Value,
        flags: &[NewFlag],
        stop: Option<(&str, &StopContext)>,
        fresh: impl FnOnce(Option<&serde_json::Value>) -> Result<bool>,
    ) -> Result<Option<i64>> {
        let settings = self.experiment_monitor_settings(&run.experiment_id)?;
        if !fresh(settings.as_ref())? {
            return Ok(None);
        }

        let run_id = &run.id;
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
            || self.experiment_monitor_settings(&run.experiment_id)? != settings
        {
            return Ok(None);
        }
        let now = now_ms();
        let accepted = match stop {
            Some((reason, stop)) => self.accept_run_stop(run_id, Some(reason), Some(stop))?,
            None => None,
        };
        let state = schema::runs::table
            .find(run_id)
            .select(schema::runs::monitor_state)
            .first::<Option<serde_json::Value>>(&mut *self.conn())?;
        self.set_monitor_state_field(run_id, state, "ruleState", counts)?;
        self.append_flags(owners, flags, now)?;
        tx.commit()?;
        Ok(accepted)
    }

    pub fn run_stop(self, run_id: &str) -> Result<Option<StopContext>> {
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

    pub fn runs_ended_since(self, since: i64) -> Result<Vec<StoredRun>> {
        use schema::runs;
        let rows = runs::table
            .filter(runs::ended_at.ge(since))
            .order(runs::ended_at.desc())
            .limit(256)
            .select(RunRow::as_select())
            .load::<RunRow>(&mut *self.conn())?
            .into_iter()
            .map(StoredRun::from)
            .collect();
        Ok(rows)
    }
}

pub fn is_terminal_status(status: &str) -> bool {
    Phase::parse(status).is_some_and(Phase::is_terminal)
}

impl RunsDb<'_> {
    fn set_monitor_state_field(
        self,
        run_id: &str,
        state: Option<serde_json::Value>,
        field: &str,
        value: &serde_json::Value,
    ) -> Result<()> {
        let mut state = state.unwrap_or_else(|| serde_json::json!({}));
        let serde_json::Value::Object(object) = &mut state else {
            return Err(anyhow!(
                "Run {run_id} has a monitor state that is not a JSON object"
            ));
        };
        object.insert(field.to_string(), value.clone());
        diesel::update(schema::runs::table.find(run_id))
            .set(schema::runs::monitor_state.eq(state))
            .execute(&mut *self.conn())?;
        Ok(())
    }
}

pub fn retire_legacy_runs(
    store: &store::Store,
    result_markdown: &str,
    now: i64,
) -> Result<Vec<StoredRun>> {
    use diesel::sqlite::expression::dsl::json_extract_string;
    use schema::runs;
    let legacy_run = || {
        json_extract_string(runs::backend_json, "$.kind")
            .is_not("engine")
            .or(json_extract_string(runs::backend_json, "$.handle.type").is("Legacy"))
    };
    diesel::update(runs::table.filter(legacy_run()))
        .set(runs::contact.eq(None::<serde_json::Value>))
        .execute(&mut *store.conn())?;
    Ok(diesel::update(
        runs::table
            .filter(runs::status.eq_any(["submitting", "starting", "running"]))
            .filter(legacy_run()),
    )
    .set((
        runs::status.eq("lost"),
        runs::result_markdown.eq(result_markdown),
        runs::updated_at.eq(now),
        runs::ended_at
            .eq(store_sql::greatest(runs::created_at, now.into_sql::<BigInt>()).nullable()),
    ))
    .returning(RunRow::as_returning())
    .get_results::<RunRow>(&mut *store.conn())?
    .into_iter()
    .map(StoredRun::from)
    .collect())
}
