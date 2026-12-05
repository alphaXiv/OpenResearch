use reqwest::Method;
use serde::Deserialize;
use serde_json::json;

use crate::client::PublishedProject;
use crate::commands::up::caller::Caller;
use crate::config::Credentials;
use crate::error::{anyhow, Context, Result};
use crate::local::model::{LocalExperiment, LocalProject};
use crate::local::resolve::CURRENT_PROJECT;
use crate::plane::local_plane::{api, refused, ApiClient};
use crate::ProjectCommand;

#[derive(Deserialize)]
struct Found {
    project: LocalProject,
}

#[derive(Deserialize)]
struct Counts {
    experiments: usize,
    runs: usize,
    chats: usize,
}

pub async fn run(args: crate::ProjectArgs) -> Result<()> {
    let route = |project_id: Option<String>, rest: &str| {
        format!(
            "projects/{}{rest}",
            urlencoding::encode(project_id.as_deref().unwrap_or(CURRENT_PROJECT))
        )
    };
    match args.command {
        ProjectCommand::View { project_id, all } => {
            #[derive(Deserialize)]
            struct Viewed {
                project: LocalProject,
                experiments: Vec<LocalExperiment>,
            }
            let Viewed {
                project,
                mut experiments,
            } = api(Method::GET, &route(project_id, "/experiments"), None).await?;
            let id = &project.id;
            println!("{} (local)", project.name);
            println!("  id:      {id}");
            println!("  repo:    {}", project.repo_path);
            println!("  branch:  {} (baseline)", project.baseline_branch);
            match project
                .run_command
                .as_deref()
                .filter(|command| !command.trim().is_empty())
            {
                Some(command) => println!("  command: {command}"),
                None => println!(
                    "  command: — (not set — `orx project edit {id} --run-command '<cmd>'`)"
                ),
            }
            experiments.retain(|experiment| all || !experiment.archived);
            println!("\nExperiments");
            if experiments.is_empty() {
                println!("  (none)");
            }
            for experiment in experiments {
                println!(
                    "  {}  {}{}{}  ({})",
                    experiment.id,
                    experiment.display_name(),
                    if experiment.parent_experiment_id.is_none() {
                        " [root]"
                    } else {
                        ""
                    },
                    if experiment.archived {
                        " [archived]"
                    } else {
                        ""
                    },
                    experiment.branch_name
                );
            }
            Ok(())
        }
        ProjectCommand::Edit {
            project_id,
            name,
            run_command,
        } => {
            let name = name.as_deref().map(str::trim);
            if name.is_none() && run_command.is_none() {
                return Err(anyhow!(
                    "Nothing to change. Pass at least one of --name or --run-command."
                ));
            }
            if name.is_some_and(str::is_empty) {
                return Err(anyhow!("--name cannot be empty."));
            }
            let mut change = json!({});
            if let Some(name) = name {
                change["name"] = json!(name);
            }
            if let Some(run_command) = run_command {
                change["runCommand"] = json!(run_command);
            }
            let Found { project } =
                api(Method::PATCH, &route(project_id, ""), Some(&change)).await?;
            println!("\u{2713} Project updated.");
            println!("  id:      {}", project.id);
            println!("  name:    {}", project.name);
            match project.run_command.as_deref() {
                Some(command) => println!("  command: {command}"),
                None => println!("  command: — (empty)"),
            }
            Ok(())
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
            let all_chats = !no_chats && chats.is_empty();
            let mut options = json!({
                "chats": if no_chats { Vec::new() } else { chats },
                "allChats": all_chats,
                "logs": !no_logs,
                "artifacts": !no_artifacts,
            });
            if publish {
                signed_in().await?;
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Published {
                    project: LocalProject,
                    shared_project: PublishedProject,
                    counts: Counts,
                    skipped: Vec<String>,
                }
                let Published {
                    project,
                    shared_project,
                    counts,
                    skipped,
                } = api(Method::POST, &route(project_id, "/publish"), Some(&options)).await?;
                println!(
                    "Published {}: {} ({} experiments, {} runs, {} chats). Anyone with the link can open it.",
                    project.name, shared_project.url, counts.experiments, counts.runs, counts.chats
                );
                print_skipped(&skipped);
                return Ok(());
            }
            options["save"] = json!(true);
            options["out"] = json!(out);
            #[derive(Deserialize)]
            struct Saved {
                project: LocalProject,
                path: String,
                counts: Counts,
                skipped: Vec<String>,
            }
            let Saved {
                project,
                path,
                counts,
                skipped,
            } = api(Method::POST, &route(project_id, "/share"), Some(&options)).await?;
            println!(
                "Saved {} to {path}: {} experiments, {} runs, {} chats.",
                project.name, counts.experiments, counts.runs, counts.chats
            );
            print_skipped(&skipped);
            Ok(())
        }
        ProjectCommand::Create { name, path } => propose(&name, path.as_deref()).await,
        ProjectCommand::Move { project, chat } => propose_move(&project, chat.as_deref()).await,
        ProjectCommand::Unpublish { project_id } => {
            let Found { project } = api(Method::GET, &route(project_id, ""), None).await?;
            let creds = signed_in().await?;
            let link = crate::client::find_published_project(&creds, &project.id)
                .await?
                .ok_or_else(|| anyhow!("{} has no published link.", project.name))?;
            crate::client::delete_published_project(&creds, &link.id).await?;
            println!(
                "Unpublished {}: {} no longer works.",
                project.name, link.url
            );
            Ok(())
        }
        ProjectCommand::Import { file, path } => {
            let here = Caller::here();
            let resolve = |path: &str| {
                let path = path.trim();
                if here.cwd.is_none()
                    && !path.is_empty()
                    && !path.starts_with('~')
                    && std::path::Path::new(path).is_relative()
                {
                    return Err(anyhow!("Could not read the current folder, so orx can't place {path}. It may have been deleted or moved; `cd` to an existing folder, or pass an absolute path, and run orx again."));
                }
                here.path(path)
            };
            let local = resolve(&file);
            let (source, default_folder) = match crate::client::published_project_slug(&file) {
                Some(slug) if !local.as_ref().is_ok_and(|local| local.exists()) => {
                    let api = crate::config::openresearch_api_url().await;
                    let public = crate::client::get_public_project(&api, slug).await?;
                    let folder = public
                        .name
                        .replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|'], "-");
                    let folder = folder.trim().trim_matches(['.', '~']);
                    let folder = if folder.is_empty() { slug } else { folder };
                    (
                        format!("shared={}", urlencoding::encode(&file)),
                        folder.to_string(),
                    )
                }
                _ => {
                    let local = local?;
                    let stem = local
                        .file_stem()
                        .map(|stem| stem.to_string_lossy().into_owned())
                        .ok_or_else(|| anyhow!("{} is not a file.", local.display()))?;
                    (
                        format!("file={}", urlencoding::encode(&local.to_string_lossy())),
                        stem,
                    )
                }
            };
            let folder = resolve(&path.unwrap_or(default_folder))?;
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Opened {
                project: LocalProject,
                counts: Counts,
                missing_branches: Vec<String>,
            }
            let Opened {
                project,
                counts,
                missing_branches,
            } = api(
                Method::POST,
                &format!(
                    "projects/import?{source}&path={}",
                    urlencoding::encode(&folder.to_string_lossy())
                ),
                None,
            )
            .await?;
            println!(
                "Opened {} ({}) at {}: {} experiments, {} runs, {} chats.",
                project.name,
                project.id,
                project.repo_path,
                counts.experiments,
                counts.runs,
                counts.chats
            );
            for branch in missing_branches {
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
            crate::store::human_bytes(crate::local::share::MAX_FILE_BYTES)
        );
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChatProject {
    id: String,
    name: String,
    path: String,
    baseline_branch: String,
    scratch: bool,
}

async fn chat_project(client: &ApiClient, chat: &str) -> Result<ChatProject> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Session {
        project_id: String,
    }
    #[derive(Deserialize)]
    struct Chat {
        session: Session,
    }
    let response = client
        .request(
            Method::GET,
            &format!("chat/sessions/{}", urlencoding::encode(chat)),
        )
        .send()
        .await
        .with_context(|| format!("Could not ask OpenResearch about chat {chat}"))?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Err(anyhow!("Chat {chat} was not found."));
    }
    if !response.status().is_success() {
        return Err(refused(response).await);
    }
    let Chat { session } = response.json().await?;
    project(client, &session.project_id).await
}

async fn project(client: &ApiClient, id: &str) -> Result<ChatProject> {
    #[derive(Deserialize)]
    struct Found {
        project: ChatProject,
    }
    let Found { project } = client
        .call(
            Method::GET,
            &format!("projects/{}", urlencoding::encode(id)),
            None,
        )
        .await?;
    Ok(project)
}

async fn propose_move(project_id: &str, chat: Option<&str>) -> Result<()> {
    let caller = crate::local::chat::launching_chat_session().ok_or_else(|| {
        anyhow!("orx project move asks the user in the chat it runs in; run it from a chat.")
    })?;
    let chat = chat.map(str::trim).unwrap_or(&caller);
    let client = ApiClient::discover().await?;
    let current = chat_project(&client, chat).await?;
    let target = project(&client, project_id.trim()).await?;
    if target.scratch {
        return Err(anyhow!(
            "{} is a chat without a project, which can't be moved into. `orx projects` lists projects.",
            target.id
        ));
    }
    if current.id == target.id {
        return Err(anyhow!("That chat is already in \"{}\".", target.name));
    }
    let which = if chat == caller {
        "this chat".to_string()
    } else {
        format!("chat {chat}")
    };
    println!(
        "Proposed moving {which} into the project \"{}\", at {}. The user reviews it in this chat and moves it; \
         then the chats it delegated to come along, its worktree keeps every file and commit on a history of its own beside the project's {} branch, \
         and its artifacts are copied into the project's. If it is mid-task when they do, the move waits for its turn to end and it is told when it happened. \
         Tell the user the proposal is ready for their review.",
        target.name, target.path, target.baseline_branch
    );
    Ok(())
}

async fn propose(name: &str, path: Option<&str>) -> Result<()> {
    let chat = crate::local::chat::launching_chat_session().ok_or_else(|| {
        anyhow!("orx project create makes the chat it runs in a project of its own; run it from that chat.")
    })?;
    let project = chat_project(&ApiClient::discover().await?, &chat).await?;
    let moves = if project.scratch {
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
