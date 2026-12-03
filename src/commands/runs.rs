use serde_json::json;

use crate::error::Result;
use crate::output::{format_duration, table};
use crate::plane::local_plane::ApiClient;
use crate::plane::Run;

pub async fn run(args: crate::RunsArgs) -> Result<()> {
    let project = args
        .project_id
        .as_deref()
        .unwrap_or(crate::local::resolve::CURRENT_PROJECT);
    let mut path = format!("projects/{}/runs?stages=true", urlencoding::encode(project));
    if let Some(experiment) = &args.experiment {
        path.push_str(&format!("&experiment={}", urlencoding::encode(experiment)));
    }
    let listed = ApiClient::discover()
        .await?
        .call(reqwest::Method::GET, &path, None)
        .await?;
    let rows = listed["runs"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    if rows.is_empty() {
        println!("No runs found.");
        return Ok(());
    }

    let runs: Vec<Run> = rows
        .iter()
        .map(|row| {
            let mut row = row.clone();
            if row["contact"].is_null() {
                row["contact"] = json!({ "type": "live" });
            }
            row["updatedDisplay"] = json!(crate::local::fmt_ago(
                row["updatedAt"].as_i64().unwrap_or_default()
            ));
            serde_json::from_value(row)
        })
        .collect::<std::result::Result<_, _>>()?;

    let table_rows: Vec<Vec<String>> = runs
        .iter()
        .map(|r| {
            vec![
                r.id.clone(),
                r.display_status().into(),
                listed["experimentTitles"][&r.experiment_id]
                    .as_str()
                    .unwrap_or(&r.experiment_id)
                    .to_owned(),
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

    print!(
        "{}",
        table(
            &[
                "ID",
                "STATUS",
                "EXPERIMENT",
                "COMMIT",
                "DURATION",
                "UPDATED",
            ],
            &table_rows,
        )
    );

    for run in &runs {
        let stages: Vec<String> = listed["stages"][&run.id]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .map(|phase| {
                let duration = match (phase["startedAt"].as_i64(), phase["endedAt"].as_i64()) {
                    (Some(start), Some(end)) if end >= start => {
                        format_duration((end - start) / 1000)
                    }
                    _ => "unknown".to_owned(),
                };
                format!("{} {duration}", phase["name"].as_str().unwrap_or_default())
            })
            .collect();
        if !stages.is_empty() {
            println!("{}  stages: {}", run.id, stages.join(", "));
        }

        for detail in [run.waiting_detail(), run.contact_detail()]
            .into_iter()
            .flatten()
        {
            println!("{}  {detail}", run.id);
        }
    }

    let failures: Vec<(&str, String)> = runs
        .iter()
        .filter_map(|r| r.failure_detail().map(|d| (r.id.as_str(), d)))
        .collect();
    if !failures.is_empty() {
        println!();
        for (id, detail) in &failures {
            println!("{id}  {detail}");
        }
    }

    Ok(())
}
