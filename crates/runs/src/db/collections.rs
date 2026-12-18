use super::schema;
use super::RunsDb;
use super::{remote_runs, runs_past_newest};
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Text};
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

#[derive(Clone, Copy)]
pub enum RunsOf<'a> {
    Run(&'a str),
    Experiment(&'a str),
    Project(&'a str),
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

macro_rules! backoff {
    ($attempts:expr, $retry_ms:expr, $max_ms:expr $(,)?) => {
        store_sql::least(
            $retry_ms.into_sql::<BigInt>()
                * store_sql::shift_left(
                    1_i64.into_sql::<BigInt>(),
                    store_sql::least($attempts, 10_i64.into_sql::<BigInt>()),
                ),
            $max_ms.into_sql::<BigInt>(),
        ) + now_ms().into_sql::<BigInt>()
    };
}

fn remote_collections_settled(conn: &mut SqliteConnection, run_id: &str) -> QueryResult<bool> {
    use schema::run_collections;
    diesel::select(diesel::dsl::not(diesel::dsl::exists(
        run_collections::table
            .filter(run_collections::run_id.eq(run_id))
            .filter(run_collections::done.eq(false)),
    )))
    .get_result(conn)
}

fn idle_remote_cleanups() -> schema::remote_cleanups::BoxedQuery<'static, diesel::sqlite::Sqlite> {
    use schema::{remote_cleanups, run_collections, runs};
    remote_cleanups::table
        .filter(diesel::dsl::not(diesel::dsl::exists(
            runs::table
                .filter(runs::id.eq(remote_cleanups::run_id))
                .filter(runs::contact.is_not_null().or(runs::status.eq_any([
                    "submitting",
                    "starting",
                    "running",
                ]))),
        )))
        .filter(diesel::dsl::not(diesel::dsl::exists(
            run_collections::table
                .filter(run_collections::run_id.eq(remote_cleanups::run_id))
                .filter(run_collections::done.eq(false)),
        )))
        .into_boxed()
}

fn eligible_remote_cleanups(
    conn: &mut SqliteConnection,
    query: schema::remote_cleanups::BoxedQuery<'_, diesel::sqlite::Sqlite>,
) -> QueryResult<Vec<RemoteCleanup>> {
    let idle = query
        .select(RemoteCleanup::as_select())
        .load::<RemoteCleanup>(conn)?;
    if idle.iter().all(|cleanup| cleanup.deleted) {
        return Ok(idle);
    }
    let past_newest = runs_past_newest(conn, remote_runs())?
        .into_iter()
        .map(|(id, _)| id)
        .collect::<std::collections::HashSet<_>>();
    Ok(idle
        .into_iter()
        .filter(|cleanup| cleanup.deleted || past_newest.contains(&cleanup.run_id))
        .collect())
}

impl RunsDb<'_> {
    pub fn queue_collections(self, run_id: &str) -> Result<()> {
        use schema::{run_collections, runs};
        let tx = self.begin_immediate()?;
        for (kind, next_attempt_at) in
            [(CollectionKind::Log, now_ms()), (CollectionKind::Signal, 0)]
        {
            diesel::insert_into(run_collections::table)
                .values(runs::table.filter(runs::id.eq(run_id)).select((
                    runs::id,
                    kind.as_str().into_sql::<Text>(),
                    next_attempt_at.into_sql::<BigInt>(),
                )))
                .into_columns((
                    run_collections::run_id,
                    run_collections::kind,
                    run_collections::next_attempt_at,
                ))
                .on_conflict_do_nothing()
                .execute(&mut *self.conn())?;
        }
        tx.commit()
    }

    pub fn finish_collection(self, run_id: &str, kind: CollectionKind) -> Result<()> {
        use diesel::upsert::excluded;
        use schema::{run_collections, runs};
        diesel::insert_into(run_collections::table)
            .values(runs::table.filter(runs::id.eq(run_id)).select((
                runs::id,
                kind.as_str().into_sql::<Text>(),
                true.into_sql::<Bool>(),
                (kind == CollectionKind::Log).into_sql::<Bool>(),
            )))
            .into_columns((
                run_collections::run_id,
                run_collections::kind,
                run_collections::done,
                run_collections::collected,
            ))
            .on_conflict((run_collections::run_id, run_collections::kind))
            .do_update()
            .set((
                run_collections::done.eq(true),
                run_collections::collected.eq(excluded(run_collections::collected)),
                run_collections::last_error.eq(None::<String>),
            ))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn queue_signal_refolds(self, experiment: &str) -> Result<()> {
        use diesel::sqlite::expression::dsl::json_type_with_path;
        use schema::{run_collections, runs};
        diesel::insert_into(run_collections::table)
            .values(
                runs::table
                    .filter(runs::experiment_id.eq(experiment))
                    .filter(runs::status.eq_any(["done", "failed", "cancelled", "lost"]))
                    .filter(json_type_with_path(runs::backend_json, "$.jobId").eq("text"))
                    .select((
                        runs::id,
                        CollectionKind::Signal.as_str().into_sql::<Text>(),
                        true.into_sql::<Bool>(),
                        true.into_sql::<Bool>(),
                    )),
            )
            .into_columns((
                run_collections::run_id,
                run_collections::kind,
                run_collections::done,
                run_collections::refold,
            ))
            .on_conflict((run_collections::run_id, run_collections::kind))
            .do_update()
            .set((
                run_collections::refold.eq(true),
                run_collections::attempts.eq(0),
                run_collections::next_attempt_at.eq(0),
            ))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn retry_collections_now(self, kind: CollectionKind, run_id: Option<&str>) -> Result<()> {
        use schema::run_collections;
        let unfinished = run_collections::table
            .filter(run_collections::kind.eq(kind.as_str()))
            .filter(
                run_collections::done
                    .eq(false)
                    .or(run_collections::refold.eq(true)),
            );
        let retry = run_collections::next_attempt_at.eq(0);
        match run_id {
            Some(run_id) => diesel::update(unfinished.filter(run_collections::run_id.eq(run_id)))
                .set(retry)
                .execute(&mut *self.conn())?,
            None => diesel::update(unfinished)
                .set(retry)
                .execute(&mut *self.conn())?,
        };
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
                run_collections::next_attempt_at.eq(backoff!(
                    run_collections::attempts,
                    COLLECTION_RETRY_MS,
                    COLLECTION_MAX_RETRY_MS
                )),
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
        let log = diesel::alias!(run_collections as log);
        let mut jobs = unfinished_collections(kind);
        if due {
            jobs = jobs.filter(run_collections::next_attempt_at.le(now_ms()));
            if kind == CollectionKind::Signal {
                jobs = jobs.filter(
                    run_collections::refold
                        .eq(true)
                        .or(diesel::dsl::not(diesel::dsl::exists(
                            log.filter(
                                log.field(run_collections::run_id)
                                    .eq(run_collections::run_id),
                            )
                            .filter(log.field(run_collections::done).eq(false))
                            .filter(log.field(run_collections::collected).eq(false))
                            .filter(
                                log.field(run_collections::kind)
                                    .eq(CollectionKind::Log.as_str()),
                            ),
                        ))),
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
        self.queue_remote_cleanups(RunsOf::Project(project_id), true)?;
        diesel::delete(schema::runs::table.filter(schema::runs::project_id.eq(project_id)))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn queue_remote_cleanups(self, runs: RunsOf<'_>, deleted: bool) -> Result<()> {
        use diesel::upsert::excluded;
        use schema::remote_cleanups;
        let tx = self.begin_immediate()?;
        let selected = match runs {
            RunsOf::Run(id) => schema::runs::table
                .filter(schema::runs::id.eq(id))
                .into_boxed(),
            RunsOf::Experiment(id) => schema::runs::table
                .filter(schema::runs::experiment_id.eq(id))
                .into_boxed(),
            RunsOf::Project(id) => schema::runs::table
                .filter(schema::runs::project_id.eq(id))
                .into_boxed(),
        };
        let found = selected
            .filter(remote_runs())
            .select((
                schema::runs::id,
                schema::runs::backend_json,
                schema::runs::launch_spec,
            ))
            .load::<(String, serde_json::Value, Option<serde_json::Value>)>(&mut *self.conn())?;
        let now = now_ms();
        for (run_id, mut backend, launch_spec) in found {
            if !deleted && !remote_collections_settled(&mut self.conn(), &run_id)? {
                continue;
            }
            let container = launch_spec
                .as_ref()
                .and_then(|spec| spec.get("options"))
                .and_then(|options| options.get("container"))
                .filter(|container| !container.is_null());
            if let (Some(container), Some(object)) = (container, backend.as_object_mut()) {
                object.insert("sshContainer".to_string(), container.clone());
            }
            diesel::insert_into(remote_cleanups::table)
                .values((
                    remote_cleanups::run_id.eq(&run_id),
                    remote_cleanups::backend_json.eq(&backend),
                    remote_cleanups::deleted.eq(deleted),
                    remote_cleanups::next_attempt_at.eq(now),
                ))
                .on_conflict(remote_cleanups::run_id)
                .do_update()
                .set((
                    remote_cleanups::backend_json.eq(excluded(remote_cleanups::backend_json)),
                    remote_cleanups::deleted.eq(store_sql::greatest(
                        remote_cleanups::deleted,
                        excluded(remote_cleanups::deleted),
                    )),
                    remote_cleanups::attempts.eq(0),
                    remote_cleanups::next_attempt_at.eq(excluded(remote_cleanups::next_attempt_at)),
                ))
                .execute(&mut *self.conn())?;
        }
        tx.commit()
    }

    pub fn queue_finished_remote_cleanup(self, run_id: &str) -> Result<()> {
        self.queue_remote_cleanups(RunsOf::Run(run_id), false)
    }

    pub fn due_remote_cleanups(self, limit: usize) -> Result<Vec<RemoteCleanup>> {
        use schema::remote_cleanups;
        let mut eligible = eligible_remote_cleanups(
            &mut self.conn(),
            idle_remote_cleanups()
                .filter(remote_cleanups::next_attempt_at.le(now_ms()))
                .order(remote_cleanups::next_attempt_at),
        )?;
        eligible.truncate(limit);
        Ok(eligible)
    }

    pub fn remote_cleanup_eligible(self, run_id: &str, deleted: bool) -> Result<bool> {
        use schema::remote_cleanups;
        Ok(!eligible_remote_cleanups(
            &mut self.conn(),
            idle_remote_cleanups()
                .filter(remote_cleanups::run_id.eq(run_id.to_string()))
                .filter(remote_cleanups::deleted.eq(deleted)),
        )?
        .is_empty())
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
            remote_cleanups::next_attempt_at.eq(backoff!(
                remote_cleanups::attempts,
                REMOTE_CLEANUP_RETRY_MS,
                REMOTE_CLEANUP_MAX_RETRY_MS,
            )),
        ))
        .execute(&mut *self.conn())?;
        Ok(())
    }
}
