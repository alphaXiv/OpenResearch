//! Operates on a project registered in the local orx store.

use crate::client;
use crate::config::Credentials;
use crate::error::{anyhow, Result};
use crate::local::projects::expand_path;
use crate::local::share::{self, ChatSelection, ShareOptions};
use crate::plane::{resolve_project, ProjectEdit};
use crate::ProjectCommand;

pub async fn run(args: crate::ProjectArgs) -> Result<()> {
    match args.command {
        ProjectCommand::View { project_id, all } => {
            let store = crate::store::Store::open_for_reading()?;
            resolve_project(store, project_id.as_deref())?
                .view_project(all)
                .await
        }
        ProjectCommand::Edit {
            project_id,
            name,
            run_command,
        } => {
            let store = crate::store::Store::open()?;
            resolve_project(store, project_id.as_deref())?
                .edit_project(ProjectEdit { name, run_command })
                .await
        }
        ProjectCommand::Share {
            project_id,
            out,
            publish,
            chats,
            no_chats,
            no_logs,
            no_artifacts,
        } => {
            let store = crate::store::Store::open()?;
            let project =
                crate::local::resolve::resolve_project_or_current(&store, project_id.as_deref())?;
            let options = ShareOptions {
                chats: if no_chats {
                    ChatSelection::None
                } else if chats.is_empty() {
                    ChatSelection::All
                } else {
                    ChatSelection::Only(chats)
                },
                logs: !no_logs,
                artifacts: !no_artifacts,
            };
            if publish {
                let creds = signed_in().await?;
                let scratch = crate::local::git::TemporaryDirectory::new("orx-publish")?;
                let out = scratch.path().join("project.orx");
                let manifest = share::export(&store, &project, &options, &out)?;
                let link = client::publish_project(&creds, &project.id, &manifest, &out, |_, _| {})
                    .await?;
                println!(
                    "Published {}: {} ({} experiments, {} runs, {} chats). Anyone with the link can open it.",
                    project.name,
                    link.url,
                    manifest.experiments.len(),
                    manifest.runs.len(),
                    manifest.chats.len()
                );
                print_skipped(&manifest.skipped);
                return Ok(());
            }
            let out = expand_path(&out.unwrap_or_else(|| share::file_name(&project)))?;
            let manifest = share::export(&store, &project, &options, &out)?;
            println!(
                "Saved {} to {}: {} experiments, {} runs, {} chats.",
                project.name,
                out.display(),
                manifest.experiments.len(),
                manifest.runs.len(),
                manifest.chats.len()
            );
            print_skipped(&manifest.skipped);
            Ok(())
        }
        ProjectCommand::Create { name, path } => propose(&name, path.as_deref()),
        ProjectCommand::Move { project, chat } => propose_move(&project, chat.as_deref()),
        ProjectCommand::Unpublish { project_id } => {
            let store = crate::store::Store::open()?;
            let project =
                crate::local::resolve::resolve_project_or_current(&store, project_id.as_deref())?;
            let creds = signed_in().await?;
            let link = client::find_published_project(&creds, &project.id)
                .await?
                .ok_or_else(|| anyhow!("{} has no published link.", project.name))?;
            client::delete_published_project(&creds, &link.id).await?;
            println!(
                "Unpublished {}: {} no longer works.",
                project.name, link.url
            );
            Ok(())
        }
        ProjectCommand::Import { file, path } => {
            let local = expand_path(&file)?;
            // A link, or a bare slug, that isn't also a file here.
            let slug = if local.exists() {
                None
            } else {
                client::published_project_slug(&file)
            };
            let (file, default_folder, _download) = match slug {
                Some(slug) => {
                    let api = crate::config::openresearch_api_url().await;
                    let public = client::get_public_project(&api, slug).await?;
                    let download = crate::local::git::TemporaryDirectory::new("orx-import")?;
                    let downloaded = download.path().join("download.orx");
                    client::download_public_project(&api, slug, &downloaded, |_, _| {}).await?;
                    // The publisher picks the name, so it must not steer the folder elsewhere.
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
            let folder = path.unwrap_or(default_folder);
            let store = crate::store::Store::open()?;
            let imported = share::import(&store, &file, &expand_path(&folder)?, &mut |_| {})?;
            println!(
                "Opened {} ({}) at {}: {} experiments, {} runs, {} chats.",
                imported.project.name,
                imported.project.id,
                imported.project.repo_path,
                imported.manifest.experiments.len(),
                imported.manifest.runs.len(),
                imported.manifest.chats.len()
            );
            for branch in &imported.missing_branches {
                println!("Not in the file, so its experiment has no code: {branch}");
            }
            Ok(())
        }
    }
}

async fn signed_in() -> Result<Credentials> {
    crate::config::load_credentials()
        .await?
        .ok_or_else(|| anyhow!("Not signed in to OpenResearch. Run `orx login` first."))
}

fn print_skipped(skipped: &[String]) {
    for skipped in skipped {
        println!(
            "Left out (over {}): {skipped}",
            crate::store::human_bytes(share::MAX_FILE_BYTES)
        );
    }
}

/// Proposes moving a chat into an existing project; the user moves it from the
/// card the dashboard draws for this command in the calling chat.
fn propose_move(project: &str, chat: Option<&str>) -> Result<()> {
    let caller = std::env::var(crate::local::chat::CHAT_SESSION_ENV)
        .ok()
        .filter(|id| !id.trim().is_empty())
        .ok_or_else(|| {
            anyhow!("orx project move asks the user in the chat it runs in; run it from a chat.")
        })?;
    let store = crate::store::Store::open_for_reading()?;
    let chat = chat.map(str::trim).unwrap_or(&caller);
    let session = store
        .get_chat_session(chat)?
        .ok_or_else(|| anyhow!("Chat {chat} was not found; the `chats` tool lists chat ids."))?;
    let target = store
        .get_local_project(project.trim())?
        .filter(|target| !target.is_scratch())
        .ok_or_else(|| {
            anyhow!(
                "{} is not a project's id. `orx projects` lists them; a chat without a project can't be moved into.",
                project.trim()
            )
        })?;
    if session.project_id == target.id {
        return Err(anyhow!("That chat is already in \"{}\".", target.name));
    }
    let which = if session.id == caller {
        "this chat".to_string()
    } else {
        format!("chat {}", session.id)
    };
    println!(
        "Proposed moving {which} into the project \"{}\", at {}. The user reviews it in this chat and moves it; \
         then the chats it delegated to come along, its worktree keeps every file and commit on a history of its own beside the project's {} branch, \
         and its artifacts are copied into the project's. If it is mid-task when they do, the move waits for its turn to end and it is told when it happened. \
         Tell the user the proposal is ready for their review.",
        target.name, target.repo_path, target.baseline_branch
    );
    Ok(())
}

/// Proposes a project for the calling chat; the user creates it from the card
/// the dashboard draws for this command.
fn propose(name: &str, path: Option<&str>) -> Result<()> {
    let session_id = std::env::var(crate::local::chat::CHAT_SESSION_ENV)
        .ok()
        .filter(|id| !id.trim().is_empty())
        .ok_or_else(|| {
            anyhow!("orx project create makes the chat it runs in a project of its own; run it from that chat.")
        })?;
    let store = crate::store::Store::open_for_reading()?;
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
    println!(
        "Proposed the project \"{name}\" {place}. The user reviews the name and folder in this chat and creates it; \
         then {moves}, your worktree keeps every file, and the chat continues in that project. \
         If you are mid-task when they do, the move waits for your turn to end and you are told when it happened. \
         Tell the user the proposal is ready for their review."
    );
    Ok(())
}
