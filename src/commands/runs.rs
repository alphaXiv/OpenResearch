use std::collections::HashMap;

use crate::error::Result;
use crate::output::{format_duration, print_table};
use crate::plane::local_plane::api;
use crate::plane::Run;

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Listing {
    runs: Vec<Run>,
    experiment_titles: HashMap<String, String>,
    stages: HashMap<String, Vec<orx_signals::Phase>>,
}

pub async fn run(args: crate::RunsArgs) -> Result<()> {
    let project = args
        .project_id
        .as_deref()
        .unwrap_or(crate::local::resolve::CURRENT_PROJECT);
    let mut path = format!("projects/{}/runs?stages=true", urlencoding::encode(project));
    if let Some(experiment) = &args.experiment {
        path.push_str(&format!("&experiment={}", urlencoding::encode(experiment)));
    }
    let listing: Listing = serde_json::from_value(api(reqwest::Method::GET, &path, None).await?)?;
    let filtered = listing.runs;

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
        if let Some(phases) = listing.stages.get(&run.id) {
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
