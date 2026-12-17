use reqwest::Method;
use serde::Deserialize;
use serde_json::json;

use crate::commands::up::caller::Caller;
use crate::local::resolve::CURRENT_PROJECT;
use crate::plane::local_plane::{api, invoke};
use crate::ProjectCommand;
use account::credentials::Credentials;
use account::openresearch::PublishedProject;
use api::ProjectIdPath;
use projects::commands::{GetProject, UpdateProject, UpdateProjectReq};
use runs::commands::{ExperimentList, ListExperiments};
use store::LocalProject;
use system::error::{anyhow, Result};

#[derive(Deserialize)]
struct Counts {
    experiments: usize,
    runs: usize,
    chats: usize,
}

pub async fn run(args: crate::ProjectArgs) -> Result<()> {
    let at = |project_id: &Option<String>| ProjectIdPath {
        id: project_id.as_deref().unwrap_or(CURRENT_PROJECT).to_owned(),
    };
    let route = |project_id: Option<String>, rest: &str| {
        format!(
            "projects/{}{rest}",
            urlencoding::encode(project_id.as_deref().unwrap_or(CURRENT_PROJECT))
        )
    };
    match args.command {
        ProjectCommand::View { project_id, all } => {
            let ExperimentList {
                project,
                mut experiments,
            } = invoke::<ListExperiments>(&at(&project_id), &()).await?;
            let project = project.project;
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
            let project = invoke::<UpdateProject>(
                &at(&project_id),
                &UpdateProjectReq {
                    name: name.map(str::to_owned),
                    run_command: run_command.map(Some),
                    icon: None,
                },
            )
            .await?
            .project
            .project;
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
        ProjectCommand::Unpublish { project_id } => {
            let project = invoke::<GetProject>(&at(&project_id), &())
                .await?
                .project
                .project;
            let creds = signed_in().await?;
            let link = account::openresearch::OpenResearch::new(&creds)
                .find_published_project(&project.id)
                .await?
                .ok_or_else(|| anyhow!("{} has no published link.", project.name))?;
            account::openresearch::OpenResearch::new(&creds)
                .delete_published_project(&link.id)
                .await?;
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
            let (source, default_folder) =
                match account::openresearch::published_project_slug(&file) {
                    Some(slug) if !local.as_ref().is_ok_and(|local| local.exists()) => {
                        let api = account::credentials::openresearch_api_url().await;
                        let public = account::openresearch::get_public_project(&api, slug).await?;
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
    account::credentials::load_credentials()
        .await?
        .ok_or_else(|| anyhow!("Not signed in to OpenResearch. Run `orx login` first."))
}

fn print_skipped(skipped: &[String]) {
    for skipped in skipped {
        println!(
            "Left out (over {}): {skipped}",
            system::data_dir::human_bytes(crate::local::share::MAX_FILE_BYTES)
        );
    }
}
