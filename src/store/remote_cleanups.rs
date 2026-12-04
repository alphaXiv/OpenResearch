use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Text};

use super::artifacts::{runs_past_newest, REMOTE_RUNS};
use super::collections::backoff;
use super::{now_ms, schema, Store};
use crate::error::Result;

const REMOTE_CLEANUP_RETRY_MS: i64 = 5 * 60 * 1000;
const REMOTE_CLEANUP_MAX_RETRY_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Queryable, Selectable)]
#[diesel(table_name = schema::remote_cleanups, check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct RemoteCleanup {
    pub run_id: String,
    pub backend_json: serde_json::Value,
    pub deleted: bool,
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

impl Store {
    pub(super) fn queue_remote_cleanups(
        &self,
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

    pub(crate) fn queue_finished_remote_cleanup(&self, run_id: &str) -> Result<()> {
        self.queue_remote_cleanups("id", run_id, false)
    }

    pub(crate) fn due_remote_cleanups(&self, limit: usize) -> Result<Vec<RemoteCleanup>> {
        use schema::remote_cleanups;
        Ok(remote_cleanups::table
            .filter(remote_cleanups::next_attempt_at.le(now_ms()))
            .filter(diesel::dsl::sql::<Bool>(&remote_cleanup_eligibility()))
            .order(remote_cleanups::next_attempt_at)
            .limit(limit as i64)
            .select(RemoteCleanup::as_select())
            .load(&mut *self.conn())?)
    }

    pub(crate) fn remote_cleanup_eligible(&self, run_id: &str, deleted: bool) -> Result<bool> {
        use schema::remote_cleanups;
        Ok(diesel::select(diesel::dsl::exists(
            remote_cleanups::table
                .find(run_id)
                .filter(remote_cleanups::deleted.eq(deleted))
                .filter(diesel::dsl::sql::<Bool>(&remote_cleanup_eligibility())),
        ))
        .get_result(&mut *self.conn())?)
    }

    pub(crate) fn finish_remote_cleanup(&self, run_id: &str, deleted: bool) -> Result<()> {
        use schema::remote_cleanups;
        diesel::delete(
            remote_cleanups::table
                .find(run_id)
                .filter(remote_cleanups::deleted.eq(deleted)),
        )
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub(crate) fn defer_remote_cleanup(
        &self,
        run_id: &str,
        deleted: bool,
        error: &str,
    ) -> Result<()> {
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
