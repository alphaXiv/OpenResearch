use diesel::prelude::*;
use diesel::sql_types::{BigInt, Nullable, Text};
use serde::Serialize;

use super::artifacts::validate_deleted_runs;
use super::{now_ms, schema, Store, StoredRun};
use crate::error::{anyhow, Result};
use crate::local::model::LocalExperiment;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionExperiment {
    pub experiment: LocalExperiment,
    pub project_name: String,
    pub current_run: Option<StoredRun>,
}

impl Store {
    pub fn create_local_experiment(&self, e: &LocalExperiment) -> Result<()> {
        use schema::local_experiments;
        let tx = self.begin_immediate()?;
        let monitor = match &e.parent_experiment_id {
            Some(parent) => self.experiment_monitor_settings(parent)?,
            None => None,
        };
        diesel::insert_into(local_experiments::table)
            .values((e, local_experiments::run_monitor_json.eq(monitor)))
            .execute(&mut *self.conn())
            .map_err(|error| {
                super::projects::project_deleted(
                    &e.project_id,
                    "the experiment was not created",
                    error,
                )
            })?;
        tx.commit()
    }

    pub fn get_local_experiment(&self, id: &str) -> Result<Option<LocalExperiment>> {
        use schema::local_experiments;
        Ok(local_experiments::table
            .find(id)
            .select(LocalExperiment::as_select())
            .first(&mut *self.conn())
            .optional()?)
    }

    pub fn list_experiments_by_project(&self, project_id: &str) -> Result<Vec<LocalExperiment>> {
        use schema::local_experiments;
        Ok(local_experiments::table
            .filter(local_experiments::project_id.eq(project_id))
            .order(local_experiments::created_at.asc())
            .select(LocalExperiment::as_select())
            .load(&mut *self.conn())?)
    }

    pub fn list_experiments_by_chat_session(
        &self,
        session_id: &str,
    ) -> Result<Vec<SessionExperiment>> {
        #[derive(QueryableByName)]
        struct Related {
            #[diesel(embed)]
            experiment: LocalExperiment,
            #[diesel(sql_type = Text)]
            project_name: String,
            #[diesel(sql_type = Nullable<Text>)]
            current_run_id: Option<String>,
        }
        let related = diesel::sql_query(
            "WITH related AS (
                 SELECT id AS related_id FROM local_experiments WHERE chat_session_id = ?1
                 UNION SELECT experiment_id FROM runs WHERE chat_session_id = ?1
                 UNION SELECT runs.experiment_id FROM chat_runs c
                       JOIN runs ON runs.id = c.run_id WHERE c.chat_session_id = ?1
                       AND (c.subscribed_at IS NOT NULL OR c.woken_at IS NOT NULL)
             ), headline AS (
                 SELECT experiment_id AS current_experiment_id, id AS current_run_id, status AS current_status,
                        created_at AS current_created_at, ended_at AS current_ended_at,
                        ROW_NUMBER() OVER (
                            PARTITION BY experiment_id
                            ORDER BY status IN ('submitting', 'starting', 'running') DESC, created_at DESC, id DESC
                        ) AS current_rank
                 FROM runs WHERE experiment_id IN (SELECT related_id FROM related)
             )
             SELECT e.*, 'idle' AS agent_status, project_name, current_run_id
             FROM local_experiments e
             JOIN related ON related_id = e.id
             JOIN (SELECT id AS owner_id, name AS project_name FROM local_projects)
                  ON owner_id = e.project_id
             LEFT JOIN headline ON current_experiment_id = e.id AND current_rank = 1
             ORDER BY COALESCE(current_status IN ('submitting', 'starting', 'running'), 0) DESC,
                      e.archived ASC,
                      COALESCE(current_ended_at, current_created_at, e.created_at) DESC,
                      e.id ASC",
        )
        .bind::<Text, _>(session_id)
        .load::<Related>(&mut *self.conn())?;
        related
            .into_iter()
            .map(|row| {
                let current_run = row
                    .current_run_id
                    .map(|id| self.get_run(&id))
                    .transpose()?
                    .flatten();
                Ok(SessionExperiment {
                    experiment: row.experiment,
                    project_name: row.project_name,
                    current_run,
                })
            })
            .collect()
    }

    pub fn update_local_experiment(&self, e: &LocalExperiment) -> Result<()> {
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
        Ok(())
    }

    pub fn set_experiment_parent(&self, id: &str, parent: Option<&str>) -> Result<()> {
        use schema::local_experiments;
        diesel::update(local_experiments::table.find(id))
            .set((
                local_experiments::parent_experiment_id.eq(parent),
                local_experiments::updated_at.eq(bumped_updated_at()),
            ))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn set_experiments_archived(&self, ids: &[String], archived: bool) -> Result<Vec<String>> {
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
        tx.commit()?;
        Ok(changed)
    }

    pub fn delete_local_experiment(
        &self,
        id: &str,
        before_rows: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        self.while_deleting("experiment", || {
            self.delete_local_experiment_locked(id, before_rows)
        })
    }

    fn delete_local_experiment_locked(
        &self,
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
        self.queue_remote_cleanups("experiment_id", id, true)?;
        diesel::delete(schema::runs::table.filter(schema::runs::experiment_id.eq(id)))
            .execute(&mut *self.conn())?;
        diesel::delete(schema::local_experiments::table.find(id)).execute(&mut *self.conn())?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn experiment_monitor_settings(
        &self,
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

    pub(crate) fn run_patterns(&self, run: &str) -> Result<orx_signals::Config> {
        use schema::{local_experiments, runs};
        let settings = runs::table
            .left_join(local_experiments::table.on(local_experiments::id.eq(runs::experiment_id)))
            .filter(runs::id.eq(run))
            .select((
                runs::experiment_id,
                local_experiments::run_monitor_json.nullable(),
            ))
            .first::<(String, Option<serde_json::Value>)>(&mut *self.conn())
            .optional()?;
        match settings {
            Some((experiment, raw)) => {
                crate::engine::view::stored_patterns(&experiment, raw.as_ref())
            }
            None => Ok(orx_signals::Config::default()),
        }
    }

    pub(crate) fn patch_experiment_monitor_settings(
        &self,
        experiment: &str,
        expected: &str,
        patch: impl FnOnce(Option<&serde_json::Value>) -> Result<serde_json::Value>,
    ) -> Result<Option<serde_json::Value>> {
        let tx = self.begin_immediate()?;
        let current = self.experiment_monitor_settings(experiment)?;
        if crate::engine::view::etag(current.as_ref()) != expected {
            return Ok(None);
        }
        let next = patch(current.as_ref())?;
        diesel::update(schema::local_experiments::table.find(experiment))
            .set((
                schema::local_experiments::run_monitor_json.eq(&next),
                schema::local_experiments::updated_at.eq(bumped_updated_at()),
            ))
            .execute(&mut *self.conn())?;
        let desired = crate::engine::view::stored_patterns(experiment, Some(&next))?;
        if !crate::engine::view::stored_patterns(experiment, current.as_ref())
            .is_ok_and(|old| old == desired)
        {
            self.queue_signal_refolds(experiment)?;
        }
        tx.commit()?;
        Ok(Some(next))
    }
}

fn bumped_updated_at() -> diesel::expression::SqlLiteral<BigInt> {
    diesel::dsl::sql(&format!("MAX(updated_at + 1, {})", now_ms()))
}
