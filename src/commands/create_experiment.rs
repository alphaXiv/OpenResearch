use std::fmt::Write as _;

use crate::commands::up::cli::{self, Caller, Reply};
use crate::error::{anyhow, Result};
use crate::plane::CreateExperimentSpec;
use crate::store::Store;

const USAGE: &str = "Usage: orx create-experiment <projectId> --title \"<title>\" [--parent <experimentId>] [--description \"<text>\"] [--run-command \"<cmd>\"]";

pub async fn run(mut args: crate::CreateExperimentArgs) -> Result<()> {
    let title = match args.title.take() {
        Some(t) => t,
        None => {
            eprintln!("{}", USAGE);
            std::process::exit(1);
        }
    };

    let created = cli::ask(cli::Command::CreateExperiment {
        project_id: args.project_id,
        title,
        description: args.description,
        parent: args.parent,
        baseline: args.baseline,
        run_command: args.run_command,
    })
    .await?;
    if let (Some(repo), Some(branch)) = (created["repo"].as_str(), created["branch"].as_str()) {
        crate::plane::checkout_hint::print(repo, branch);
    }
    let surface = if created["project"] == crate::local::demo::PROJECT_ID {
        "demo"
    } else {
        "project"
    };
    crate::telemetry::capture_experiment_started("create", true, None);
    crate::telemetry::capture_first_action(surface, "create_experiment");
    Ok(())
}

pub(crate) fn answer(
    store: &Store,
    caller: &Caller,
    project_id: Option<&str>,
    spec: CreateExperimentSpec,
    reply: &mut Reply,
) -> Result<()> {
    let project = &crate::local::resolve::resolve_project_or_current(store, caller, project_id)?;
    let CreateExperimentSpec {
        title,
        parent,
        baseline,
        description,
        run_command,
    } = spec;

    let mut defaulted_to_root = false;
    let parent_exp = match &parent {
        Some(parent_id) => Some(store.get_local_experiment(parent_id)?.ok_or_else(|| {
            anyhow!(
                "Parent experiment {} was not found in the orx store at {}. \
                 Choose an existing local experiment from `orx project view {}`, or omit --parent to branch off the project root.",
                parent_id,
                store.data_dir().display(),
                project.id
            )
        })?),
        None if baseline => None,
        None => {
            let root = crate::local::experiments::project_root(store, &project.id)?;
            defaulted_to_root = root.is_some();
            root
        }
    };
    let kind = if parent_exp.is_some() {
        "child"
    } else {
        "baseline"
    };

    let experiment = crate::local::experiments::create_experiment(
        store,
        project,
        parent_exp.as_ref(),
        Some(title),
        description,
        run_command,
        caller.chat_session_id.clone(),
    )?;

    if project.github_enabled() {
        if let Err(error) = crate::local::git::spawn_branch_publication(
            std::path::Path::new(&project.repo_path),
            &experiment.branch_name,
            &project.github_owner,
            &project.github_repo,
        ) {
            writeln!(
                reply.err,
                "  warning: experiment created locally, but GitHub sync could not start: {error}"
            )?;
        }
    }

    let out = &mut reply.out;
    writeln!(out, "\u{2713} Created local {} experiment", kind)?;
    if let (true, Some(root)) = (defaulted_to_root, &parent_exp) {
        writeln!(out, "  parent:  {} (project root, defaulted)", root.id)?;
    }
    if let Some(warning) = parent_exp
        .as_ref()
        .and_then(|p| crate::local::experiments::legacy_root_warning(project, p))
    {
        writeln!(reply.err, "  {warning}")?;
    }
    let out = &mut reply.out;
    writeln!(out, "  id:      {}", experiment.id)?;
    writeln!(out, "  title:   {}", experiment.display_name())?;
    writeln!(out, "  slug:    {}", experiment.slug)?;
    writeln!(out, "  branch:  {}", experiment.branch_name)?;
    if experiment.run_command.is_empty() {
        writeln!(
            out,
            "  command: — (none inherited — set one with `orx project edit {} --run-command '<cmd>'`)",
            project.id
        )?;
    } else {
        writeln!(out, "  command: {}", experiment.run_command)?;
    }
    writeln!(out)?;
    reply.data = serde_json::json!({
        "project": project.id,
        "repo": project.repo_path,
        "branch": experiment.branch_name,
    });
    Ok(())
}
