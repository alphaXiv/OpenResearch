use serde_json::json;

use crate::error::Result;
use crate::local::model::LocalExperiment;
use crate::plane::local_plane::api;

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Created {
    experiment: LocalExperiment,
    defaulted_parent: bool,
    warnings: Vec<String>,
    repo: String,
}

const USAGE: &str = "Usage: orx create-experiment <projectId> --title \"<title>\" [--parent <experimentId>] [--description \"<text>\"] [--run-command \"<cmd>\"]";

pub async fn run(mut args: crate::CreateExperimentArgs) -> Result<()> {
    let title = match args.title.take() {
        Some(t) => t,
        None => {
            eprintln!("{USAGE}");
            std::process::exit(1);
        }
    };

    let project = args
        .project_id
        .as_deref()
        .unwrap_or(crate::local::resolve::CURRENT_PROJECT);
    let created: Created = serde_json::from_value(
        api(
            reqwest::Method::POST,
            &format!("projects/{}/experiments", urlencoding::encode(project)),
            Some(&json!({
                "title": title,
                "description": args.description,
                "parent": args.parent,
                "baseline": args.baseline,
                "runCommand": args.run_command,
            })),
        )
        .await?,
    )?;
    let experiment = created.experiment;
    let kind = if experiment.parent_experiment_id.is_some() {
        "child"
    } else {
        "baseline"
    };
    println!("\u{2713} Created local {kind} experiment");
    if let (true, Some(root)) = (created.defaulted_parent, &experiment.parent_experiment_id) {
        println!("  parent:  {root} (project root, defaulted)");
    }
    println!("  id:      {}", experiment.id);
    println!("  title:   {}", experiment.display_name());
    println!("  slug:    {}", experiment.slug);
    println!("  branch:  {}", experiment.branch_name);
    if experiment.run_command.is_empty() {
        println!(
            "  command: — (none inherited — set one with `orx project edit {} --run-command '<cmd>'`)",
            experiment.project_id
        );
    } else {
        println!("  command: {}", experiment.run_command);
    }
    println!();
    for warning in created.warnings {
        eprintln!("  {warning}");
    }
    crate::plane::checkout_hint::print(&created.repo, &experiment.branch_name);
    let surface = if experiment.project_id == crate::local::demo::PROJECT_ID {
        "demo"
    } else {
        "project"
    };
    crate::telemetry::capture_experiment_started("create", true, None);
    crate::telemetry::capture_first_action(surface, "create_experiment");
    Ok(())
}
