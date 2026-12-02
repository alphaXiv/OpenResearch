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
