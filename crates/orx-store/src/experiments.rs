use diesel::prelude::*;
use diesel::sql_types::{BigInt, Nullable, Text};
use serde::Serialize;

use super::artifacts::validate_deleted_runs;
use super::{now_ms, schema, RunFiles, Store, StoredRun};
use crate::error::{anyhow, Result};
use crate::model::LocalExperiment;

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
            Some(parent) => local_experiments::table
                .find(parent)
                .select(local_experiments::run_monitor_json)
                .first::<Option<serde_json::Value>>(&mut *self.conn())
                .optional()?
                .flatten(),
            None => None,
        };
        diesel::insert_into(local_experiments::table)
            .values((e, local_experiments::run_monitor_json.eq(monitor)))
            .execute(&mut *self.conn())?;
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

    pub fn delete_local_experiment_with(
        &self,
        id: &str,
        before_rows: impl FnOnce() -> Result<()>,
        files: &dyn RunFiles,
    ) -> Result<()> {
        self.while_deleting("experiment", || {
            self.delete_local_experiment_locked(id, before_rows, files)
        })
    }

    fn delete_local_experiment_locked(
        &self,
        id: &str,
        before_rows: impl FnOnce() -> Result<()>,
        files: &dyn RunFiles,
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
            self.orphan_fate(&run.id, true, files)?;
        }
        before_rows()?;
        self.cleanup_deleted_run_artifacts(&runs, "experiment", files)?;
        let tx = self.begin_immediate()?;
        self.queue_remote_cleanups("experiment_id", id, true)?;
        diesel::delete(schema::runs::table.filter(schema::runs::experiment_id.eq(id)))
            .execute(&mut *self.conn())?;
        diesel::delete(schema::local_experiments::table.find(id)).execute(&mut *self.conn())?;
        tx.commit()?;
        Ok(())
    }

    pub fn experiment_monitor_settings(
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

    pub fn run_patterns(&self, run: &str) -> Result<orx_signals::Config> {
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
            Some((experiment, raw)) => stored_patterns(&experiment, raw.as_ref()),
            None => Ok(orx_signals::Config::default()),
        }
    }

    pub fn patch_experiment_monitor_settings(
        &self,
        experiment: &str,
        expected: &str,
        patch: impl FnOnce(Option<&serde_json::Value>) -> Result<serde_json::Value>,
    ) -> Result<Option<serde_json::Value>> {
        let tx = self.begin_immediate()?;
        let current = self.experiment_monitor_settings(experiment)?;
        if etag(current.as_ref()) != expected {
            return Ok(None);
        }
        let next = patch(current.as_ref())?;
        diesel::update(schema::local_experiments::table.find(experiment))
            .set((
                schema::local_experiments::run_monitor_json.eq(&next),
                schema::local_experiments::updated_at.eq(bumped_updated_at()),
            ))
            .execute(&mut *self.conn())?;
        let desired = stored_patterns(experiment, Some(&next))?;
        if !stored_patterns(experiment, current.as_ref()).is_ok_and(|old| old == desired) {
            self.queue_signal_refolds(experiment)?;
        }
        tx.commit()?;
        Ok(Some(next))
    }
}

fn bumped_updated_at() -> diesel::expression::SqlLiteral<BigInt> {
    diesel::dsl::sql(&format!("MAX(updated_at + 1, {})", now_ms()))
}

pub fn etag(raw: Option<&serde_json::Value>) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(
        raw.map(serde_json::Value::to_string)
            .unwrap_or_default()
            .as_bytes(),
    );
    format!("\"{}\"", &format!("{digest:x}")[..16])
}

pub fn stored_patterns(
    experiment: &str,
    raw: Option<&serde_json::Value>,
) -> crate::error::Result<orx_signals::Config> {
    let Some(patterns) = raw.and_then(|settings| settings.get("patterns")) else {
        return Ok(orx_signals::Config::default());
    };
    let patterns = serde_json::from_value(patterns.clone()).map_err(|error| {
        crate::error::anyhow!("Experiment {experiment}'s patterns are unreadable: {error}")
    })?;
    Ok(orx_signals::Config {
        patterns,
        ..Default::default()
    })
}
