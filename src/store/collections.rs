use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Nullable, Text};

use super::{now_ms, schema, Store};
use crate::error::Result;

const COLLECTION_RETRY_MS: i64 = 60 * 1000;
const COLLECTION_MAX_RETRY_MS: i64 = 60 * 60 * 1000;
const COLLECTION_FAILED_AFTER: i64 = 7;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CollectionKind {
    Log,
    Signal,
}

impl CollectionKind {
    pub(crate) const ALL: [Self; 2] = [Self::Log, Self::Signal];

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

pub(super) fn backoff(retry_ms: i64, max_ms: i64) -> diesel::expression::SqlLiteral<BigInt> {
    diesel::dsl::sql(&format!(
        "{} + MIN({retry_ms} * (1 << MIN(attempts, 10)), {max_ms})",
        now_ms()
    ))
}

impl Store {
    pub(crate) fn queue_collections(&self, run_id: &str) -> Result<()> {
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

    pub(crate) fn finish_collection(&self, run_id: &str, kind: CollectionKind) -> Result<()> {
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

    pub(super) fn queue_signal_refolds(&self, experiment: &str) -> Result<()> {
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

    pub(crate) fn retry_collections_now(
        &self,
        kind: CollectionKind,
        run_id: Option<&str>,
    ) -> Result<()> {
        diesel::sql_query(
            "UPDATE run_collections SET next_attempt_at = 0
             WHERE kind = ?1 AND (done = 0 OR refold = 1) AND (?2 IS NULL OR run_id = ?2)",
        )
        .bind::<Text, _>(kind.as_str())
        .bind::<Nullable<Text>, _>(run_id)
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub(crate) fn defer_collection(
        &self,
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

    pub(crate) fn collection_pending(&self, run_id: &str, kind: CollectionKind) -> Result<bool> {
        Ok(diesel::select(diesel::dsl::exists(
            unfinished_collections(kind).filter(schema::run_collections::run_id.eq(run_id)),
        ))
        .get_result(&mut *self.conn())?)
    }

    pub(crate) fn pending_collections(
        &self,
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

    pub(crate) fn signal_refold_ready(&self, run: &str) -> Result<bool> {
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

    pub(crate) fn finish_signal_refold(
        &self,
        run: &str,
        config: &orx_signals::Config,
    ) -> Result<()> {
        use schema::run_collections;
        let tx = self.begin_immediate()?;
        if self.run_patterns(run)? == *config {
            diesel::update(run_collections::table.find((run, CollectionKind::Signal.as_str())))
                .set(run_collections::refold.eq(false))
                .execute(&mut *self.conn())?;
        }
        tx.commit()
    }

    pub(crate) fn signal_collection_retry_at(&self, run_id: &str) -> Result<Option<i64>> {
        use schema::run_collections;
        Ok(unfinished_collections(CollectionKind::Signal)
            .filter(run_collections::run_id.eq(run_id))
            .select(run_collections::next_attempt_at)
            .first(&mut *self.conn())
            .optional()?)
    }

    pub(crate) fn log_output_collected(&self, run_id: &str) -> Result<bool> {
        use schema::run_collections;
        Ok(run_collections::table
            .find((run_id, CollectionKind::Log.as_str()))
            .select(run_collections::collected)
            .first(&mut *self.conn())
            .optional()?
            .unwrap_or(false))
    }

    pub(crate) fn checkpoint_log_collection(&self, run_id: &str) -> Result<()> {
        use schema::run_collections;
        diesel::update(run_collections::table.find((run_id, CollectionKind::Log.as_str())))
            .set(run_collections::collected.eq(true))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub(crate) fn log_collection(&self, run_id: &str) -> Result<Option<(bool, Option<String>)>> {
        use schema::run_collections;
        Ok(unfinished_collections(CollectionKind::Log)
            .filter(run_collections::run_id.eq(run_id))
            .select((run_collections::attempts, run_collections::last_error))
            .first::<(i64, Option<String>)>(&mut *self.conn())
            .optional()?
            .map(|(attempts, error)| (attempts >= COLLECTION_FAILED_AFTER, error)))
    }
}
