use crate::commands::up::ProjectIdPath;
use crate::plane::local_plane::invoke;
use runs::commands::{CreateExperiment, CreateExperimentReq};
use system::error::Result;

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
    let created = invoke::<CreateExperiment>(
        &ProjectIdPath {
            id: project.to_owned(),
        },
        &CreateExperimentReq {
            title,
            description: args.description,
            parent: args.parent,
            baseline: args.baseline,
            run_command: args.run_command,
        },
    )
    .await?;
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
    account::telemetry::capture(account::telemetry::Event::ExperimentStarted {
        kind: "create",
        local: true,
        target: None,
    });
    account::telemetry::capture(account::telemetry::Event::FirstAction {
        surface,
        action: "create_experiment",
    });
    Ok(())
}
