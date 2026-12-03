use std::fmt::Write as _;

use crate::commands::up::cli::{self, Reply};
use crate::error::Result;
use crate::store::Store;

pub async fn run(args: crate::ProjectsArgs) -> Result<()> {
    cli::ask(cli::Command::Projects { json: args.json }).await?;
    Ok(())
}

pub(crate) fn answer(store: &Store, json: bool, reply: &mut Reply) -> Result<()> {
    let projects = store
        .list_local_projects()?
        .into_iter()
        .filter(|project| !project.is_scratch())
        .collect::<Vec<_>>();

    if json {
        let rows = projects
            .iter()
            .map(|project| {
                serde_json::json!({
                    "id": project.id,
                    "name": project.name,
                    "paperId": project.paper_id,
                    "path": project.repo_path,
                    "baselineBranch": project.baseline_branch,
                })
            })
            .collect::<Vec<_>>();
        writeln!(reply.out, "{}", serde_json::to_string_pretty(&rows)?)?;
        return Ok(());
    }

    if projects.is_empty() {
        writeln!(
            reply.out,
            "No local projects found. Run `orx up` in a repository to add one."
        )?;
        return Ok(());
    }

    let id_width = projects
        .iter()
        .map(|project| project.id.chars().count())
        .max()
        .unwrap_or(0);
    for project in projects {
        let pad = id_width.saturating_sub(project.id.chars().count());
        writeln!(
            reply.out,
            "{}{}  {}  {} · baseline {}",
            project.id,
            " ".repeat(pad),
            project.name,
            project.repo_path,
            project.baseline_branch,
        )?;
    }

    Ok(())
}
