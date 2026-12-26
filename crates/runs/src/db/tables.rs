use super::chat_runs::active;
use super::schema::{local_experiments, run_notices, runs};
use diesel::dsl::{count, count_star, max};
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Nullable, Text};
use diesel::AggregateExpressionMethods;
use std::path::Path;
use store::{LocalExperiment, Store};
use store_sql::{fragment, Fragment};
use system::error::Result;

pub struct RunTables;

pub struct ProjectCounts {
    pub experiments: i64,
    pub runs: i64,
    pub active_runs: i64,
}

pub fn project_counts(store: &Store, project_id: &str) -> Result<ProjectCounts> {
    let mut conn = store.conn();
    Ok(ProjectCounts {
        experiments: local_experiments::table
            .filter(local_experiments::project_id.eq(project_id))
            .count()
            .get_result(&mut *conn)?,
        runs: runs::table
            .filter(runs::project_id.eq(project_id))
            .count()
            .get_result(&mut *conn)?,
        active_runs: runs::table
            .filter(active())
            .select((runs::project_id, runs::status))
            .load::<(String, String)>(&mut *conn)?
            .into_iter()
            .filter(|(project, status)| project == project_id && status != "submitting")
            .count() as i64,
    })
}

pub fn count_active_runs(
    store: &Store,
    processes_alive: impl Fn(&Path) -> Result<bool>,
) -> Result<usize> {
    let active = runs::table
        .filter(active())
        .select(runs::id)
        .load::<String>(&mut *store.conn())?
        .into_iter()
        .collect::<std::collections::HashSet<_>>();
    let mut count = active.len();
    let entries = match std::fs::read_dir(store.data_dir().join("local-runs")) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(count),
        Err(_) => return Ok(count + 1),
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => return Ok(count + 1),
        };
        if active.contains(entry.file_name().to_string_lossy().as_ref()) {
            continue;
        }
        if processes_alive(&entry.path()).unwrap_or(true) {
            count += 1;
        }
    }
    Ok(count)
}

impl store::RunTables for RunTables {
    fn confirm_flag_wake_delivery(
        &self,
        store: &Store,
        session_id: &str,
        client_turn_id: &str,
        now: i64,
    ) -> Result<()> {
        diesel::update(
            run_notices::table
                .filter(run_notices::kind.eq("watch_flag"))
                .filter(run_notices::delivered_at.is_null())
                .filter(run_notices::retired_at.is_null())
                .filter(run_notices::chat_session_id.eq(session_id))
                .filter(run_notices::client_turn_id.eq(client_turn_id)),
        )
        .set((
            run_notices::delivered_at.eq(now),
            run_notices::next_delivery_at.eq(None::<i64>),
        ))
        .execute(&mut *store.conn())?;
        Ok(())
    }

    fn drop_telemetry_reports(&self, store: &Store) -> Result<()> {
        diesel::update(runs::table.filter(runs::telemetry_report.is_not_null()))
            .set(runs::telemetry_report.eq(None::<serde_json::Value>))
            .execute(&mut *store.conn())?;
        Ok(())
    }

    fn experiments(&self, store: &Store, project_id: &str) -> Result<Vec<LocalExperiment>> {
        super::experiments(store, project_id)
    }

    fn running_experiment_count(&self, project: Fragment<Text>) -> Fragment<Nullable<BigInt>> {
        let experiments = diesel::alias!(local_experiments as experiments);
        fragment(
            runs::table
                .filter(diesel::dsl::exists(
                    experiments
                        .filter(
                            experiments
                                .field(local_experiments::id)
                                .eq(runs::experiment_id),
                        )
                        .filter(
                            experiments
                                .field(local_experiments::project_id)
                                .eq(runs::project_id),
                        ),
                ))
                .filter(runs::status.eq_any(["starting", "running"]))
                .filter(runs::project_id.eq(project))
                .select(count(runs::experiment_id).aggregate_distinct())
                .single_value(),
        )
    }

    fn experiment_count(&self, project: Fragment<Text>) -> Fragment<Nullable<BigInt>> {
        fragment(
            local_experiments::table
                .filter(local_experiments::project_id.eq(project))
                .select(count_star())
                .single_value(),
        )
    }

    fn last_experiment_update(&self, project: Fragment<Text>) -> Fragment<Nullable<BigInt>> {
        fragment(
            local_experiments::table
                .filter(local_experiments::project_id.eq(project))
                .select(max(local_experiments::updated_at))
                .single_value(),
        )
    }

    fn last_run_update(&self, project: Fragment<Text>) -> Fragment<Nullable<BigInt>> {
        fragment(
            runs::table
                .filter(runs::project_id.eq(project))
                .select(max(runs::updated_at))
                .single_value(),
        )
    }
}

pub fn chat_has_active_run(session: Fragment<Text>) -> Fragment<Nullable<diesel::sql_types::Bool>> {
    use super::schema::chat_runs;
    fragment(
        session
            .clone()
            .nullable()
            .eq_any(runs::table.filter(active()).select(runs::chat_session_id))
            .or(session.eq_any(
                chat_runs::table
                    .inner_join(runs::table)
                    .filter(chat_runs::subscribed_at.is_not_null())
                    .filter(active())
                    .select(chat_runs::chat_session_id),
            )),
    )
}
