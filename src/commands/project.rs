use reqwest::Method;
use serde_json::{json, Value};

use crate::commands::up::caller::Caller;
use crate::error::{anyhow, Result};
use crate::local::resolve::CURRENT_PROJECT;
use crate::plane::local_plane::ApiClient;
use crate::ProjectCommand;

pub async fn run(args: crate::ProjectArgs) -> Result<()> {
    let route = |project_id: Option<String>, rest: &str| {
        format!(
            "projects/{}{rest}",
            urlencoding::encode(project_id.as_deref().unwrap_or(CURRENT_PROJECT))
        )
    };
    match args.command {
        ProjectCommand::View { project_id, all } => {
            let viewed = ApiClient::discover()
                .await?
                .call(Method::GET, &route(project_id, "/experiments"), None)
                .await?;
            let project = &viewed["project"];
            let id = text(project, "id");
            println!("{} (local)", text(project, "name"));
            println!("  id:      {id}");
            println!("  repo:    {}", text(project, "repoPath"));
            println!("  branch:  {} (baseline)", text(project, "baselineBranch"));
            match project["runCommand"]
                .as_str()
                .filter(|command| !command.trim().is_empty())
            {
                Some(command) => println!("  command: {command}"),
                None => println!(
                    "  command: — (not set — `orx project edit {id} --run-command '<cmd>'`)"
                ),
            }
            let experiments: Vec<&Value> = viewed["experiments"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|experiment| all || experiment["archived"] != true)
                .collect();
            println!("\nExperiments");
            if experiments.is_empty() {
                println!("  (none)");
            }
            for experiment in experiments {
                let name = experiment["title"]
                    .as_str()
                    .filter(|title| !title.trim().is_empty())
                    .unwrap_or_else(|| text(experiment, "slug"));
                println!(
                    "  {}  {name}{}{}  ({})",
                    text(experiment, "id"),
                    if experiment["parentExperimentId"].is_null() {
                        " [root]"
                    } else {
                        ""
                    },
                    if experiment["archived"] == true {
                        " [archived]"
                    } else {
                        ""
                    },
                    text(experiment, "branchName")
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
            let edited = ApiClient::discover()
                .await?
                .call(Method::PATCH, &route(project_id, ""), Some(&change))
                .await?;
            let project = &edited["project"];
            println!("\u{2713} Project updated.");
            println!("  id:      {}", text(project, "id"));
            println!("  name:    {}", text(project, "name"));
            match project["runCommand"].as_str() {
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
            let api = ApiClient::discover().await?;
            if publish {
                let published = api
                    .call(Method::POST, &route(project_id, "/publish"), Some(&options))
                    .await?;
                let counts = &published["counts"];
                println!(
                    "Published {}: {} ({} experiments, {} runs, {} chats). Anyone with the link can open it.",
                    text(&published["project"], "name"),
                    text(&published["sharedProject"], "url"),
                    counts["experiments"],
                    counts["runs"],
                    counts["chats"]
                );
                print_skipped(&published["skipped"]);
                return Ok(());
            }
            options["save"] = json!(true);
            if let Some(out) = out {
                options["out"] = json!(out);
            }
            let saved = api
                .call(Method::POST, &route(project_id, "/share"), Some(&options))
                .await?;
            let counts = &saved["counts"];
            println!(
                "Saved {} to {}: {} experiments, {} runs, {} chats.",
                text(&saved["project"], "name"),
                text(&saved, "path"),
                counts["experiments"],
                counts["runs"],
                counts["chats"]
            );
            print_skipped(&saved["skipped"]);
            Ok(())
        }
        ProjectCommand::Create { name, path } => {
            if Caller::here().chat_session_id.is_none() {
                return Err(anyhow!(
                    "orx project create makes the chat it runs in a project of its own; run it from that chat."
                ));
            }
            let name = name.trim();
            if name.is_empty() {
                return Err(anyhow!("Give the project a name with --name."));
            }
            let place = match path {
                Some(path) => format!(
                    "at {}",
                    crate::local::projects::new_project_place(name, &path)?
                        .1
                        .display()
                ),
                None => "in ~/OpenResearch".to_string(),
            };
            let current = ApiClient::discover()
                .await?
                .call(Method::GET, &route(None, ""), None)
                .await?;
            let moves = if current["project"]["scratch"] == true {
                "the repository moves there with your commits"
            } else {
                "a new repository starts there from the project's history and your commits"
            };
            println!(
                "Proposed the project \"{name}\" {place}. The user reviews the name and folder in this chat and creates it; \
                 then {moves}, your worktree keeps every file, and the chat continues in that project. \
                 If you are mid-task when they do, the move waits for your turn to end and you are told when it happened. \
                 Tell the user the proposal is ready for their review."
            );
            Ok(())
        }
        ProjectCommand::Unpublish { project_id } => {
            let unpublished = ApiClient::discover()
                .await?
                .call(Method::DELETE, &route(project_id, "/publish"), None)
                .await?;
            println!(
                "Unpublished {}: {} no longer works.",
                text(&unpublished["project"], "name"),
                text(&unpublished["sharedProject"], "url")
            );
            Ok(())
        }
        ProjectCommand::Import { file, path } => {
            let here = Caller::here();
            let local = here.path(&file)?;
            let source = match crate::client::published_project_slug(&file) {
                Some(_) if !local.exists() => format!("shared={}", urlencoding::encode(&file)),
                _ => format!("file={}", urlencoding::encode(&local.to_string_lossy())),
            };
            let folder = match path {
                Some(path) => format!(
                    "&path={}",
                    urlencoding::encode(&here.path(&path)?.to_string_lossy())
                ),
                None => String::new(),
            };
            let opened = ApiClient::discover()
                .await?
                .call(
                    Method::POST,
                    &format!("projects/import?{source}{folder}"),
                    None,
                )
                .await?;
            let project = &opened["project"];
            let counts = &opened["counts"];
            println!(
                "Opened {} ({}) at {}: {} experiments, {} runs, {} chats.",
                text(project, "name"),
                text(project, "id"),
                text(project, "repoPath"),
                counts["experiments"],
                counts["runs"],
                counts["chats"]
            );
            for branch in opened["missingBranches"].as_array().into_iter().flatten() {
                println!(
                    "Not in the file, so its experiment has no code: {}",
                    branch.as_str().unwrap_or_default()
                );
            }
            Ok(())
        }
    }
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

fn print_skipped(skipped: &Value) {
    for skipped in skipped.as_array().into_iter().flatten() {
        println!(
            "Left out (over {}): {}",
            crate::store::human_bytes(crate::local::share::MAX_FILE_BYTES),
            skipped.as_str().unwrap_or_default()
        );
    }
}
