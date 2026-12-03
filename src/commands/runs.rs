use std::fmt::Write as _;

use crate::commands::up::cli::{self, Caller, Reply};
use crate::error::Result;
use crate::output::{format_duration, table};
use crate::plane::Run;
use crate::store::Store;

pub async fn run(args: crate::RunsArgs) -> Result<()> {
    cli::ask(cli::Command::Runs {
        project_id: args.project_id,
        experiment: args.experiment,
    })
    .await?;
    Ok(())
}

pub(crate) fn answer(
    store: &Store,
    caller: &Caller,
    project_id: Option<&str>,
    experiment: Option<&str>,
    reply: &mut Reply,
) -> Result<()> {
    let project = crate::local::resolve::resolve_project_or_current(store, caller, project_id)?;
    let titles: std::collections::HashMap<_, _> = store
        .list_experiments_by_project(&project.id)?
        .into_iter()
        .map(|exp| (exp.id.clone(), exp.display_name().to_string()))
        .collect();
    let filtered: Vec<Run> = store
        .list_runs_by_project(&project.id)?
        .iter()
        .filter(|run| experiment.is_none_or(|id| run.experiment_id == id))
        .map(|run| Run::with_store_state(store, run))
        .collect::<Result<_>>()?;
    if filtered.is_empty() {
        writeln!(reply.out, "No runs found.")?;
        return Ok(());
    }

    let failures: Vec<(String, String)> = filtered
        .iter()
        .filter_map(|r| r.failure_detail().map(|d| (r.id.clone(), d)))
        .collect();

    let rows: Vec<Vec<String>> = filtered
        .iter()
        .map(|r| {
            vec![
                r.id.clone(),
                r.display_status().into(),
                titles
                    .get(&r.experiment_id)
                    .cloned()
                    .unwrap_or_else(|| r.experiment_id.clone()),
                match &r.commit_sha {
                    Some(sha) => sha.chars().take(7).collect::<String>(),
                    None => "—".to_string(),
                },
                if r.never_started() {
                    "—".to_string()
                } else {
                    format_duration(r.duration_secs)
                },
                r.updated_display.clone(),
            ]
        })
        .collect();

    reply.out.push_str(&table(
        &[
            "ID",
            "STATUS",
            "EXPERIMENT",
            "COMMIT",
            "DURATION",
            "UPDATED",
        ],
        &rows,
    ));

    for run in &filtered {
        if let Some(snapshot) = crate::engine::monitor::checkpoint(store, &run.id)? {
            let stages: Vec<String> = snapshot
                .phases
                .iter()
                .map(|phase| {
                    let duration = match (phase.started_at, phase.ended_at) {
                        (Some(start), Some(end)) if end >= start => {
                            format_duration((end - start) / 1000)
                        }
                        _ => "unknown".to_owned(),
                    };
                    format!("{} {duration}", phase.name)
                })
                .collect();
            if !stages.is_empty() {
                writeln!(reply.out, "{}  stages: {}", run.id, stages.join(", "))?;
            }
        }

        for detail in [run.waiting_detail(), run.contact_detail()]
            .into_iter()
            .flatten()
        {
            writeln!(reply.out, "{}  {detail}", run.id)?;
        }
    }

    if !failures.is_empty() {
        writeln!(reply.out)?;
        for (id, detail) in &failures {
            writeln!(reply.out, "{id}  {detail}")?;
        }
    }

    Ok(())
}
