use crate::commands::up::runs::{ListProjectRuns, ProjectRunsQuery};
use crate::commands::up::ProjectIdPath;
use crate::engine::run::Run;
use crate::plane::local_plane::invoke;
use system::error::Result;
use system::output::{format_duration, print_table};

pub async fn run(args: crate::RunsArgs) -> Result<()> {
    let project = args
        .project_id
        .as_deref()
        .unwrap_or(crate::local::resolve::CURRENT_PROJECT);
    let listing = invoke::<ListProjectRuns>(
        &ProjectIdPath {
            id: project.to_owned(),
        },
        &ProjectRunsQuery {
            stages: true,
            experiment: args.experiment.clone(),
        },
    )
    .await?;
    let filtered: Vec<Run> = listing.runs.into_iter().map(|run| run.run).collect();
    let stages: std::collections::HashMap<String, Vec<orx_signals::Phase>> =
        serde_json::from_value(serde_json::Value::Object(
            listing.stages.unwrap_or_default(),
        ))?;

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
                listing
                    .experiment_titles
                    .get(&r.experiment_id)
                    .and_then(serde_json::Value::as_str)
                    .map_or_else(|| r.experiment_id.clone(), str::to_owned),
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
