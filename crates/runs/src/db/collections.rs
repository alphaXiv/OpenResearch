use super::RunsDb;
use super::{runs_past_newest, REMOTE_RUNS};
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Nullable, Text};
use store::schema;
use system::error::Result;
use system::now_ms;

const COLLECTION_RETRY_MS: i64 = 60 * 1000;

const COLLECTION_MAX_RETRY_MS: i64 = 60 * 60 * 1000;

const COLLECTION_FAILED_AFTER: i64 = 7;

const REMOTE_CLEANUP_RETRY_MS: i64 = 5 * 60 * 1000;

const REMOTE_CLEANUP_MAX_RETRY_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CollectionKind {
    Log,
    Signal,
}

impl CollectionKind {
    pub const ALL: [Self; 2] = [Self::Log, Self::Signal];

    fn as_str(self) -> &'static str {
        match self {
            Self::Log => "log",
            Self::Signal => "signal",
        }
    }
}

impl std::fmt::Display for CollectionKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = schema::remote_cleanups, check_for_backend(diesel::sqlite::Sqlite))]
pub struct RemoteCleanup {
    pub run_id: String,
    pub backend_json: serde_json::Value,
    pub deleted: bool,
}

fn unfinished_collections(
    kind: CollectionKind,
) -> schema::run_collections::BoxedQuery<'static, diesel::sqlite::Sqlite> {
    use schema::run_collections;
    run_collections::table
        .filter(run_collections::kind.eq(kind.as_str()))
        .filter(
            run_collections::done
                .eq(false)
                .or(run_collections::refold.eq(true)),
        )
        .into_boxed()
}

fn backoff(retry_ms: i64, max_ms: i64) -> diesel::expression::SqlLiteral<BigInt> {
    diesel::dsl::sql(&format!(
        "{} + MIN({retry_ms} * (1 << MIN(attempts, 10)), {max_ms})",
        now_ms()
    ))
}

fn remote_collections_settled(run_id: &'static str) -> String {
    format!("NOT EXISTS (SELECT 1 FROM run_collections WHERE run_id = {run_id} AND done = 0)")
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

impl RunsDb<'_> {
    pub fn queue_collections(self, run_id: &str) -> Result<()> {
        diesel::sql_query(
            "INSERT INTO run_collections (run_id, kind, next_attempt_at)
             SELECT id, ?2, ?3 FROM runs WHERE id = ?1
             UNION ALL SELECT id, ?4, 0 FROM runs WHERE id = ?1
             ON CONFLICT(run_id, kind) DO NOTHING",
        )
        .bind::<Text, _>(run_id)
        .bind::<Text, _>(CollectionKind::Log.as_str())
        .bind::<BigInt, _>(now_ms())
        .bind::<Text, _>(CollectionKind::Signal.as_str())
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn finish_collection(self, run_id: &str, kind: CollectionKind) -> Result<()> {
        diesel::sql_query(
            "INSERT INTO run_collections (run_id, kind, done, collected)
             SELECT id, ?2, 1, ?3 FROM runs WHERE id = ?1
             ON CONFLICT(run_id, kind) DO UPDATE
             SET done = 1, collected = excluded.collected, last_error = NULL",
        )
        .bind::<Text, _>(run_id)
        .bind::<Text, _>(kind.as_str())
        .bind::<Bool, _>(kind == CollectionKind::Log)
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn queue_signal_refolds(self, experiment: &str) -> Result<()> {
        diesel::sql_query(
            "INSERT INTO run_collections (run_id, kind, done, refold)
             SELECT id, ?2, 1, 1 FROM runs WHERE experiment_id = ?1
               AND status IN ('done', 'failed', 'cancelled', 'lost')
               AND json_type(backend_json, '$.jobId') = 'text'
             ON CONFLICT(run_id, kind) DO UPDATE SET refold = 1, attempts = 0, next_attempt_at = 0",
        )
        .bind::<Text, _>(experiment)
        .bind::<Text, _>(CollectionKind::Signal.as_str())
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn retry_collections_now(self, kind: CollectionKind, run_id: Option<&str>) -> Result<()> {
        diesel::sql_query(
            "UPDATE run_collections SET next_attempt_at = 0
             WHERE kind = ?1 AND (done = 0 OR refold = 1) AND (?2 IS NULL OR run_id = ?2)",
        )
        .bind::<Text, _>(kind.as_str())
        .bind::<Nullable<Text>, _>(run_id)
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn defer_collection(
        self,
        run_id: &str,
        kind: CollectionKind,
        error: Option<&str>,
    ) -> Result<bool> {
        use schema::run_collections;
        let attempts: i64 = diesel::update(run_collections::table.find((run_id, kind.as_str())))
            .set((
                run_collections::attempts.eq(run_collections::attempts + 1),
                run_collections::last_error.eq(error),
                run_collections::next_attempt_at
                    .eq(backoff(COLLECTION_RETRY_MS, COLLECTION_MAX_RETRY_MS)),
            ))
            .returning(run_collections::attempts)
            .get_result(&mut *self.conn())?;
        Ok(attempts >= COLLECTION_FAILED_AFTER)
    }

    pub fn collection_pending(self, run_id: &str, kind: CollectionKind) -> Result<bool> {
        Ok(diesel::select(diesel::dsl::exists(
            unfinished_collections(kind).filter(schema::run_collections::run_id.eq(run_id)),
        ))
        .get_result(&mut *self.conn())?)
    }

    pub fn pending_collections(
        self,
        kind: CollectionKind,
        due: bool,
        limit: i64,
    ) -> Result<Vec<String>> {
        use schema::run_collections;
        let mut jobs = unfinished_collections(kind);
        if due {
            jobs = jobs.filter(run_collections::next_attempt_at.le(now_ms()));
            if kind == CollectionKind::Signal {
                jobs = jobs.filter(
                    run_collections::refold.eq(true).or(diesel::dsl::sql::<Bool>(
                        "NOT EXISTS (SELECT 1 FROM run_collections l WHERE l.run_id = run_collections.run_id
                         AND l.done = 0 AND l.collected = 0 AND l.kind = ",
                    )
                    .bind::<Text, _>(CollectionKind::Log.as_str())
                    .sql(")")),
                );
            }
        }
        Ok(jobs
            .order(run_collections::next_attempt_at)
            .limit(limit)
            .select(run_collections::run_id)
            .load(&mut *self.conn())?)
    }

    pub fn signal_refold_ready(self, run: &str) -> Result<bool> {
        use diesel::dsl::{exists, not};
        use schema::run_collections;
        let refold = run_collections::table
            .find((run, CollectionKind::Signal.as_str()))
            .filter(run_collections::refold.eq(true));
        let log_due = run_collections::table
            .find((run, CollectionKind::Log.as_str()))
            .filter(run_collections::done.eq(false))
            .filter(run_collections::next_attempt_at.le(now_ms()));
        Ok(diesel::select(exists(refold).and(not(exists(log_due))))
            .get_result(&mut *self.conn())?)
    }

    pub fn finish_signal_refold(
        self,
        run: &str,
        unchanged: impl FnOnce(&store::Store) -> Result<bool>,
    ) -> Result<()> {
        use schema::run_collections;
        let tx = self.begin_immediate()?;
        if unchanged(self.0)? {
            diesel::update(run_collections::table.find((run, CollectionKind::Signal.as_str())))
                .set(run_collections::refold.eq(false))
                .execute(&mut *self.conn())?;
        }
        tx.commit()
    }

    pub fn signal_collection_retry_at(self, run_id: &str) -> Result<Option<i64>> {
        use schema::run_collections;
        Ok(unfinished_collections(CollectionKind::Signal)
            .filter(run_collections::run_id.eq(run_id))
            .select(run_collections::next_attempt_at)
            .first(&mut *self.conn())
            .optional()?)
    }

    pub fn log_output_collected(self, run_id: &str) -> Result<bool> {
        use schema::run_collections;
        Ok(run_collections::table
            .find((run_id, CollectionKind::Log.as_str()))
            .select(run_collections::collected)
            .first(&mut *self.conn())
            .optional()?
            .unwrap_or(false))
    }

    pub fn checkpoint_log_collection(self, run_id: &str) -> Result<()> {
        use schema::run_collections;
        diesel::update(run_collections::table.find((run_id, CollectionKind::Log.as_str())))
            .set(run_collections::collected.eq(true))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn log_collection(self, run_id: &str) -> Result<Option<(bool, Option<String>)>> {
        use schema::run_collections;
        Ok(unfinished_collections(CollectionKind::Log)
            .filter(run_collections::run_id.eq(run_id))
            .select((run_collections::attempts, run_collections::last_error))
            .first::<(i64, Option<String>)>(&mut *self.conn())
            .optional()?
            .map(|(attempts, error)| (attempts >= COLLECTION_FAILED_AFTER, error)))
    }

    pub fn delete_project_runs(self, project_id: &str) -> Result<()> {
        self.queue_remote_cleanups("project_id", project_id, true)?;
        diesel::delete(schema::runs::table.filter(schema::runs::project_id.eq(project_id)))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn queue_remote_cleanups(
        self,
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
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn queue_finished_remote_cleanup(self, run_id: &str) -> Result<()> {
        self.queue_remote_cleanups("id", run_id, false)
    }

    pub fn due_remote_cleanups(self, limit: usize) -> Result<Vec<RemoteCleanup>> {
        use schema::remote_cleanups;
        Ok(remote_cleanups::table
            .filter(remote_cleanups::next_attempt_at.le(now_ms()))
            .filter(diesel::dsl::sql::<Bool>(&remote_cleanup_eligibility()))
            .order(remote_cleanups::next_attempt_at)
            .limit(limit as i64)
            .select(RemoteCleanup::as_select())
            .load(&mut *self.conn())?)
    }

    pub fn remote_cleanup_eligible(self, run_id: &str, deleted: bool) -> Result<bool> {
        use schema::remote_cleanups;
        Ok(diesel::select(diesel::dsl::exists(
            remote_cleanups::table
                .find(run_id)
                .filter(remote_cleanups::deleted.eq(deleted))
                .filter(diesel::dsl::sql::<Bool>(&remote_cleanup_eligibility())),
        ))
        .get_result(&mut *self.conn())?)
    }

    pub fn finish_remote_cleanup(self, run_id: &str, deleted: bool) -> Result<()> {
        use schema::remote_cleanups;
        diesel::delete(
            remote_cleanups::table
                .find(run_id)
                .filter(remote_cleanups::deleted.eq(deleted)),
        )
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn defer_remote_cleanup(self, run_id: &str, deleted: bool, error: &str) -> Result<()> {
        use schema::remote_cleanups;
        diesel::update(
            remote_cleanups::table
                .find(run_id)
                .filter(remote_cleanups::deleted.eq(deleted)),
        )
        .set((
            remote_cleanups::attempts.eq(remote_cleanups::attempts + 1),
            remote_cleanups::last_error.eq(error),
            remote_cleanups::next_attempt_at.eq(backoff(
                REMOTE_CLEANUP_RETRY_MS,
                REMOTE_CLEANUP_MAX_RETRY_MS,
            )),
        ))
        .execute(&mut *self.conn())?;
        Ok(())
    }
}
