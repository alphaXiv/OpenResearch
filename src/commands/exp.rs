//! The `exp` command group: operate on a single experiment node by id.
//!
//!   orx exp status <expId>            inspect status, run command, latest run
//!   orx exp run    <expId> …          launch a local orx-supervised run
//!   orx exp cancel <expId>            cancel the in-flight run
//!   orx exp wake   <expId>            send this chat the run's result when it finishes
//!   orx exp archive <expId> --ancestors|--only|--descendants   hide the chosen scope
//!   orx exp unarchive <expId> --ancestors|--only|--descendants restore the same nodes
//!   orx exp move <expId> --parent <expId>|--baseline          re-parent a subtree
//!   orx exp delete <expId>            permanently delete a leaf node, its runs and branch
//!   orx exp view set|get|show|check … the view an experiment's runs are drawn with
//!
//! Unlike the project-scoped data commands, every verb here takes an
//! *experiment* id from `orx project view <projectId>`.

use std::time::{Duration, Instant};

use crate::error::{anyhow, Result};
use crate::plane::{resolve_experiment, resolve_project};
use crate::store::Store;
use crate::{ExpCommand, ViewCommand};

pub async fn run(args: crate::ExpArgs) -> Result<()> {
    let args = match args.command {
        ExpCommand::Run(run) if run.estimate => {
            return super::exp_estimate::run(&Store::open_for_reading()?, *run).await;
        }
        command => crate::ExpArgs { command },
    };
    if let ExpCommand::View { command } = args.command {
        return view(command).await;
    }
    if let ExpCommand::Abandon { run } = &args.command {
        return crate::plane::local_plane::ApiClient::discover()
            .await?
            .abandon(run)
            .await;
    }
    if let ExpCommand::Flag {
        run,
        flag,
        keep,
        stop,
        reason,
        ..
    } = &args.command
    {
        let choice = match (keep, stop) {
            (true, _) => "keep",
            (_, true) => "stop",
            _ => "ask",
        };
        return crate::plane::local_plane::ApiClient::discover()
            .await?
            .flag(run, flag, choice, reason.as_deref())
            .await;
    }
    // `exp wait` opens its store itself: a transiently locked orx.db is
    // retried inside the wait timeout rather than dying at startup.
    if let ExpCommand::Wait {
        exp_id,
        project,
        timeout,
        interval,
    } = args.command
    {
        return wait(exp_id, project, timeout, interval).await;
    }
    let mut store = match &args.command {
        ExpCommand::Status { .. }
        | ExpCommand::Desc {
            set: None,
            stdin: false,
            ..
        } => Store::open_for_reading()?,
        _ => Store::open()?,
    };
    match args.command {
        ExpCommand::Archive {
            exp_id,
            ancestors,
            only,
            descendants,
            ..
        } => archive(&mut store, &exp_id, ancestors, only, descendants, true),
        ExpCommand::Unarchive {
            exp_id,
            ancestors,
            only,
            descendants,
            ..
        } => archive(&mut store, &exp_id, ancestors, only, descendants, false),
        ExpCommand::Delete { exp_id } => delete(&store, &exp_id),
        ExpCommand::Move { exp_id, parent, .. } => reparent(&store, &exp_id, parent.as_deref()),
        ExpCommand::Status {
            exp_id,
            scheduler,
            run,
            json,
        } => {
            crate::local::chat::record_chat_target("experiments", &exp_id);
            resolve_experiment(store, &exp_id)?
                .experiment_status(scheduler, run.as_deref(), json)
                .await
        }
        ExpCommand::Desc { exp_id, set, stdin } => {
            crate::local::chat::record_chat_target("experiments", &exp_id);
            resolve_experiment(store, &exp_id)?
                .experiment_desc(set, stdin)
                .await
        }
        ExpCommand::Run(run_args) => {
            let run_args = *run_args;
            resolve_experiment(store, &run_args.exp_id)?
                .launch(run_args)
                .await
        }
        ExpCommand::Cancel {
            exp_id,
            run,
            reason,
        } => match exp_id {
            Some(exp_id) => {
                resolve_experiment(store, &exp_id)?
                    .cancel(run.as_deref(), reason.as_deref())
                    .await
            }
            None => {
                crate::plane::local_plane::ApiClient::discover()
                    .await?
                    .cancel(None, run.as_deref(), reason.as_deref())
                    .await
            }
        },
        ExpCommand::Wake { exp_id } => wake(&store, &exp_id),
        ExpCommand::Revise { exp_id, run } => {
            resolve_experiment(store, &exp_id)?.revise(&run).await
        }
        ExpCommand::Wait { .. }
        | ExpCommand::Abandon { .. }
        | ExpCommand::Flag { .. }
        | ExpCommand::View { .. } => {
            unreachable!("handled above")
        }
    }
}

async fn view(command: ViewCommand) -> Result<()> {
    let read = |kind: &str, file: &std::path::Path, fix: &str| {
        std::fs::read_to_string(file).map_err(|error| {
            anyhow!(
                "{kind} {} could not be read: {error}. Fix that path, then run `{fix}`.",
                file.display()
            )
        })
    };
    let json_file = |kind: &str, file: &std::path::Path, fix: &str| -> Result<serde_json::Value> {
        let text = read(kind, file, fix)?;
        let value: serde_json::Value = serde_json::from_str(&text).map_err(|error| {
            anyhow!(
                "{kind} {} is not JSON: {error}. Fix it, then run `{fix}`.",
                file.display()
            )
        })?;
        if value.is_null() {
            return Err(anyhow!(
                "{kind} {} contains JSON null. Supply a JSON {} and run `{fix}`.",
                file.display(),
                if kind == "Pattern" { "list" } else { "object" },
            ));
        }
        Ok(value)
    };
    let patterns = |file: &std::path::Path, fix: &str| json_file("Pattern", file, fix);
    let shown = |file: &Option<std::path::PathBuf>| file.as_ref().map(|f| f.display().to_string());
    match command {
        ViewCommand::Set {
            exp_id,
            file,
            stdin,
            pattern,
            config,
        } => {
            let again = |flag: &str, file: &std::path::Path| {
                format!("orx exp view set {exp_id} {flag} {}", file.display())
            };
            let markup = match &file {
                Some(file) => Some(read("View", file, &again("--file", file))?),
                None if stdin => {
                    use tokio::io::AsyncReadExt;
                    let mut markup = String::new();
                    tokio::io::stdin().read_to_string(&mut markup).await?;
                    Some(markup)
                }
                None => None,
            };
            let list = pattern
                .as_deref()
                .map(|file| patterns(file, &again("--pattern", file)))
                .transpose()?;
            let configured = config
                .as_deref()
                .map(|file| json_file("Config", file, &again("--config", file)))
                .transpose()?;
            let body = serde_json::json!({
                "markup": markup,
                "file": shown(&file),
                "patterns": list,
                "patternFile": shown(&pattern),
                "config": configured,
                "configFile": shown(&config),
            });
            let saved = set_view(&exp_id, body).await?;
            let given = |key: &str| configured.as_ref().is_some_and(|c| c.get(key).is_some());
            let what: Vec<&str> = [
                (markup.is_some(), "view"),
                (list.is_some(), "patterns"),
                (given("plan"), "plan"),
                (given("rules"), "rules"),
                (given("brief"), "brief"),
                (given("watch"), "watch"),
            ]
            .into_iter()
            .filter_map(|(given, name)| given.then_some(name))
            .collect();
            let what = match what.as_slice() {
                [one] => (*one).to_owned(),
                [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
                [] => unreachable!("clap requires one of them"),
            };
            let first = what[..1].to_uppercase();
            println!(
                "\u{2713} {first}{} saved on experiment {exp_id}.",
                &what[1..],
            );
            if given("rules") {
                println!("Runs launched from now on check these rules; a run already going keeps the rules it was launched with.");
            }
            if list.is_some() {
                println!("The patterns apply to live logs and to finished runs with saved logs. Check a run with `orx exp view check RUN`.");
            }
            let pending: Vec<&str> = saved["pending"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(serde_json::Value::as_str)
                .collect();
            if !pending.is_empty() {
                println!(
                    "Not reported yet: {}. Once a run reports, check it with `orx exp view check RUN`.",
                    pending.join(", ")
                );
            }
            Ok(())
        }
        ViewCommand::Get { exp_id, json } => {
            let store = Store::open_for_reading()?;
            let described =
                crate::engine::view::described(&store, &exp_id).map_err(
                    |refusal| match refusal {
                        crate::engine::view::Refusal::Missing(message)
                        | crate::engine::view::Refusal::Invalid(message)
                        | crate::engine::view::Refusal::Changed(message)
                        | crate::engine::view::Refusal::Failed(message) => anyhow!("{message}"),
                    },
                )?;
            if json {
                println!("{}", serde_json::to_string_pretty(&described)?);
                return Ok(());
            }
            match described["markup"].as_str() {
                Some(markup) => print!("{markup}"),
                None => {
                    println!("No view set for {exp_id}. OpenResearch draws a default from its first signal:\n");
                    print!("{}", described["derived"].as_str().unwrap_or_default());
                }
            }
            if described["patterns"]
                .as_array()
                .is_some_and(|p| !p.is_empty())
            {
                println!(
                    "\nPatterns:\n{}",
                    serde_json::to_string_pretty(&described["patterns"])?
                );
            }
            let config: serde_json::Map<String, serde_json::Value> =
                ["plan", "rules", "brief", "watch"]
                    .into_iter()
                    .filter(|key| {
                        described[*key].as_array().is_some_and(|p| !p.is_empty())
                            || described[*key].is_object()
                    })
                    .map(|key| (key.to_owned(), described[key].clone()))
                    .collect();
            if !config.is_empty() {
                println!("\nConfig:\n{}", serde_json::to_string_pretty(&config)?);
            }
            Ok(())
        }
        ViewCommand::Show { run_id } => {
            let run_id = match run_id {
                Some(id) => id,
                None => {
                    let chat = crate::local::chat::launching_chat_session().ok_or_else(|| anyhow!(
                        "Pass a run id: `orx exp view show RUN`. Find run ids with `orx runs <projectId>`."
                    ))?;
                    let runs: Vec<_> = Store::open_for_reading()?
                        .chat_shown_runs()?
                        .into_iter()
                        .filter(|shown| shown.session_id == chat)
                        .collect();
                    match runs.as_slice() {
                        [shown] => shown.run.id.clone(),
                        [] => return Err(anyhow!("No run is shown in this chat. Pass its id with `orx exp view show RUN`.")),
                        _ => return Err(anyhow!("This chat shows several runs: {}. Choose one with `orx exp view show RUN`.", runs.iter().map(|shown| shown.run.id.as_str()).collect::<Vec<_>>().join(", "))),
                    }
                }
            };
            let client = crate::plane::local_plane::ApiClient::discover().await?;
            let path = format!("runs/{}/view/show", urlencoding::encode(&run_id));
            let report = answer(client.request(reqwest::Method::GET, &path)).await?;
            let text = report["text"].as_str().ok_or_else(|| anyhow!("Run {run_id}'s view response has no description. Restart `orx up` and retry `orx exp view show {run_id}`."))?;
            println!("{text}");
            Ok(())
        }
        ViewCommand::Check {
            run_id,
            file,
            pattern,
            json,
        } => {
            let again = |flag: &str, file: &std::path::Path| {
                format!("orx exp view check {run_id} {flag} {}", file.display())
            };
            let markup = file
                .as_deref()
                .map(|file| read("View", file, &again("--file", file)))
                .transpose()?;
            let list = pattern
                .as_deref()
                .map(|file| patterns(file, &again("--pattern", file)))
                .transpose()?;
            let body = serde_json::json!({
                "markup": markup,
                "file": shown(&file),
                "patterns": list,
                "patternFile": shown(&pattern),
            });
            let client = crate::plane::local_plane::ApiClient::discover().await?;
            let path = format!("runs/{}/view/check", urlencoding::encode(&run_id));
            let report = answer(client.request(reqwest::Method::POST, &path).json(&body)).await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
                return Ok(());
            }
            println!("{}", checked(&report));
            Ok(())
        }
    }
}

/// The body `orx up` answered, or its error in the words it gave.
#[expect(
    clippy::disallowed_methods,
    reason = "ORX-871: existing discards not yet triaged; remove when this module is cleaned up"
)]
async fn answer(request: reqwest::RequestBuilder) -> Result<serde_json::Value> {
    let response = request.send().await?;
    let status = response.status();
    let body: serde_json::Value = response.json().await.unwrap_or_default();
    if status.is_success() {
        return Ok(body);
    }
    Err(anyhow!(
        "{}",
        body["error"]
            .as_str()
            .map_or_else(|| format!("orx up answered {status}"), str::to_owned)
    ))
}

/// What `orx exp view check` prints: what the run reported, and what the view waits for.
fn checked(report: &serde_json::Value) -> String {
    let names = |value: &serde_json::Value| {
        value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(serde_json::Value::as_str)
            .collect::<Vec<_>>()
            .join(", ")
    };
    let run = report["runId"].as_str().unwrap_or_default();
    let status = report["status"].as_str().unwrap_or_default();
    let mut lines = Vec::new();
    let partial = report["read"]["complete"].as_bool() == Some(false);
    if let (true, Some(bytes)) = (partial, report["read"]["bytes"].as_u64()) {
        lines.push(format!(
            "Log check reached byte {bytes} with incomplete coverage. Results cover only the bytes read."
        ));
    }
    let scope = if partial { " in the checked log" } else { "" };
    let entries = report["lines"].as_u64().unwrap_or_default();
    for (index, pattern) in report["patterns"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        let regex = pattern["regex"].as_str().unwrap_or_default();
        let matched = pattern["matched"].as_u64().unwrap_or_default();
        lines.push(match pattern["first"].as_object() {
            Some(first) => format!(
                "Pattern {} ({regex}) matched {matched} {}. First match at entry {}: {}",
                index + 1,
                if matched == 1 { "entry" } else { "entries" },
                first["line"],
                first["text"].as_str().unwrap_or_default()
            ),
            None => format!(
                "Pattern {} ({regex}) matched nothing in {entries} checked {}.",
                index + 1,
                if entries == 1 { "entry" } else { "entries" }
            ),
        });
    }
    let stages: Vec<String> = report["stages"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|stage| {
            let name = stage["name"]
                .as_str()
                .filter(|n| !n.is_empty())
                .unwrap_or("(unnamed)");
            match (stage["done"].as_f64(), stage["of"].as_f64()) {
                (Some(done), Some(of)) => format!("{name} {done} of {of}"),
                (Some(done), None) => format!("{name} at {done}"),
                _ => name.to_owned(),
            }
        })
        .collect();
    if !stages.is_empty() {
        lines.push(format!("Stages read from the log: {}.", stages.join(", ")));
    }
    if !report["disagrees"].is_null() {
        let text = crate::engine::monitor::disagreement(&report["disagrees"]);
        lines.push(format!("The plan and the run disagree: {text}."));
    }
    let signals = names(&report["seen"]["signals"]);
    let tables: Vec<String> = report["seen"]["tables"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(table, columns)| format!("{table} ({})", names(columns)))
        .collect();
    lines.push(match (signals.is_empty(), tables.is_empty()) {
        (true, true) if partial => {
            format!("Run {run} ({status}) had no metrics or tables in the checked log.")
        }
        (true, true) => format!("Run {run} ({status}) has reported no metrics or tables yet."),
        _ => format!(
            "Run {run} ({status}) reported{scope}: {}{}{}.",
            if signals.is_empty() {
                "no metrics"
            } else {
                &signals
            },
            if tables.is_empty() { "" } else { "; tables: " },
            tables.join("; ")
        ),
    });
    if report["markup"].is_null() {
        lines.push(format!(
            "No view set for experiment {}; its runs are drawn with the default. Check one with `orx exp view check {run} --file PATH`.",
            report["experimentId"].as_str().unwrap_or_default()
        ));
        return lines.join("\n");
    }
    let active =
        !crate::engine::Phase::parse(status).is_some_and(crate::engine::Phase::is_terminal);
    for block in report["tree"]["blocks"].as_array().into_iter().flatten() {
        if let Some(glob) = block["media"].as_str() {
            let last = block["last"].as_u64().unwrap_or_default() as usize;
            let shown =
                crate::engine::media::describe(glob, &report["media"][glob], last, active, run);
            lines.push(format!("media {glob}: {shown}"));
        }
    }
    let pending = names(&report["pending"]);
    lines.push(if pending.is_empty() {
        if report["media"].is_object() {
            "The view is valid.".to_owned()
        } else {
            "The view draws only what the run reported.".to_owned()
        }
    } else if partial {
        format!("The view is valid. Missing from the checked log: {pending}.")
    } else {
        format!("The view is valid. Not reported yet, so not drawn yet: {pending}.")
    });
    lines.join("\n")
}

/// Saves the view and patterns in `body` through `orx up`, which checks them against the
/// experiment's runs and draws them with it; a concurrent edit is refused rather than overwritten.
async fn set_view(exp_id: &str, body: serde_json::Value) -> Result<serde_json::Value> {
    let client = crate::plane::local_plane::ApiClient::discover().await?;
    let path = format!("experiments/{}/view", urlencoding::encode(exp_id));
    let current = client.request(reqwest::Method::HEAD, &path).send().await?;
    if current.status() == reqwest::StatusCode::NOT_FOUND {
        return Err(anyhow!("Experiment {exp_id} not found."));
    }
    let current = current.error_for_status()?;
    let etag = current
        .headers()
        .get(reqwest::header::ETAG)
        .ok_or_else(|| {
            anyhow!("orx up did not return an ETag for experiment {exp_id}'s run view.")
        })?;
    let request = client
        .request(reqwest::Method::PUT, &path)
        .header(reqwest::header::IF_MATCH, etag)
        .json(&body);
    answer(request).await
}

fn archive(
    store: &mut Store,
    id: &str,
    ancestors: bool,
    only: bool,
    descendants: bool,
    archived: bool,
) -> Result<()> {
    let direction = if ancestors {
        crate::local::experiments::ArchiveDirection::Ancestors
    } else if only {
        crate::local::experiments::ArchiveDirection::Only
    } else if descendants {
        crate::local::experiments::ArchiveDirection::Descendants
    } else {
        unreachable!("clap requires an archive scope")
    };
    let ids = crate::local::experiments::set_archived(store, id, direction, archived)?;
    println!(
        "{} {} experiment(s).",
        if archived { "Archived" } else { "Restored" },
        ids.len()
    );
    Ok(())
}

fn delete(store: &Store, id: &str) -> Result<()> {
    let deleted = crate::local::experiments::delete_experiment(store, id)?;
    println!(
        "Deleted experiment {} ({}) and {} run(s).",
        deleted.experiment.id,
        deleted.experiment.display_name(),
        deleted.runs
    );
    if let Some(sha) = &deleted.branch_commit {
        let branch = &deleted.experiment.branch_name;
        println!("  Deleted branch {branch} (restore with `git branch {branch} {sha}`).");
    }
    Ok(())
}

fn reparent(store: &Store, id: &str, parent: Option<&str>) -> Result<()> {
    let before = crate::local::experiments::move_experiment(store, id, parent)?;
    println!(
        "Moved {} ({}) from {} to {}.",
        before.id,
        before.display_name(),
        before.parent_experiment_id.as_deref().unwrap_or("a root"),
        parent.unwrap_or("a new root")
    );
    println!("  Git branch {} is unchanged.", before.branch_name);
    Ok(())
}

fn wake(store: &Store, exp_id: &str) -> Result<()> {
    if !crate::local::chat::in_local_session() {
        return Err(anyhow!(
            "`orx exp wake` is only available inside a local `orx up` agent session."
        ));
    }
    let session_id = crate::local::chat::launching_chat_session()
        .ok_or_else(|| anyhow!("This agent session has no chat id to wake."))?;
    if store.get_chat_session(&session_id)?.is_none() {
        return Err(anyhow!("The current chat session no longer exists."));
    }
    let run = store
        .latest_run_for_experiment(exp_id)?
        .ok_or_else(|| anyhow!("Experiment {exp_id} has no runs to wake for."))?;
    if run.status == "cancelled" {
        println!("Run {} was cancelled; no wake-up scheduled.", run.id);
        return Ok(());
    }
    let now = crate::store::now_ms();
    store.subscribe_run(&run.id, &session_id, now)?;
    if !crate::local::is_terminal(&run.status) {
        println!("Wake-up scheduled for run {}.", run.id);
        return Ok(());
    }
    let body = store.terminal_notice_body(&run)?;
    let terminal = crate::store::TERMINAL;
    if store.insert_run_notice(&run.id, &session_id, terminal, terminal, &body, now)? {
        println!(
            "Run {} already finished; its result is queued for this chat.",
            run.id
        );
    } else {
        println!("Run {} already delivered its result to this chat.", run.id);
    }
    Ok(())
}

/// `orx exp wait …` — block on run state, one server event stream at a time.
///
/// Two modes, picked by argument:
///   - `<expId>` — level trigger: wait until the experiment's latest run reaches a terminal state (done/failed/cancelled).
///   - `--project` — edge trigger: snapshot every run in the project and return when the first run *completes* — i.e. transitions into a terminal state (done/failed/cancelled). A cancelled result can still report surviving processes; run starts and queued→running transitions are intentionally ignored.
///
/// Gives up after `--timeout` seconds (default 1800) with a non-zero exit so callers can
/// branch on it.
async fn wait(
    exp_id: Option<String>,
    project: Option<String>,
    timeout: Option<u64>,
    interval: Option<u64>,
) -> Result<()> {
    let interval = Duration::from_secs(interval.unwrap_or(5).max(1));
    let deadline = Instant::now() + Duration::from_secs(timeout.unwrap_or(1800));

    match (exp_id, project) {
        (Some(_), Some(_)) => Err(anyhow!("Pass either <expId> or --project, not both.")),
        (None, None) => Err(anyhow!(
            "Specify what to wait on: `orx exp wait <expId>` (one run) or \
             `orx exp wait --project <projectId>` (any run in a project)."
        )),
        (Some(exp_id), None) => {
            let plane = crate::plane::local_plane::retry_on_db_lock(
                || {
                    let store = Store::open_for_reading_within(
                        crate::plane::local_plane::busy_timeout_left(deadline),
                    )?;
                    resolve_experiment(store, &exp_id)
                },
                interval,
                deadline,
            )
            .await?;
            plane.wait(deadline).await
        }
        (None, Some(project_id)) => {
            let plane = crate::plane::local_plane::retry_on_db_lock(
                || {
                    let store = Store::open_for_reading_within(
                        crate::plane::local_plane::busy_timeout_left(deadline),
                    )?;
                    resolve_project(store, Some(&project_id))
                },
                interval,
                deadline,
            )
            .await?;
            plane.wait(deadline).await
        }
    }
}

// --- job-launch helpers shared with the src/local/* backends -----------------

/// Default docker image per flavor family: plain python for CPU flavors, a
/// CUDA-ready pytorch image for GPU flavors. Override with --image.
pub(crate) fn default_hf_image(flavor: &str) -> String {
    if flavor.starts_with("cpu") {
        "python:3.12".to_string()
    } else {
        "pytorch/pytorch:2.6.0-cuda12.4-cudnn9-runtime".to_string()
    }
}

/// The longest `--reason` a stop keeps.
const MAX_REASON: usize = 2048;

/// Who asked `orx exp cancel` to stop a run, and why if they said: the words recorded on the
/// run and who stopped it. An agent's chat makes it the agent's stop. Refuses a reason that is
/// empty or too long.
pub(crate) fn exp_cancel_stop(
    chat_session_id: Option<&str>,
    reason: Option<&str>,
) -> std::result::Result<(String, crate::store::StopContext), String> {
    let reason = reason.map(str::trim);
    if let Some(reason) = reason.filter(|r| r.is_empty() || r.len() > MAX_REASON) {
        return Err(format!(
            "--reason must be 1 to {MAX_REASON} bytes of text (got {} bytes).",
            reason.len()
        ));
    }
    let asked = match chat_session_id {
        Some(id) => format!("Cancel requested by agent session {id} with `orx exp cancel`"),
        None => "Cancel requested with `orx exp cancel`".into(),
    };
    let words = match reason {
        Some(reason) => format!("{asked}: {reason}"),
        None => format!("{asked}."),
    };
    let by = match chat_session_id {
        Some(_) => crate::store::StopBy::Agent,
        None => crate::store::StopBy::User,
    };
    let stop = crate::store::StopContext {
        reason: reason.map(str::to_owned),
        ..crate::store::StopContext::by(by)
    };
    Ok((words, stop))
}

/// Records cancel intent for a run a 0.2.x supervisor owns, under the `cancel.lock` it reads
/// the intent under.
pub(crate) fn request_legacy_run_cancel(store: &Store, run_id: &str, reason: &str) -> Result<()> {
    let lock_path =
        crate::store::log_path(&crate::store::data_dir(), run_id).with_extension("cancel.lock");
    request_legacy_run_cancel_at(store, run_id, reason, &lock_path)
}

fn request_legacy_run_cancel_at(
    store: &Store,
    run_id: &str,
    reason: &str,
    lock_path: &std::path::Path,
) -> Result<()> {
    let lock_file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(lock_path)?;
    let mut cancel_lock = fd_lock::RwLock::new(lock_file);
    let _cancel_guard = cancel_lock.write()?;
    store.get_run(run_id)?.ok_or_else(|| {
        anyhow!(
            "Run {run_id} was not found in the orx store at {}.",
            store.data_dir().display()
        )
    })?;
    store.request_cancel(run_id, reason)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn wait_validates_both_and_neither_targets_before_opening_the_store() {
        assert!(
            super::wait(Some("exp".into()), Some("project".into()), Some(1), None)
                .await
                .unwrap_err()
                .to_string()
                .contains("either")
        );
        assert!(super::wait(None, None, Some(1), None)
            .await
            .unwrap_err()
            .to_string()
            .contains("Specify"));
    }

    use super::*;
    use crate::store::StoredRun;

    fn run_fixture() -> StoredRun {
        StoredRun {
            id: "run-1".into(),
            experiment_id: "experiment-1".into(),
            project_id: "project-1".into(),
            status: "running".into(),
            backend_json: "{}".into(),
            command: String::new(),
            created_at: 1,
            updated_at: 1,
            ended_at: None,
            exit_code: None,
            commit_sha: None,
            result_markdown: None,
            cancel_requested: false,
            cancel_reason: None,
            chat_session_id: None,
        }
    }

    #[test]
    fn cancel_reason_keeps_the_first_requester_and_shows_only_when_cancelled() {
        use crate::store::RunStatus;
        let dir =
            std::env::temp_dir().join(format!("orx-cancel-reason-test-{}", uuid::Uuid::new_v4()));
        let store = Store::open_at(dir.clone()).unwrap();
        let lock_path = dir.join("cancel.lock");
        let starting = StoredRun {
            status: "starting".into(),
            ..run_fixture()
        };
        let finishing = StoredRun {
            id: "run-done".into(),
            ..run_fixture()
        };
        store.upsert_run(&starting).unwrap();
        store.upsert_run(&finishing).unwrap();

        for (run_id, reason) in [
            ("run-1", "first"),
            ("run-1", "second"),
            ("run-done", "first"),
        ] {
            request_legacy_run_cancel_at(&store, run_id, reason, &lock_path).unwrap();
        }
        // A backend's submit upsert lands after the cancel request.
        store.upsert_run(&starting).unwrap();
        store
            .update_status("run-1", RunStatus::Cancelled, Some(2), None)
            .unwrap();
        store
            .update_status("run-done", RunStatus::Done, Some(2), Some(0))
            .unwrap();

        let detail =
            |id| crate::plane::Run::from(&store.get_run(id).unwrap().unwrap()).failure_detail();
        assert_eq!(detail("run-1").as_deref(), Some("reason: first"));
        assert_eq!(detail("run-done"), None);
        // The reason never leaks into a finished run's result.
        assert_eq!(
            store.get_run("run-done").unwrap().unwrap().result_markdown,
            None
        );

        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }
}
