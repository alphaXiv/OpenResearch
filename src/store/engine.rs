use super::*;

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
    /// The rules the run checks, frozen at launch.
    pub monitor_config: Option<&'a str>,
}

/// Where and how a run launches, durable from its first transaction so recovery after a
/// restart can find the job.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LaunchSpec {
    /// Backend kind, e.g. `ssh_job`.
    pub kind: String,
    /// Host alias, cluster, namespace or account, as the backend names it.
    pub target: Option<String>,
    pub options: serde_json::Value,
}

/// A run row's `(status, updated_at)` as last seen.
pub type SeenRow = (String, i64);

/// Notify-file bytes already turned into notices, with the file they came from.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NotifyCursor {
    pub ident: orx_host_proto::FileIdent,
    pub offset: u64,
    /// Bumped whenever the file is replaced or truncated, so offsets never collide across files.
    pub generation: u64,
}

/// Who stopped a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StopBy {
    User,
    Agent,
    Rule,
}

/// Who stopped a run and why, kept once with the first cancel accepted for it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StopContext {
    pub by: StopBy,
    /// When the cancel was accepted; set by the store.
    #[serde(skip)]
    pub at: i64,
    /// The agent's `--reason`, or what a rule saw.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The rule as the run froze it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<serde_json::Value>,
}

impl StopContext {
    /// A stop by `by`, with nothing more said.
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
    /// What the backend last said the run is waiting for; only while submitting or starting.
    pub waiting_reason: Option<String>,
    pub spec_digest: Option<String>,
    pub submission_attempt: u32,
    pub submission_fence: Option<SubmissionFence>,
    pub cancel_accepted_at: Option<i64>,
    /// Present on every runner-2 row.
    pub launch: Option<LaunchSpec>,
    pub notify_cursor: Option<NotifyCursor>,
}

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

    /// Forgets every root's connection state and the auth state of a host no run uses.
    pub(crate) fn forget_engine_host(&self, alias: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM engine_hosts WHERE alias = ?1", params![alias])?;
        self.conn.execute(
            "DELETE FROM engine_host_auth WHERE alias = ?1",
            params![alias],
        )?;
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn seed_engine_host(
        &self,
        alias: &str,
        root: &str,
        class: Option<crate::engine::transport::HostClass>,
        state: &crate::engine::transport::HostState,
    ) -> Result<()> {
        self.save_engine_host_auth(
            alias,
            &crate::engine::transport::AuthState {
                class,
                route: None,
                blocked: (state.status == crate::engine::transport::Status::NeedsAuth)
                    .then(|| (state.since_ms, state.cause.clone().unwrap_or_default())),
            },
        )?;
        self.save_engine_host(alias, root, state)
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

    /// Runner-1 runs an old supervisor holds, with the row as the engine last saw it. Durable,
    /// so a run that finishes while the engine is down still gets its chat result.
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

    /// `None` starts watching without overwriting what was already seen.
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

    /// Release only when the launch was never sent.
    pub fn clear_submission_fence(&self, run_id: &str, attempt: u32) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE runs SET submission_fence = NULL
             WHERE id = ?1 AND status = 'submitting' AND submission_attempt = ?2",
            params![run_id, attempt],
        )? == 1)
    }

    /// Call only after recovery proves absence and the previous submitter is gone.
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

    /// For a submitter subprocess of the fenced attempt, recorded before it can act.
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

    /// Compare-and-set on `status`; the engine decides which moves are legal.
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

    /// `None` accepts legacy intent; a reason accepts an API cancel, including during submission.
    pub fn accept_run_cancel(&self, run_id: &str, reason: Option<&str>) -> Result<Option<i64>> {
        self.accept_run_stop(run_id, reason, None)
    }

    /// [`Self::accept_run_cancel`], recording who stopped the run when this cancel is the first
    /// accepted: a later or legacy one never replaces it.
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

    /// [`Self::accept_run_stop`] for a caller already holding the run's cancel lock.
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

    /// Who stopped the run, when the cancel that stopped it said; `None` for a run no one
    /// stopped, or one stopped before orx kept this.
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::*;

    // Pinned from 0.2.22 main: store.rs, commands/{supervise,up}.rs and jobs/ssh/service/mod.rs.
    const LEGACY_SELECT_RUN: &str =
        "SELECT id, experiment_id, project_id, status, backend_json, command,
                                 created_at, updated_at, ended_at, exit_code,
                                 commit_sha, result_markdown, cancel_requested,
                                 chat_session_id, cancel_reason FROM runs";

    const LEGACY_ACTIVE_RUNS: &str =
        "SELECT id, experiment_id, project_id, status, backend_json, command,
                                 created_at, updated_at, ended_at, exit_code,
                                 commit_sha, result_markdown, cancel_requested,
                                 chat_session_id, cancel_reason FROM runs
         WHERE status IN ('starting', 'running') ORDER BY created_at DESC";

    const LEGACY_REQUEST_CANCEL: &str =
        "UPDATE runs SET cancel_requested = 1, cancel_reason = ?2, updated_at = ?3
             WHERE id = ?1 AND cancel_requested = 0 AND status IN ('starting', 'running')";

    const LEGACY_WITHDRAW_CANCEL: &str =
        "UPDATE runs SET cancel_requested = 0, updated_at = ?2 WHERE id = ?1";

    const LEGACY_SUPERVISE_DISPATCH: &[&str] = &[
        "k8s_job",
        "modal_job",
        "ssh_job",
        "slurm_job",
        "ray_job",
        "openresearch_job",
        "local_job",
        "tinker_job",
    ];

    const LEGACY_SUPERVISE_FALLTHROUGH: &str = "hf_job";

    const LEGACY_SSH_SERVICE_SCAN: fn(&str, bool, bool) -> bool =
        |kind, supervisor_running, uses_shared_ssh| {
            matches!(kind, "ssh_job" | "slurm_job" | "openresearch_job")
                && supervisor_running
                && !uses_shared_ssh
        };

    const LEGACY_SUPERVISOR_LOCK: (&str, &str) = ("run-logs", ".supervisor.lock");

    const LEGACY_ADOPTION: fn(bool, bool, bool, bool) -> bool =
        |submitted, settled, local_experiment, supervisor_running| {
            submitted && settled && local_experiment && !supervisor_running
        };

    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct LegacyDescriptor {
        kind: String,
        job_id: Option<String>,
        source_digest: Option<String>,
        source_path: Option<String>,
        source_size: Option<u64>,
    }

    fn legacy_rows(conn: &Connection, sql: &str) -> Vec<Vec<rusqlite::types::Value>> {
        conn.prepare(sql)
            .unwrap()
            .query_map([], |row| {
                (0..row.as_ref().column_count())
                    .map(|i| row.get(i))
                    .collect()
            })
            .unwrap()
            .collect::<std::result::Result<_, _>>()
            .unwrap()
    }

    fn legacy_active_runs(conn: &Connection) -> Vec<(String, LegacyDescriptor)> {
        conn.prepare(LEGACY_ACTIVE_RUNS)
            .unwrap()
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(4)?))
            })
            .unwrap()
            .map(|row| {
                let (id, json) = row.unwrap();
                (id, serde_json::from_str(&json).unwrap())
            })
            .collect()
    }

    fn test_launch() -> LaunchSpec {
        LaunchSpec {
            kind: "ssh_job".into(),
            target: Some("lab".into()),
            options: serde_json::json!({}),
        }
    }

    #[test]
    fn engine_absent_recovery_advances_and_refences_only_the_current_uncancelled_attempt() {
        let (dir, store) = engine_fixture();
        let metadata = crate::jobs::BackendDescriptor::parse(r#"{"kind":"hf_job"}"#).unwrap();
        store
            .insert_submitting_run(SubmittingRun {
                id: "retry",
                experiment_id: "exp_1",
                project_id: "proj_1",
                metadata: &metadata,
                command: "train",
                created_at: 1,
                commit_sha: None,
                chat_session_id: None,
                spec_digest: "digest",
                monitor_config: None,
                launch: &test_launch(),
            })
            .unwrap();
        let fence = SubmissionFence {
            taken_at: 1,
            submitter: Some(SubmitterIdentity {
                pid: 4,
                starttime: 5,
            }),
        };
        assert!(store.set_submission_fence("retry", 1, &fence).unwrap());
        assert!(store.advance_submission_attempt("retry", 1).unwrap());
        let state = store.engine_run_state("retry").unwrap().unwrap();
        assert_eq!(state.submission_attempt, 2);
        assert!(state.submission_fence.is_none());
        assert!(!store.advance_submission_attempt("retry", 1).unwrap());
        assert!(!store.set_submission_fence("retry", 1, &fence).unwrap());
        assert!(store.set_submission_fence("retry", 2, &fence).unwrap());
        let handle = crate::engine::adapters::api::test_handle(
            "hf_job",
            Some("lab"),
            None,
            vec!["job".into()],
        );
        assert!(!store.record_run_handle("retry", 1, &handle).unwrap());
        assert!(!store.advance_submission_attempt("ssh_job", 1).unwrap());
        assert!(!store.advance_submission_attempt("done", 1).unwrap());
        store
            .conn
            .execute(
                "UPDATE runs SET submission_attempt = ?1 WHERE id = 'retry'",
                [u32::MAX],
            )
            .unwrap();
        assert!(!store.advance_submission_attempt("retry", u32::MAX).unwrap());
        store
            .conn
            .execute(
                "UPDATE runs SET submission_attempt = 2 WHERE id = 'retry'",
                [],
            )
            .unwrap();
        store
            .accept_run_cancel("retry", Some("cancel"))
            .unwrap()
            .unwrap();
        assert!(!store.advance_submission_attempt("retry", 2).unwrap());
        assert_eq!(
            store
                .engine_run_state("retry")
                .unwrap()
                .unwrap()
                .submission_fence,
            Some(fence)
        );
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn engine_schema_preserves_022_runs_and_legacy_readers_and_cleanup() {
        let old = Connection::open_in_memory().unwrap();
        old.execute_batch(include_str!("../../tests/fixtures/store-0.2.22.sql"))
            .unwrap();
        assert!(old.prepare("SELECT started_at FROM runs").is_err());
        let before = legacy_rows(&old, &format!("{LEGACY_SELECT_RUN} ORDER BY id"));
        let (dir, store) = engine_fixture();
        let after = legacy_rows(&store.conn, &format!("{LEGACY_SELECT_RUN} ORDER BY id"));
        assert_eq!(before, after);
        assert_eq!(store.count_active_runs().unwrap(), 9);
        assert!(LEGACY_SSH_SERVICE_SCAN("ssh_job", true, false));
        assert!(!LEGACY_SSH_SERVICE_SCAN("ssh_job", true, true));
        let active = legacy_active_runs(&store.conn);
        assert_eq!(active.len(), 9);
        assert_eq!(active.first().unwrap().0, "openresearch_job");
        for run in store.list_runs(100).unwrap() {
            assert_eq!(
                store.engine_run_state(&run.id).unwrap().unwrap(),
                EngineRunState {
                    started_at: None,
                    contact: Contact::Live,
                    cancel_unconfirmed: None,
                    waiting_reason: None,
                    spec_digest: None,
                    submission_attempt: 1,
                    submission_fence: None,
                    cancel_accepted_at: None,
                    launch: None,
                    notify_cursor: None,
                }
            );
        }
        let snapshots = dir.join("source-snapshots");
        std::fs::create_dir_all(&snapshots).unwrap();
        for (_, descriptor) in active {
            assert!(
                LEGACY_SUPERVISE_DISPATCH.contains(&descriptor.kind.as_str())
                    || descriptor.kind == LEGACY_SUPERVISE_FALLTHROUGH
            );
            assert!(descriptor.job_id.is_some());
            let digest = descriptor.source_digest.unwrap();
            for extension in ["tar", "hf", "zip"] {
                std::fs::write(snapshots.join(format!("{digest}.{extension}")), "source").unwrap();
            }
        }
        let orphan = snapshots.join(format!("{}.tar", "f".repeat(64)));
        std::fs::write(&orphan, "unreferenced").unwrap();
        store.cleanup_orphaned_run_artifacts().unwrap();
        assert!(!orphan.exists());
        assert_eq!(std::fs::read_dir(&snapshots).unwrap().count(), 27);
        assert_eq!(
            store
                .conn
                .execute(
                    LEGACY_REQUEST_CANCEL,
                    params!["slurm_job", "old CLI", now_ms()]
                )
                .unwrap(),
            1
        );
        store
            .conn
            .execute(LEGACY_WITHDRAW_CANCEL, params!["slurm_job", now_ms()])
            .unwrap();
        assert!(
            !store
                .get_run("slurm_job")
                .unwrap()
                .unwrap()
                .cancel_requested
        );
        assert_eq!(
            store.get_run("slurm_job").unwrap().unwrap().status,
            "starting"
        );
        assert!(!store.request_cancel("done", "old CLI").unwrap());
        drop(store);
        let reopened = Store::open_at(dir.clone()).unwrap();
        assert_eq!(legacy_active_runs(&reopened.conn).len(), 9);
        assert_eq!(
            reopened
                .conn
                .query_row("SELECT COUNT(*) FROM run_notices", [], |row| row
                    .get::<_, i64>(0))
                .unwrap(),
            0
        );
        drop(reopened);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn engine_submitting_is_hidden_and_owned_handles_skip_legacy_adoption() {
        use crate::engine::handle::Handle;
        let (dir, store) = engine_fixture();
        let mut run = run_fixture("engine_run", "submitting", Some("owner"));
        run.backend_json = store.get_run("ssh_job").unwrap().unwrap().backend_json;
        store
            .insert_submitting_run(SubmittingRun {
                id: &run.id,
                experiment_id: &run.experiment_id,
                project_id: &run.project_id,
                metadata: &crate::jobs::BackendDescriptor::parse(&run.backend_json).unwrap(),
                command: &run.command,
                created_at: run.created_at,
                commit_sha: run.commit_sha.as_deref(),
                chat_session_id: run.chat_session_id.as_deref(),
                spec_digest: "spec-sha",
                monitor_config: None,
                launch: &test_launch(),
            })
            .unwrap();
        assert!(store
            .insert_submitting_run(SubmittingRun {
                id: &run.id,
                experiment_id: &run.experiment_id,
                project_id: &run.project_id,
                metadata: &crate::jobs::BackendDescriptor::parse(&run.backend_json).unwrap(),
                command: &run.command,
                created_at: run.created_at,
                commit_sha: run.commit_sha.as_deref(),
                chat_session_id: run.chat_session_id.as_deref(),
                spec_digest: "spec-sha",
                monitor_config: None,
                launch: &test_launch(),
            })
            .is_err());
        assert_eq!(store.count_active_runs().unwrap(), 10);
        assert!(!legacy_active_runs(&store.conn)
            .iter()
            .any(|(id, _)| id == &run.id));
        assert_eq!(
            store
                .conn
                .execute(LEGACY_REQUEST_CANCEL, params![run.id, "old CLI", now_ms()])
                .unwrap(),
            0
        );
        let submitting = store.get_run(&run.id).unwrap().unwrap();
        let descriptor = crate::jobs::BackendDescriptor::parse(&submitting.backend_json).unwrap();
        assert_eq!(descriptor.kind, "engine");
        assert!(descriptor.job_id.is_none());
        let handle = Handle::Ssh {
            host: "lab".into(),
            root: "/orx".into(),
        };
        assert!(!store.record_run_handle(&run.id, 1, &handle).unwrap());
        let fence = SubmissionFence {
            taken_at: 1000,
            submitter: Some(SubmitterIdentity {
                pid: 42,
                starttime: 5678,
            }),
        };
        assert!(!store.set_submission_fence(&run.id, 2, &fence).unwrap());
        assert!(store.set_submission_fence(&run.id, 1, &fence).unwrap());
        assert!(!store.set_submission_fence(&run.id, 1, &fence).unwrap());
        assert!(!store.record_run_handle(&run.id, 2, &handle).unwrap());
        let mut supervisor =
            open_lifecycle_lock_at(&dir.join("run-logs/engine_run.supervisor.lock")).unwrap();
        let mut shared =
            open_lifecycle_lock_at(&dir.join("run-logs/engine_run.supervisor.shared-ssh.lock"))
                .unwrap();
        let supervisor_guard = supervisor.write().unwrap();
        let shared_guard = shared.write().unwrap();
        assert!(store.record_run_handle(&run.id, 1, &handle).unwrap());
        assert!(!store.record_run_handle(&run.id, 1, &handle).unwrap());
        assert!(store.supervisor_is_held(&run.id).unwrap());
        let mut old_shared_probe =
            open_lifecycle_lock_at(&dir.join("run-logs/engine_run.supervisor.shared-ssh.lock"))
                .unwrap();
        assert!(
            matches!(old_shared_probe.try_write(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock)
        );
        let active = legacy_active_runs(&store.conn);
        assert_eq!(active.len(), 10);
        for (id, descriptor) in &active {
            assert!(descriptor.job_id.is_some());
            let mut probe =
                open_lifecycle_lock_at(&store.run_artifact_path(LEGACY_SUPERVISOR_LOCK, id))
                    .unwrap();
            let held = matches!(probe.try_write(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock);
            if id == &run.id {
                assert!(!LEGACY_ADOPTION(
                    descriptor.job_id.is_some(),
                    true,
                    true,
                    held
                ));
                assert!(!LEGACY_SUPERVISE_DISPATCH.contains(&descriptor.kind.as_str()));
                assert_ne!(descriptor.kind, LEGACY_SUPERVISE_FALLTHROUGH);
                assert!(!LEGACY_SSH_SERVICE_SCAN(&descriptor.kind, held, true));
                assert_eq!(
                    descriptor.source_digest.as_deref(),
                    Some("0000000000000000000000000000000000000000000000000000000000000000")
                );
                assert_eq!(descriptor.source_path.as_deref(), Some("/sources/0.tar"));
                assert_eq!(descriptor.source_size, Some(123));
            }
        }
        let row = store.get_run(&run.id).unwrap().unwrap();
        let descriptor = crate::jobs::BackendDescriptor::parse(&row.backend_json).unwrap();
        assert_eq!(descriptor.job_id.as_deref(), Some("/orx/runs/engine_run"));
        assert_eq!(
            descriptor.source_digest.as_deref(),
            Some("0000000000000000000000000000000000000000000000000000000000000000")
        );
        assert_eq!(descriptor.source_path.as_deref(), Some("/sources/0.tar"));
        assert_eq!(descriptor.source_size, Some(123));
        let digest = descriptor.source_digest.clone().unwrap();
        let snapshot = dir.join(format!("source-snapshots/{digest}.tar"));
        std::fs::create_dir_all(snapshot.parent().unwrap()).unwrap();
        std::fs::write(&snapshot, "keep").unwrap();
        store
            .conn
            .execute("DELETE FROM runs WHERE id = 'ssh_job'", [])
            .unwrap();
        store.cleanup_orphaned_run_artifacts().unwrap();
        assert!(snapshot.exists());
        let handle =
            |json: &str| serde_json::from_str::<serde_json::Value>(json).unwrap()["handle"].take();
        assert!(handle(&row.backend_json).is_object());
        assert_eq!(handle(&descriptor.to_json()), handle(&row.backend_json));
        assert!(store
            .update_status(&run.id, RunStatus::Running, None, None)
            .unwrap());
        assert!(legacy_active_runs(&store.conn)
            .iter()
            .any(|(id, _)| id == &run.id));
        drop(shared_guard);
        drop(supervisor_guard);
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A run 0.2.26 wrote has no waiting reason, and a reason 0.2.26 left behind on a run it
    /// moved past starting never shows.
    #[test]
    fn runs_from_0_2_26_read_without_a_waiting_reason() {
        let dir = std::env::temp_dir().join(format!("orx-store-0226-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let old = Connection::open(dir.join("orx.db")).unwrap();
        old.execute_batch(include_str!("../../tests/contracts/store-0.2.26-runs.sql"))
            .unwrap();
        drop(old);
        let store = Store::open_at(dir.clone()).unwrap();

        let state = store.engine_run_state("starting").unwrap().unwrap();
        assert_eq!(state.waiting_reason, None);
        assert_eq!(state.contact, Contact::Live);
        assert_eq!(state.launch.unwrap().kind, "k8s_job");
        let run = store.get_run("starting").unwrap().unwrap();
        let view = crate::plane::Run::from_store(&store, &run).unwrap();
        assert_eq!(view.display_status(), "starting");
        assert_eq!(view.waiting_detail(), None);

        store
            .conn
            .execute(
                "UPDATE runs SET waiting_reason = 'Pulling image' WHERE id = 'running'",
                [],
            )
            .unwrap();
        let state = store.engine_run_state("running").unwrap().unwrap();
        assert_eq!(state.waiting_reason, None);
        assert_eq!(state.started_at, Some(250));
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn engine_contact_and_submission_fence_survive_reopen() {
        let (dir, store) = engine_fixture();
        assert!(store.engine_run_state("missing").unwrap().is_none());
        let mut run = run_fixture("engine_contact", "submitting", None);
        run.backend_json = r#"{"kind":"hf_job"}"#.into();
        store
            .insert_submitting_run(SubmittingRun {
                id: &run.id,
                experiment_id: &run.experiment_id,
                project_id: &run.project_id,
                metadata: &crate::jobs::BackendDescriptor::parse(&run.backend_json).unwrap(),
                command: &run.command,
                created_at: run.created_at,
                commit_sha: run.commit_sha.as_deref(),
                chat_session_id: run.chat_session_id.as_deref(),
                spec_digest: "digest",
                monitor_config: None,
                launch: &test_launch(),
            })
            .unwrap();
        let fence = SubmissionFence {
            taken_at: 123,
            submitter: Some(SubmitterIdentity {
                pid: 1234,
                starttime: u64::MAX,
            }),
        };
        assert!(store.set_submission_fence(&run.id, 1, &fence).unwrap());
        let contacts = [
            Contact::Unreachable {
                since: 100,
                cause: "transport".into(),
            },
            Contact::NeedsAuth {
                since: 200,
                cause: "key rejected".into(),
            },
            Contact::Unreconciled {
                since: 300,
                detail: "submit unknown".into(),
            },
            Contact::Live,
        ];
        for contact in contacts {
            assert!(store.set_run_contact(&run.id, &contact).unwrap());
            let reopened = Store::open_at(dir.clone()).unwrap();
            let state = reopened.engine_run_state(&run.id).unwrap().unwrap();
            assert_eq!(state.contact, contact);
            assert_eq!(state.spec_digest.as_deref(), Some("digest"));
            assert_eq!(state.submission_attempt, 1);
            assert_eq!(state.submission_fence.as_ref(), Some(&fence));
            assert!(state.cancel_accepted_at.is_none());
            assert_eq!(
                reopened.get_run(&run.id).unwrap().unwrap().status,
                "submitting"
            );
        }
        assert!(store
            .conn
            .query_row(
                "SELECT contact IS NULL FROM runs WHERE id = ?1",
                [&run.id],
                |row| row.get::<_, bool>(0)
            )
            .unwrap());
        assert!(!store.set_run_contact("missing", &Contact::Live).unwrap());
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn engine_cancel_acceptance_survives_legacy_withdraw_and_handles_submitting() {
        let (dir, store) = engine_fixture();
        let path = dir.join("run-logs/slurm_job.cancel.lock");
        let mut old_lock = open_lifecycle_lock_at(&path).unwrap();
        let old_guard = old_lock.write().unwrap();
        assert!(store.request_cancel("slurm_job", "old CLI").unwrap());
        store.withdraw_cancel("slurm_job").unwrap();
        drop(old_guard);
        assert_eq!(store.accept_run_cancel("slurm_job", None).unwrap(), None);
        let old_guard = old_lock.write().unwrap();
        assert!(store.request_cancel("slurm_job", "old CLI").unwrap());
        drop(old_guard);
        let accepted = store.accept_run_cancel("slurm_job", None).unwrap().unwrap();
        assert!(accepted > 0);
        let old_guard = old_lock.write().unwrap();
        store.withdraw_cancel("slurm_job").unwrap();
        drop(old_guard);
        assert_eq!(
            store.accept_run_cancel("slurm_job", None).unwrap(),
            Some(accepted)
        );
        let state = store.engine_run_state("slurm_job").unwrap().unwrap();
        assert_eq!(state.cancel_accepted_at, Some(accepted));
        assert!(
            !store
                .get_run("slurm_job")
                .unwrap()
                .unwrap()
                .cancel_requested
        );
        let mut run = run_fixture("engine_cancel", "submitting", None);
        run.backend_json = r#"{"kind":"modal_job"}"#.into();
        store
            .insert_submitting_run(SubmittingRun {
                id: &run.id,
                experiment_id: &run.experiment_id,
                project_id: &run.project_id,
                metadata: &crate::jobs::BackendDescriptor::parse(&run.backend_json).unwrap(),
                command: &run.command,
                created_at: run.created_at,
                commit_sha: run.commit_sha.as_deref(),
                chat_session_id: run.chat_session_id.as_deref(),
                spec_digest: "digest",
                monitor_config: None,
                launch: &test_launch(),
            })
            .unwrap();
        assert!(!store.request_cancel(&run.id, "old CLI").unwrap());
        assert!(store
            .accept_run_cancel(&run.id, Some("API"))
            .unwrap()
            .is_some());
        let fence = SubmissionFence {
            taken_at: 1,
            submitter: None,
        };
        assert!(!store.set_submission_fence(&run.id, 1, &fence).unwrap());
        store
            .accept_run_cancel(&run.id, Some("later API request"))
            .unwrap();
        assert_eq!(
            store
                .get_run(&run.id)
                .unwrap()
                .unwrap()
                .cancel_reason
                .as_deref(),
            Some("API")
        );
        assert_eq!(store.accept_run_cancel("done", Some("API")).unwrap(), None);
        assert_eq!(store.accept_run_cancel("missing", None).unwrap(), None);
        assert!(store.accept_run_cancel("../escape", None).is_err());
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Concurrent user, agent and rule stops all accept the cancel; the first keeps who stopped
    /// the run, and a legacy cancel records no one.
    #[test]
    fn the_first_accepted_stop_says_who_stopped_the_run() {
        let (dir, store) = engine_fixture();
        let stop = |by: StopBy, reason: &str| StopContext {
            reason: Some(reason.into()),
            ..StopContext::by(by)
        };
        let insert = |id: &str| {
            let run = run_fixture(id, "running", None);
            store.upsert_run(&run).unwrap();
        };
        insert("raced");
        let first = store
            .accept_run_stop(
                "raced",
                Some("agent words"),
                Some(&stop(StopBy::Agent, "NaN")),
            )
            .unwrap()
            .unwrap();
        for later in [stop(StopBy::User, "mine"), stop(StopBy::Rule, "rule")] {
            assert_eq!(
                store
                    .accept_run_stop("raced", Some("later"), Some(&later))
                    .unwrap(),
                Some(first),
                "a later stop is accepted as the same cancel"
            );
        }
        let kept = store.run_stop("raced").unwrap().unwrap();
        assert_eq!(
            (kept.by, kept.at, kept.reason.as_deref()),
            (StopBy::Agent, first, Some("NaN"))
        );
        assert_eq!(
            store
                .get_run("raced")
                .unwrap()
                .unwrap()
                .cancel_reason
                .as_deref(),
            Some("agent words")
        );

        insert("legacy");
        assert!(store.request_cancel("legacy", "old CLI").unwrap());
        store
            .accept_run_stop("legacy", Some("new"), Some(&stop(StopBy::User, "u")))
            .unwrap()
            .unwrap();
        assert_eq!(
            store.run_stop("legacy").unwrap(),
            None,
            "the old CLI asked first"
        );

        insert("ended");
        store
            .conn
            .execute("UPDATE runs SET status = 'done' WHERE id = 'ended'", [])
            .unwrap();
        assert_eq!(
            store
                .accept_run_stop("ended", Some("late"), Some(&stop(StopBy::Rule, "r")))
                .unwrap(),
            None
        );
        assert_eq!(store.run_stop("ended").unwrap(), None);

        // A newer orx's field can be ignored when reading the stop.
        store
            .conn
            .execute(
                "UPDATE runs SET stop_context_json = '{\"by\":\"user\",\"later\":1}', cancel_accepted_at = 5 WHERE id = 'ended'",
                [],
            )
            .unwrap();
        assert_eq!(store.run_stop("ended").unwrap().unwrap().by, StopBy::User);
        store
            .conn
            .execute(
                "UPDATE runs SET stop_context_json = '{\"by\":\"watcher\"}' WHERE id = 'ended'",
                [],
            )
            .unwrap();
        assert!(store
            .run_stop("ended")
            .unwrap_err()
            .to_string()
            .contains("unreadable"));
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn engine_cancel_acceptance_waits_for_legacy_writer_to_commit_or_withdraw() {
        let (dir, store) = engine_fixture();
        let second = Store::open_at(dir.clone()).unwrap();
        let mut old_lock =
            open_lifecycle_lock_at(&dir.join("run-logs/slurm_job.cancel.lock")).unwrap();
        let guard = old_lock.write().unwrap();
        store.request_cancel("slurm_job", "old CLI").unwrap();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (result_tx, result_rx) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            result_tx
                .send(second.accept_run_cancel("slurm_job", None).unwrap())
                .unwrap();
        });
        started_rx.recv().unwrap();
        assert!(matches!(
            result_rx.recv_timeout(Duration::from_millis(100)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        store.withdraw_cancel("slurm_job").unwrap();
        drop(guard);
        assert_eq!(
            result_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            None
        );
        thread.join().unwrap();
        assert!(store
            .engine_run_state("slurm_job")
            .unwrap()
            .unwrap()
            .cancel_accepted_at
            .is_none());
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn host_roots_never_persist_alias_authorization() {
        let dir = std::env::temp_dir().join(format!("orx-alias-store-{}", uuid::Uuid::new_v4()));
        let store = Store::open_at(dir.clone()).unwrap();
        use crate::engine::transport::{AuthState, HostClass, HostState, Status};
        let auth = AuthState {
            class: Some(HostClass::Key),
            route: Some("approved route".into()),
            blocked: Some((123, "auth rejected".into())),
        };
        store.save_engine_host_auth("lab", &auth).unwrap();
        for root in ["ssh", "slurm"] {
            store
                .save_engine_host(
                    "lab",
                    root,
                    &HostState {
                        status: Status::NeedsAuth,
                        ..HostState::default()
                    },
                )
                .unwrap();
        }
        assert!(store
            .engine_hosts()
            .unwrap()
            .iter()
            .all(|(_, _, state)| state.status == Status::NeedsAuth));
        let mut rows = store
            .conn
            .prepare("SELECT state_json FROM engine_hosts")
            .unwrap();
        for json in rows.query_map([], |row| row.get::<_, String>(0)).unwrap() {
            let json: serde_json::Value = serde_json::from_str(&json.unwrap()).unwrap();
            assert!(json.get("class").is_none());
            assert!(json.get("route").is_none());
            assert_eq!(json["status"], "Idle");
            assert!(json["cause"].is_null());
        }
        drop(rows);
        store
            .save_engine_host_auth(
                "lab",
                &AuthState {
                    blocked: None,
                    ..auth
                },
            )
            .unwrap();
        assert!(store
            .engine_hosts()
            .unwrap()
            .iter()
            .all(|(_, _, state)| state.status == Status::Idle && state.cause.is_none()));
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
