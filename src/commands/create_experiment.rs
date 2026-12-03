use serde_json::json;

use crate::error::Result;
use crate::local::model::LocalExperiment;
use crate::plane::local_plane::ApiClient;

const USAGE: &str = "Usage: orx create-experiment <projectId> --title \"<title>\" [--parent <experimentId>] [--description \"<text>\"] [--run-command \"<cmd>\"]";

pub async fn run(mut args: crate::CreateExperimentArgs) -> Result<()> {
    let title = match args.title.take() {
        Some(t) => t,
        None => {
            eprintln!("{}", USAGE);
            std::process::exit(1);
        }
    };

    let project = args
        .project_id
        .as_deref()
        .unwrap_or(crate::local::resolve::CURRENT_PROJECT);
    let created = ApiClient::discover()
        .await?
        .call(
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
        .await?;
    let experiment: LocalExperiment = serde_json::from_value(created["experiment"].clone())?;
    let kind = if experiment.parent_experiment_id.is_some() {
        "child"
    } else {
        "baseline"
    };
    println!("\u{2713} Created local {kind} experiment");
    if let (Some(true), Some(root)) = (
        created["defaultedParent"].as_bool(),
        &experiment.parent_experiment_id,
    ) {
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
    for warning in created["warnings"].as_array().into_iter().flatten() {
        eprintln!("  {}", warning.as_str().unwrap_or_default());
    }
    if let Some(repo) = created["repo"].as_str() {
        crate::plane::checkout_hint::print(repo, &experiment.branch_name);
    }
    let surface = if experiment.project_id == crate::local::demo::PROJECT_ID {
        "demo"
    } else {
        "project"
    };
    crate::telemetry::capture_experiment_started("create", true, None);
    crate::telemetry::capture_first_action(surface, "create_experiment");
    Ok(())
}
