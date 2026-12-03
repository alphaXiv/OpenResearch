use std::fmt::Write as _;

use crate::client;
use crate::commands::up::cli::{self, Caller, Command, Reply};
use crate::config::Credentials;
use crate::error::{anyhow, Result};
use crate::local::resolve::resolve_project_or_current;
use crate::local::share::{self, ShareOptions};
use crate::store::Store;
use crate::ProjectCommand;

pub async fn run(args: crate::ProjectArgs) -> Result<()> {
    let command = match args.command {
        ProjectCommand::View { project_id, all } => Command::ProjectView { project_id, all },
        ProjectCommand::Edit {
            project_id,
            name,
            run_command,
        } => Command::ProjectEdit {
            project_id,
            name,
            run_command,
        },
        ProjectCommand::Share {
            project_id,
            out,
            publish,
            chats,
            no_chats,
            no_logs,
            no_artifacts,
        } => Command::ProjectShare {
            project_id,
            out,
            publish,
            chats,
            no_chats,
            no_logs,
            no_artifacts,
        },
        ProjectCommand::Create { name, path } => Command::ProjectCreate { name, path },
        ProjectCommand::Unpublish { project_id } => Command::ProjectUnpublish { project_id },
        ProjectCommand::Import { file, path } => Command::ProjectImport { file, path },
    };
    cli::ask(command).await?;
    Ok(())
}

pub(crate) fn view(
    store: &Store,
    caller: &Caller,
    project_id: Option<&str>,
    all: bool,
    reply: &mut Reply,
) -> Result<()> {
    let project = resolve_project_or_current(store, caller, project_id)?;
    let out = &mut reply.out;
    writeln!(out, "{} (local)", project.name)?;
    writeln!(out, "  id:      {}", project.id)?;
    writeln!(out, "  repo:    {}", project.repo_path)?;
    writeln!(out, "  branch:  {} (baseline)", project.baseline_branch)?;
    match project
        .run_command
        .as_deref()
        .filter(|c| !c.trim().is_empty())
    {
        Some(cmd) => writeln!(out, "  command: {}", cmd)?,
        None => writeln!(
            out,
            "  command: — (not set — `orx project edit {} --run-command '<cmd>'`)",
            project.id
        )?,
    }

    let experiments: Vec<_> = store
        .list_experiments_by_project(&project.id)?
        .into_iter()
        .filter(|e| all || !e.archived)
        .collect();
    writeln!(out, "\nExperiments")?;
    if experiments.is_empty() {
        writeln!(out, "  (none)")?;
    } else {
        for e in &experiments {
            let root = if e.parent_experiment_id.is_none() {
                " [root]"
            } else {
                ""
            };
            writeln!(
                out,
                "  {}  {}{}{}  ({})",
                e.id,
                e.display_name(),
                root,
                if e.archived { " [archived]" } else { "" },
                e.branch_name
            )?;
        }
    }
    Ok(())
}

pub(crate) fn edit(
    store: &Store,
    caller: &Caller,
    project_id: Option<&str>,
    name: Option<&str>,
    run_command: Option<&str>,
    reply: &mut Reply,
) -> Result<()> {
    let id = resolve_project_or_current(store, caller, project_id)?.id;
    let name = name.map(str::trim);
    if name.is_none() && run_command.is_none() {
        return Err(anyhow!(
            "Nothing to change. Pass at least one of --name or --run-command."
        ));
    }
    if name.is_some_and(str::is_empty) {
        return Err(anyhow!("--name cannot be empty."));
    }
    let run_command = run_command.map(|cmd| Some(cmd).filter(|c| !c.trim().is_empty()));
    store.edit_local_project(&id, name, run_command, None)?;
    let project = store
        .get_local_project(&id)?
        .ok_or_else(|| anyhow!("Project {id} was not found."))?;

    let out = &mut reply.out;
    writeln!(out, "\u{2713} Project updated.")?;
    writeln!(out, "  id:      {}", project.id)?;
    writeln!(out, "  name:    {}", project.name)?;
    match project.run_command.as_deref() {
        Some(cmd) => writeln!(out, "  command: {}", cmd)?,
        None => writeln!(out, "  command: — (empty)")?,
    }
    Ok(())
}

pub(crate) async fn share(
    store: &Store,
    caller: &Caller,
    project_id: Option<&str>,
    out: Option<&str>,
    publish: bool,
    options: &ShareOptions,
    reply: &mut Reply,
) -> Result<()> {
    let project = resolve_project_or_current(store, caller, project_id)?;
    if publish {
        let creds = signed_in().await?;
        let scratch = crate::local::git::TemporaryDirectory::new("orx-publish")?;
        let out = scratch.path().join("project.orx");
        let manifest = share::export(store, &project, options, &out)?;
        let link = client::publish_project(&creds, &project.id, &manifest, &out, |_, _| {}).await?;
        writeln!(
            reply.out,
            "Published {}: {} ({} experiments, {} runs, {} chats). Anyone with the link can open it.",
            project.name,
            link.url,
            manifest.experiments.len(),
            manifest.runs.len(),
            manifest.chats.len()
        )?;
        print_skipped(&manifest.skipped, reply)?;
        return Ok(());
    }
    let out = caller.path(&out.map_or_else(|| share::file_name(&project), str::to_owned))?;
    let manifest = share::export(store, &project, options, &out)?;
    writeln!(
        reply.out,
        "Saved {} to {}: {} experiments, {} runs, {} chats.",
        project.name,
        out.display(),
        manifest.experiments.len(),
        manifest.runs.len(),
        manifest.chats.len()
    )?;
    print_skipped(&manifest.skipped, reply)
}

pub(crate) async fn unpublish(
    store: &Store,
    caller: &Caller,
    project_id: Option<&str>,
    reply: &mut Reply,
) -> Result<()> {
    let project = resolve_project_or_current(store, caller, project_id)?;
    let creds = signed_in().await?;
    let link = client::find_published_project(&creds, &project.id)
        .await?
        .ok_or_else(|| anyhow!("{} has no published link.", project.name))?;
    client::delete_published_project(&creds, &link.id).await?;
    writeln!(
        reply.out,
        "Unpublished {}: {} no longer works.",
        project.name, link.url
    )?;
    Ok(())
}

pub(crate) async fn import(
    store: &Store,
    caller: &Caller,
    file: &str,
    path: Option<&str>,
    reply: &mut Reply,
) -> Result<()> {
    let local = caller.path(file)?;
    let slug = if local.exists() {
        None
    } else {
        client::published_project_slug(file)
    };
    let (file, default_folder, _download) = match slug {
        Some(slug) => {
            let api = crate::config::openresearch_api_url().await;
            let public = client::get_public_project(&api, slug).await?;
            let download = crate::local::git::TemporaryDirectory::new("orx-import")?;
            let downloaded = download.path().join("download.orx");
            client::download_public_project(&api, slug, &downloaded, |_, _| {}).await?;
            let folder = public
                .name
                .replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|'], "-");
            let folder = folder.trim().trim_matches(['.', '~']);
            let folder = if folder.is_empty() { slug } else { folder };
            (downloaded, folder.to_string(), Some(download))
        }
        None => {
            let stem = local
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .ok_or_else(|| anyhow!("{} is not a file.", local.display()))?;
            (local, stem, None)
        }
    };
    let folder = path.map_or(default_folder, str::to_owned);
    let imported = share::import(store, &file, &caller.path(&folder)?, &mut |_| {})?;
    writeln!(
        reply.out,
        "Opened {} ({}) at {}: {} experiments, {} runs, {} chats.",
        imported.project.name,
        imported.project.id,
        imported.project.repo_path,
        imported.manifest.experiments.len(),
        imported.manifest.runs.len(),
        imported.manifest.chats.len()
    )?;
    for branch in &imported.missing_branches {
        writeln!(
            reply.out,
            "Not in the file, so its experiment has no code: {branch}"
        )?;
    }
    Ok(())
}

async fn signed_in() -> Result<Credentials> {
    crate::config::load_credentials()
        .await?
        .ok_or_else(|| anyhow!("Not signed in to OpenResearch. Run `orx login` first."))
}

fn print_skipped(skipped: &[String], reply: &mut Reply) -> Result<()> {
    for skipped in skipped {
        writeln!(
            reply.out,
            "Left out (over {}): {skipped}",
            crate::store::human_bytes(share::MAX_FILE_BYTES)
        )?;
    }
    Ok(())
}

pub(crate) fn propose(
    store: &Store,
    caller: &Caller,
    name: &str,
    path: Option<&str>,
    reply: &mut Reply,
) -> Result<()> {
    let session_id = caller.chat_session_id.clone().ok_or_else(|| {
        anyhow!("orx project create makes the chat it runs in a project of its own; run it from that chat.")
    })?;
    let session = store
        .get_chat_session(&session_id)?
        .ok_or_else(|| anyhow!("Chat {session_id} was not found."))?;
    let moves = if store
        .get_local_project(&session.project_id)?
        .is_some_and(|project| project.is_scratch())
    {
        "the repository moves there with your commits"
    } else {
        "a new repository starts there from the project's history and your commits"
    };
    let name = name.trim();
    if name.is_empty() {
        return Err(anyhow!("Give the project a name with --name."));
    }
    let place = match path {
        Some(path) => format!(
            "at {}",
            crate::local::projects::new_project_place(name, path)?
                .1
                .display()
        ),
        None => "in ~/OpenResearch".to_string(),
    };
    writeln!(
        reply.out,
        "Proposed the project \"{name}\" {place}. The user reviews the name and folder in this chat and creates it; \
         then {moves}, your worktree keeps every file, and the chat continues in that project. \
         If you are mid-task when they do, the move waits for your turn to end and you are told when it happened. \
         Tell the user the proposal is ready for their review."
    )?;
    Ok(())
}
