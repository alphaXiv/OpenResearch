use super::*;

const LOG_COLLECTION_RETRY_MS: i64 = 60 * 1000;

const LOG_COLLECTION_MAX_RETRY_MS: i64 = 60 * 60 * 1000;

const LOG_COLLECTION_FAILED_AFTER: u32 = 7;

const REMOTE_CLEANUP_RETRY_MS: i64 = 5 * 60 * 1000;

const REMOTE_CLEANUP_MAX_RETRY_MS: i64 = 24 * 60 * 60 * 1000;

const SOURCE_SWEEP_DELAY_MS: i64 = (crate::jobs::ssh::cleanup::SOURCE_IDLE_MINUTES + 1) * 60 * 1000;

pub(crate) struct RemoteCleanup {
    pub run_id: String,
    pub backend_json: String,
    pub deleted: bool,
}

pub(super) fn remote_collections_settled(run_id: &'static str) -> String {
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

pub(super) fn queue_remote_cleanups(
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

impl Store {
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
}
