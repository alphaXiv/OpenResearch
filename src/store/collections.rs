use super::*;

/// Log collection retries after a minute, doubling to an hour, then hourly.
const LOG_COLLECTION_RETRY_MS: i64 = 60 * 1000;

const LOG_COLLECTION_MAX_RETRY_MS: i64 = 60 * 60 * 1000;

/// Failures before retries reach the cap and the collection reads as failed.
const LOG_COLLECTION_FAILED_AFTER: u32 = 7;

/// Failed remote cleanups retry after 5 minutes, doubling up to a day.
const REMOTE_CLEANUP_RETRY_MS: i64 = 5 * 60 * 1000;

const REMOTE_CLEANUP_MAX_RETRY_MS: i64 = 24 * 60 * 60 * 1000;

/// Just past the source cache's idle window, so tars a pass had to skip are removable.
const SOURCE_SWEEP_DELAY_MS: i64 = (crate::jobs::ssh::cleanup::SOURCE_IDLE_MINUTES + 1) * 60 * 1000;

/// Remote dirs waiting for removal; `deleted` entries ignore a target's keep setting.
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

/// Queues the SSH/Slurm runs whose `column` equals `value`; deletion wins over a pending finish.
/// An engine run's entry carries its container from the launch intent, which a deletion removes.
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

    /// When an open signal debt is next attempted; `None` once it is settled.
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

    /// A terminal run owes final log and notify collection.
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

    /// The run's final log and notify have both been consumed.
    pub(crate) fn finish_log_collection(&self, run_id: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO log_collections (run_id, done, collected) VALUES (?1, 1, 1)
             ON CONFLICT(run_id) DO UPDATE SET done = 1, collected = 1, last_error = NULL",
            params![run_id],
        )?;
        Ok(())
    }

    /// The engine owes this finished run its kept log: local copies may stop short of the end.
    pub(crate) fn log_collection_pending(&self, run_id: &str) -> Result<bool> {
        Ok(self.log_collection(run_id)?.is_some())
    }

    /// An unfinished collection: whether retries have reached their cap, and the last error.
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

    /// Makes one run's unfinished collection, or every one, due now.
    pub(crate) fn retry_log_collections_now(&self, run_id: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE log_collections SET next_attempt_at = 0
             WHERE done = 0 AND (?1 IS NULL OR run_id = ?1)",
            [run_id],
        )?;
        Ok(())
    }

    /// Schedules the next attempt; true exactly when this failure brings retries to their cap.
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

    /// Queues retirement if both collections have settled. Call in the settlement transaction.
    pub(crate) fn queue_finished_remote_cleanup(&self, run_id: &str) -> Result<()> {
        queue_remote_cleanups(&self.conn, "id", run_id, false)
    }

    /// Due entries; a finished run waits until newer runs push it past its project's newest few.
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

    /// `deleted` is what the pass acted on; a deletion queued meanwhile stays for the next pass.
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

    /// Revisits a host's source cache once its tars from this pass have gone idle.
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

    /// Due (host, root) source-cache sweeps; `None` is the default root.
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::*;

    #[test]
    fn remote_cleanups_keep_each_projects_newest_runs_until_project_delete() {
        let dir = std::env::temp_dir().join(format!("orx-remote-cleanup-{}", uuid::Uuid::new_v4()));
        let store = Store::open_at(dir.clone()).unwrap();
        project_with_run_artifacts(&store, "p", "local", &"d".repeat(64));
        store
            .set_watch_count("local", "warning", 1, 20, "0-0")
            .unwrap();
        store
            .conn
            .execute("UPDATE runs SET created_at = 10 WHERE id = 'local'", [])
            .unwrap();
        let insert = |id: &str, status: &str, kind: &str, created_at: i64| {
            let descriptor =
                serde_json::json!({"kind": kind, "namespace": "lab", "sourceDigest": id});
            store.conn.execute(
                "INSERT INTO runs (id, experiment_id, project_id, status, backend_json, created_at, updated_at)
                 VALUES (?1, 'experiment', 'p', ?2, ?3, ?4, ?4)",
                params![id, status, descriptor.to_string(), created_at],
            ).unwrap();
        };
        let due = |store: &Store| {
            let mut entries = store
                .due_remote_cleanups(10)
                .unwrap()
                .into_iter()
                .map(|entry| (entry.run_id, entry.deleted))
                .collect::<Vec<_>>();
            entries.sort();
            entries
        };
        let finished = |ids: &[&str]| {
            ids.iter()
                .map(|id| (id.to_string(), false))
                .collect::<Vec<_>>()
        };
        insert("r1", "done", "ssh_job", 1);
        insert("r2", "failed", "slurm_job", 2);
        insert("r3", "done", "ssh_job", 3);
        insert("box", "done", "openresearch_job", 4);
        for id in ["r1", "r2", "r3", "box", "local"] {
            store.queue_finished_remote_cleanup(id).unwrap();
        }
        // The newest three remote runs stay whole; local and other kinds don't count.
        assert!(due(&store).is_empty());
        insert("r4", "done", "ssh_job", 5);
        store.queue_finished_remote_cleanup("r4").unwrap();
        assert_eq!(due(&store), finished(&["r1"]));
        // As locally, an unfinished newer run takes one of the slots.
        insert("r5", "running", "slurm_job", 6);
        assert_eq!(due(&store), finished(&["r1", "r2"]));
        store
            .defer_remote_cleanup("r1", false, "unreachable")
            .unwrap();
        assert_eq!(due(&store), finished(&["r2"]));
        store
            .conn
            .execute("UPDATE runs SET status = 'done'", [])
            .unwrap();
        store.queue_signal_collection("r5").unwrap();
        store.delete_local_project("p").unwrap();
        assert!(store.watch_counts("local").unwrap().is_empty());
        // Deletion marks every SSH/Slurm run, including the newest and one waiting to retry.
        assert_eq!(
            due(&store),
            ["r1", "r2", "r3", "r4", "r5"]
                .iter()
                .map(|id| (id.to_string(), true))
                .collect::<Vec<_>>()
        );
        // A pass that started before the deletion queued only finishes what it acted on.
        store.finish_remote_cleanup("r2", false).unwrap();
        store.defer_remote_cleanup("r2", false, "stale").unwrap();
        store.finish_remote_cleanup("r1", true).unwrap();
        assert_eq!(due(&store).len(), 4);
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn signals_remain_owed_when_an_old_writer_finishes_log_collection() {
        let store = Store::open_at(
            std::env::temp_dir().join(format!("orx-signal-debt-{}", uuid::Uuid::new_v4())),
        )
        .unwrap();
        store.queue_log_collection("run").unwrap();
        store.queue_signal_collection("run").unwrap();
        store.finish_log_collection("run").unwrap();
        assert!(store.signal_collection_pending("run").unwrap());
        assert_eq!(store.pending_signal_collections(true, 10).unwrap(), ["run"]);
        store.defer_signal_collection("run").unwrap();
        assert!(store
            .pending_signal_collections(true, 10)
            .unwrap()
            .is_empty());
        store.retry_signal_collections_now(Some("run")).unwrap();
        assert_eq!(store.pending_signal_collections(true, 10).unwrap(), ["run"]);
        store.finish_signal_collection("run").unwrap();
        assert!(!store.signal_collection_pending("run").unwrap());
        let directory = store.data_dir.clone();
        drop(store);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn unfinished_log_collection_survives_retries_and_a_collected_log_stays_collected() {
        let dir = std::env::temp_dir().join(format!("orx-collection-{}", uuid::Uuid::new_v4()));
        let store = Store::open_at(dir.clone()).unwrap();
        assert!(!store.log_collection_pending("legacy").unwrap());
        // Kept before its terminal commit queues it: the queue leaves it kept.
        store.finish_log_collection("early").unwrap();
        store.queue_log_collection("early").unwrap();
        assert!(!store.log_collection_pending("early").unwrap());

        store.queue_log_collection("late").unwrap();
        assert_eq!(store.log_collection("late").unwrap(), Some((false, None)));
        assert_eq!(store.due_log_collections(10).unwrap(), ["late"]);
        assert!(!store
            .defer_log_collection("late", "host in backoff")
            .unwrap());
        assert!(store.due_log_collections(10).unwrap().is_empty());
        drop(store);
        let store = Store::open_at(dir.clone()).unwrap();
        assert!(store.log_collection_pending("late").unwrap());
        // Retries reach their cap once, then go on hourly; it never stops being owed.
        let capped: Vec<bool> = (1..LOG_COLLECTION_FAILED_AFTER + 3)
            .map(|_| store.defer_log_collection("late", "gone").unwrap())
            .collect();
        assert_eq!(capped.iter().filter(|capped| **capped).count(), 1);
        assert_eq!(
            store.log_collection("late").unwrap(),
            Some((true, Some("gone".into())))
        );
        let next: i64 = store
            .conn
            .query_row(
                "SELECT next_attempt_at FROM log_collections WHERE run_id = 'late'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(next - now_ms() <= LOG_COLLECTION_MAX_RETRY_MS);
        store.retry_log_collections_now(None).unwrap();
        assert_eq!(store.due_log_collections(10).unwrap(), ["late"]);
        store.finish_log_collection("late").unwrap();
        assert!(!store.log_collection_pending("late").unwrap());
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn engine_runs_queue_their_host_dir_and_container_for_cleanup() {
        let dir = std::env::temp_dir().join(format!("orx-engine-cleanup-{}", uuid::Uuid::new_v4()));
        let store = Store::open_at(dir.clone()).unwrap();
        let container = serde_json::json!({
            "reference": "dev", "id": "c1", "startedAt": "t", "runDir": "/root/.orx/runs/e1"
        });
        for (id, handle, launch, created_at) in [
            (
                "e1",
                r#"{"type":"Ssh","host":"lab","root":"~/.orx/engine"}"#,
                serde_json::json!({"kind":"ssh_job","target":"lab","options":{"container":container}}),
                1,
            ),
            (
                "e2",
                r#"{"type":"Slurm","host":"login","root":"~/.orx/engine","job":"7"}"#,
                serde_json::json!({"kind":"slurm_job","target":"login","options":{}}),
                2,
            ),
            (
                "e3",
                r#"{"type":"Api","provider":"hf_job","account":{"target":"org","context":null},"ids":["j"]}"#,
                serde_json::json!({"kind":"hf_job","target":"org","options":{}}),
                3,
            ),
        ] {
            store.conn.execute(
                "INSERT INTO runs (id, experiment_id, project_id, status, backend_json, launch_spec, created_at, updated_at)
                 VALUES (?1, 'experiment', 'p', 'done', ?2, ?3, ?4, ?4)",
                params![id, format!(r#"{{"kind":"engine","handle":{handle}}}"#), launch.to_string(), created_at],
            ).unwrap();
            store.queue_finished_remote_cleanup(id).unwrap();
        }
        store.delete_local_project("p").unwrap();
        let mut due = store.due_remote_cleanups(10).unwrap();
        due.sort_by(|a, b| a.run_id.cmp(&b.run_id));
        assert_eq!(
            due.iter()
                .map(|entry| entry.run_id.as_str())
                .collect::<Vec<_>>(),
            ["e1", "e2"]
        );
        let queued: serde_json::Value = serde_json::from_str(&due[0].backend_json).unwrap();
        assert_eq!(queued["sshContainer"], container);
        assert_eq!(queued["handle"]["host"], "lab");
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn retention_rechecks_tombstones_and_output_debt_until_explicit_deletion() {
        let (dir, store) = engine_fixture();
        for n in 0..5 {
            let mut run = run_fixture(&format!("retention-{n}"), "done", None);
            run.backend_json =
                r#"{"kind":"engine","handle":{"type":"Ssh","host":"lab","root":"/orx"}}"#.into();
            run.created_at = n;
            run.project_id = "retention".into();
            store.upsert_run(&run).unwrap();
            store.queue_finished_remote_cleanup(&run.id).unwrap();
        }
        let run = "retention-0";
        assert!(store.remote_cleanup_eligible(run, false).unwrap());
        store
            .set_run_contact(
                run,
                &Contact::Unreconciled {
                    since: 1,
                    detail: "kill pending".into(),
                },
            )
            .unwrap();
        assert!(!store.remote_cleanup_eligible(run, false).unwrap());
        assert!(!store
            .due_remote_cleanups(100)
            .unwrap()
            .iter()
            .any(|entry| entry.run_id == run));
        store.set_run_contact(run, &Contact::Live).unwrap();
        store.queue_log_collection(run).unwrap();
        assert!(!store.remote_cleanup_eligible(run, false).unwrap());
        store.finish_log_collection(run).unwrap();
        assert!(!store.remote_cleanup_eligible(run, false).unwrap());
        store.finish_signal_collection(run).unwrap();
        assert!(store.remote_cleanup_eligible(run, false).unwrap());
        store
            .conn
            .execute(
                "UPDATE remote_cleanups SET deleted = 1 WHERE run_id = ?1",
                [run],
            )
            .unwrap();
        store
            .set_run_contact(
                run,
                &Contact::NeedsAuth {
                    since: 1,
                    cause: "offline".into(),
                },
            )
            .unwrap();
        assert!(!store.remote_cleanup_eligible(run, true).unwrap());
        store
            .conn
            .execute("DELETE FROM runs WHERE id = ?1", [run])
            .unwrap();
        assert!(store.remote_cleanup_eligible(run, true).unwrap());
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn source_sweeps_come_due_after_the_idle_window() {
        let dir = std::env::temp_dir().join(format!("orx-source-sweep-{}", uuid::Uuid::new_v4()));
        let store = Store::open_at(dir.clone()).unwrap();
        store.schedule_source_sweep("lab", None).unwrap();
        store
            .schedule_source_sweep("lab", Some("/scratch/orx"))
            .unwrap();
        assert!(store.due_source_sweeps().unwrap().is_empty());
        store
            .conn
            .execute("UPDATE remote_source_sweeps SET due_at = 0", [])
            .unwrap();
        let mut sweeps = store.due_source_sweeps().unwrap();
        sweeps.sort();
        assert_eq!(
            sweeps,
            [
                ("lab".to_string(), None),
                ("lab".to_string(), Some("/scratch/orx".to_string()))
            ]
        );
        store.finish_source_sweep("lab", None).unwrap();
        assert_eq!(store.due_source_sweeps().unwrap().len(), 1);
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
