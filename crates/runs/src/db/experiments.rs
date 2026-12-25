use super::rows::ExperimentRow;
use super::schema;
use super::validate_deleted_runs;
use super::RunsDb;
use compute::StoredRun;
use diesel::prelude::*;
use diesel::sql_types::BigInt;
use serde::Serialize;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};
use store::LocalExperiment;
use system::error::{anyhow, Result};
use system::now_ms;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionExperiment {
    pub experiment: LocalExperiment,
    pub project_name: String,
    pub current_run: Option<StoredRun>,
}

const COMMITS_WITHIN: Duration = Duration::from_secs(30);

static WRITTEN_AT: Mutex<Option<Instant>> = Mutex::new(None);

fn experiments_written() {
    *WRITTEN_AT.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
}

pub fn experiments_may_differ_since(read_at: Instant) -> bool {
    WRITTEN_AT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .is_some_and(|written_at| written_at + COMMITS_WITHIN >= read_at)
}

pub fn experiments(store: &store::Store, project_id: &str) -> Result<Vec<LocalExperiment>> {
    use schema::local_experiments;
    Ok(local_experiments::table
        .filter(local_experiments::project_id.eq(project_id))
        .order(local_experiments::created_at.asc())
        .select(ExperimentRow::as_select())
        .load::<ExperimentRow>(&mut *store.conn())?
        .into_iter()
        .map(LocalExperiment::from)
        .collect())
}

impl RunsDb<'_> {
    pub fn create_local_experiment(self, e: &LocalExperiment) -> Result<()> {
        use schema::local_experiments;
        let tx = self.begin_immediate()?;
        let monitor = match &e.parent_experiment_id {
            Some(parent) => local_experiments::table
                .find(parent)
                .select(local_experiments::run_monitor_json)
                .first::<Option<serde_json::Value>>(&mut *self.conn())
                .optional()?
                .flatten(),
            None => None,
        };
        diesel::insert_into(local_experiments::table)
            .values((
                ExperimentRow::from(e),
                local_experiments::run_monitor_json.eq(monitor),
            ))
            .execute(&mut *self.conn())?;
        experiments_written();
        tx.commit()
    }

    pub fn get_local_experiment(self, id: &str) -> Result<Option<LocalExperiment>> {
        use schema::local_experiments;
        Ok(local_experiments::table
            .find(id)
            .select(ExperimentRow::as_select())
            .first::<ExperimentRow>(&mut *self.conn())
            .optional()?
            .map(LocalExperiment::from))
    }

    pub fn list_experiments_by_chat_session(
        self,
        session_id: &str,
    ) -> Result<Vec<SessionExperiment>> {
        use schema::{chat_runs, local_experiments, runs};
        const ACTIVE: [&str; 3] = ["submitting", "starting", "running"];
        let mut conn = self.conn();
        let mut related = local_experiments::table
            .filter(local_experiments::chat_session_id.eq(session_id))
            .select(local_experiments::id)
            .load::<String>(&mut *conn)?;
        related.extend(
            runs::table
                .filter(runs::chat_session_id.eq(session_id))
                .select(runs::experiment_id)
                .load::<String>(&mut *conn)?,
        );
        related.extend(
            chat_runs::table
                .inner_join(runs::table.on(runs::id.eq(chat_runs::run_id)))
                .filter(chat_runs::chat_session_id.eq(session_id))
                .filter(
                    chat_runs::subscribed_at
                        .is_not_null()
                        .or(chat_runs::woken_at.is_not_null()),
                )
                .select(runs::experiment_id)
                .load::<String>(&mut *conn)?,
        );
        related.sort();
        related.dedup();
        let mut headlines = std::collections::HashMap::<String, (bool, i64, String, i64)>::new();
        for (experiment_id, id, status, created_at, ended_at) in runs::table
            .filter(runs::experiment_id.eq_any(&related))
            .select((
                runs::experiment_id,
                runs::id,
                runs::status,
                runs::created_at,
                runs::ended_at,
            ))
            .load::<(String, String, String, i64, Option<i64>)>(&mut *conn)?
        {
            let active = ACTIVE.contains(&status.as_str());
            let candidate = (active, created_at, id, ended_at.unwrap_or(created_at));
            match headlines.get(&experiment_id) {
                Some(best) if (best.0, best.1, &best.2) >= (active, created_at, &candidate.2) => {}
                _ => {
                    headlines.insert(experiment_id, candidate);
                }
            }
        }
        let mut found = local_experiments::table
            .filter(local_experiments::id.eq_any(&related))
            .select((
                ExperimentRow::as_select(),
                ::projects::project_name(store_sql::fragment(local_experiments::project_id)),
            ))
            .load::<(ExperimentRow, Option<String>)>(&mut *conn)?
            .into_iter()
            .filter_map(|(experiment, name)| Some((LocalExperiment::from(experiment), name?)))
            .collect::<Vec<_>>();
        drop(conn);
        let order = |experiment: &LocalExperiment| {
            let headline = headlines.get(&experiment.id);
            (
                std::cmp::Reverse(headline.is_some_and(|run| run.0)),
                experiment.archived,
                std::cmp::Reverse(headline.map_or(experiment.created_at, |run| run.3)),
            )
        };
        found.sort_by(|(a, _), (b, _)| order(a).cmp(&order(b)).then_with(|| a.id.cmp(&b.id)));
        found
            .into_iter()
            .map(|(experiment, project_name)| {
                let current_run = headlines
                    .get(&experiment.id)
                    .map(|run| self.get_run(&run.2))
                    .transpose()?
                    .flatten();
                Ok(SessionExperiment {
                    experiment,
                    project_name,
                    current_run,
                })
            })
            .collect()
    }

    pub fn update_local_experiment(self, e: &LocalExperiment) -> Result<()> {
        use schema::local_experiments;
        diesel::update(local_experiments::table.find(&e.id))
            .set((
                local_experiments::slug.eq(&e.slug),
                local_experiments::branch_name.eq(&e.branch_name),
                local_experiments::title.eq(&e.title),
                local_experiments::description.eq(&e.description),
                local_experiments::run_command.eq(&e.run_command),
                local_experiments::updated_at.eq(now_ms()),
            ))
            .execute(&mut *self.conn())?;
        experiments_written();
        Ok(())
    }

    pub fn set_experiment_parent(self, id: &str, parent: Option<&str>) -> Result<()> {
        use schema::local_experiments;
        diesel::update(local_experiments::table.find(id))
            .set((
                local_experiments::parent_experiment_id.eq(parent),
                local_experiments::updated_at.eq(bumped_updated_at()),
            ))
            .execute(&mut *self.conn())?;
        experiments_written();
        Ok(())
    }

    pub fn set_experiments_archived(self, ids: &[String], archived: bool) -> Result<Vec<String>> {
        use schema::local_experiments;
        let tx = self.begin_immediate()?;
        let mut changed = Vec::new();
        for id in ids {
            let rows = diesel::update(
                local_experiments::table
                    .find(id)
                    .filter(local_experiments::archived.ne(archived)),
            )
            .set((
                local_experiments::archived.eq(archived),
                local_experiments::updated_at.eq(bumped_updated_at()),
            ))
            .execute(&mut *self.conn())?;
            if rows > 0 {
                changed.push(id.clone());
            }
        }
        experiments_written();
        tx.commit()?;
        Ok(changed)
    }

    pub fn delete_local_experiment(
        self,
        leases: &system::lease::Leases,
        id: &str,
        before_rows: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        self.while_deleting(leases, "experiment", || {
            self.delete_local_experiment_locked(id, before_rows)
        })
    }

    fn delete_local_experiment_locked(
        self,
        id: &str,
        before_rows: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        if self.get_local_experiment(id)?.is_none() {
            return Err(anyhow!("Experiment {id} not found."));
        }
        let children: i64 = schema::local_experiments::table
            .filter(schema::local_experiments::parent_experiment_id.eq(id))
            .count()
            .get_result(&mut *self.conn())?;
        if children > 0 {
            return Err(anyhow!(
                "Experiment {id} has {children} child experiment(s); delete them or move them with `orx exp move` first."
            ));
        }
        let runs = self.list_runs_by_experiment(id)?;
        if runs
            .iter()
            .any(|run| !super::is_terminal_status(&run.status))
        {
            return Err(anyhow!(
                "Cannot delete this experiment while its runs are still in flight."
            ));
        }
        validate_deleted_runs(&runs)?;
        self.validate_run_artifact_roots()?;
        for run in &runs {
            self.orphan_fate(&run.id, true)?;
        }
        before_rows()?;
        self.cleanup_deleted_run_artifacts(&runs, "experiment")?;
        let tx = self.begin_immediate()?;
        self.queue_remote_cleanups(super::RunsOf::Experiment(id), true)?;
        diesel::delete(schema::runs::table.filter(schema::runs::experiment_id.eq(id)))
            .execute(&mut *self.conn())?;
        diesel::delete(schema::local_experiments::table.find(id)).execute(&mut *self.conn())?;
        tx.commit()?;
        Ok(())
    }

    pub fn experiment_monitor_settings(
        self,
        experiment: &str,
    ) -> Result<Option<serde_json::Value>> {
        use schema::local_experiments;
        Ok(local_experiments::table
            .find(experiment)
            .select(local_experiments::run_monitor_json)
            .first::<Option<serde_json::Value>>(&mut *self.conn())
            .optional()?
            .flatten())
    }

    pub fn run_monitor_settings(
        self,
        run: &str,
    ) -> Result<Option<(String, Option<serde_json::Value>)>> {
        use schema::{local_experiments, runs};
        Ok(runs::table
            .left_join(local_experiments::table.on(local_experiments::id.eq(runs::experiment_id)))
            .filter(runs::id.eq(run))
            .select((
                runs::experiment_id,
                local_experiments::run_monitor_json.nullable(),
            ))
            .first::<(String, Option<serde_json::Value>)>(&mut *self.conn())
            .optional()?)
    }

    pub fn patch_experiment_monitor_settings(
        self,
        experiment: &str,
        patch: impl FnOnce(Option<&serde_json::Value>) -> Result<Option<(serde_json::Value, bool)>>,
    ) -> Result<Option<serde_json::Value>> {
        let tx = self.begin_immediate()?;
        let current = self.experiment_monitor_settings(experiment)?;
        let Some((next, refold)) = patch(current.as_ref())? else {
            return Ok(None);
        };
        diesel::update(schema::local_experiments::table.find(experiment))
            .set((
                schema::local_experiments::run_monitor_json.eq(&next),
                schema::local_experiments::updated_at.eq(bumped_updated_at()),
            ))
            .execute(&mut *self.conn())?;
        experiments_written();
        if refold {
            self.queue_signal_refolds(experiment)?;
        }
        tx.commit()?;
        Ok(Some(next))
    }
}

type BumpedUpdatedAt = store_sql::greatest<
    BigInt,
    diesel::helper_types::Add<schema::local_experiments::updated_at, i64>,
    diesel::dsl::AsExprOf<i64, BigInt>,
>;

fn bumped_updated_at() -> BumpedUpdatedAt {
    store_sql::greatest(
        schema::local_experiments::updated_at + 1_i64,
        now_ms().into_sql::<BigInt>(),
    )
}
