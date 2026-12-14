use std::collections::HashMap;

use crate::commands::up::cmd::runs::{ProjectRuns, ProjectRunsQuery};
use crate::error::Result;
use crate::output::{format_duration, print_table};
use crate::plane::local_plane::invoke;
use crate::plane::Run;

pub async fn run(args: crate::RunsArgs) -> Result<()> {
    let project = args
        .project_id
        .as_deref()
        .unwrap_or(crate::local::resolve::CURRENT_PROJECT);
    let query = ProjectRunsQuery {
        experiment: args.experiment.clone(),
        stages: true,
    };
    let listing = invoke::<ProjectRuns>(&[project], &query).await?;
    let filtered: Vec<Run> = listing.runs.into_iter().map(|run| run.run).collect();
    let titles: HashMap<String, String> = listing
        .experiment_titles
        .into_iter()
        .filter_map(|(id, title)| Some((id, title.as_str()?.to_owned())))
        .collect();
    let stages: HashMap<String, Vec<orx_signals::Phase>> = listing
        .stages
        .unwrap_or_default()
        .into_iter()
        .map(|(id, phases)| Ok((id, serde_json::from_value(phases)?)))
        .collect::<Result<_>>()?;

    if filtered.is_empty() {
        println!("No runs found.");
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
                    format_duration(r.duration_secs())
                },
                crate::local::fmt_ago(r.updated_at),
            ]
        })
        .collect();

    print_table(
        &[
            "ID",
            "STATUS",
            "EXPERIMENT",
            "COMMIT",
            "DURATION",
            "UPDATED",
        ],
        &rows,
    );

    for run in &filtered {
        if let Some(phases) = stages.get(&run.id) {
            let stages: Vec<String> = phases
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
                println!("{}  stages: {}", run.id, stages.join(", "));
            }
        }

        for detail in [run.waiting_detail(), run.contact_detail()]
            .into_iter()
            .flatten()
        {
            println!("{}  {detail}", run.id);
        }
    }

    if !failures.is_empty() {
        println!();
        for (id, detail) in &failures {
            println!("{id}  {detail}");
        }
    }

    Ok(())
}
