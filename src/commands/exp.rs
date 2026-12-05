use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::Value;

use crate::commands::up::LaunchSettings;
use crate::error::{anyhow, Result};
use crate::local::model::LocalExperiment;
use crate::plane::local_plane::{api, ApiClient};
use crate::plane::Run;
use crate::store::Store;
use crate::{ExpCommand, ViewCommand};

pub async fn run(args: crate::ExpArgs) -> Result<()> {
    let direction = |ancestors, only| match (ancestors, only) {
        (true, _) => "ancestors",
        (_, true) => "only",
        _ => "descendants",
    };
    match args.command {
        ExpCommand::Run(run) if run.estimate => crate::commands::exp_estimate::run(*run).await,
        ExpCommand::Run(run) => launch(*run).await,
        ExpCommand::View { command } => view(command).await,
        ExpCommand::Abandon { run } => {
            let path = format!("runs/{}/abandon", urlencoding::encode(&run));
            api::<Value>(reqwest::Method::POST, &path, None).await?;
            println!(
                "Run {run} abandoned; its cancel stays pending until the job is confirmed gone."
            );
            Ok(())
        }
        ExpCommand::Flag {
            run,
            flag,
            keep,
            stop,
            reason,
            ..
        } => {
            #[derive(Deserialize)]
            struct Flag {
                state: String,
            }
            #[derive(Deserialize)]
            struct Chosen {
                flag: Flag,
            }
            let choice = match (keep, stop) {
                (true, _) => "keep",
                (_, true) => "stop",
                _ => "ask",
            };
            let request = serde_json::json!({
                "flagId": flag,
                "choice": choice,
                "reason": reason,
                "requestId": uuid::Uuid::new_v4().to_string(),
            });
            let path = format!("runs/{}/flag", urlencoding::encode(&run));
            let chosen: Chosen = api(reqwest::Method::POST, &path, Some(&request)).await?;
            println!("\u{2713} Flag {flag} on run {run}: {}.", chosen.flag.state);
            Ok(())
        }
        ExpCommand::Wait {
            exp_id,
            project,
            timeout,
            interval: _,
        } => wait(exp_id, project, timeout).await,
        ExpCommand::Archive {
            exp_id,
            ancestors,
            only,
            ..
        } => archive(&exp_id, direction(ancestors, only), true).await,
        ExpCommand::Unarchive {
            exp_id,
            ancestors,
            only,
            ..
        } => archive(&exp_id, direction(ancestors, only), false).await,
        ExpCommand::Delete { exp_id } => delete(&exp_id).await,
        ExpCommand::Move { exp_id, parent, .. } => reparent(&exp_id, parent).await,
        ExpCommand::Status {
            exp_id,
            scheduler,
            run,
            json,
        } => {
            crate::local::chat::record_chat_target("experiments", &exp_id);
            status(&exp_id, scheduler, run.as_deref(), json).await
        }
        ExpCommand::Desc { exp_id, set, stdin } => {
            crate::local::chat::record_chat_target("experiments", &exp_id);
            desc(&exp_id, set, stdin).await
        }
        ExpCommand::Cancel {
            exp_id,
            run,
            reason,
        } => cancel(exp_id, run, reason).await,
        ExpCommand::Wake { exp_id } => wake(&exp_id).await,
        ExpCommand::Revise { exp_id, run } => {
            let path = format!("runs/{}/revise", urlencoding::encode(&run));
            let body = serde_json::json!({ "experimentId": exp_id });
            api::<Value>(reqwest::Method::POST, &path, Some(&body)).await?;
            println!(
                "\u{2713} Run {run} shows as Revising until experiment {exp_id}'s next run starts or this turn ends."
            );
            Ok(())
        }
    }
}

async fn launch(mut args: crate::ExpRunArgs) -> Result<()> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Launched {
        run: Run,
        backend: String,
        warnings: Vec<String>,
        demo_run_label: Option<String>,
    }
    let in_chat = crate::local::chat::launching_chat_session().is_some();
    args.agent_origin = crate::agent_origin();
    args.caller_config_dir = Some(crate::commands::up::absolute_config_dir());
    args.caller_python_overrides = crate::jobs::caller_python_overrides();
    args.caller_compute_settings = Some(if args.backend.is_some() {
        set_settings(&args).await?.unwrap_or_default()
    } else {
        let mut every = LaunchSettings::new();
        for backend in ["k8s", "slurm", "ray", "openresearch"] {
            args.backend = Some(backend.into());
            let settings = set_settings(&args).await;
            args.backend = None;
            let settings = match settings {
                Ok(Some(settings)) => settings,
                Ok(None) => continue,
                Err(error) => LaunchSettings::from([(
                    "unreadable".to_owned(),
                    Some(format!("Could not read the {backend} settings: {error:#}")),
                )]),
            };
            every.extend(
                settings
                    .into_iter()
                    .map(|(name, value)| (format!("{backend}.{name}"), value)),
            );
        }
        every
    });
    args.invocation_context = args
        .invocation_context
        .take()
        .or_else(|| std::env::var("ORX_INVOCATION_CONTEXT").ok());
    if args.invocation_context.is_none() && in_chat {
        args.codex_thread_id = std::env::var("CODEX_THREAD_ID").ok();
    }
    let body = serde_json::to_value(args)?;
    let launched: Launched = api(reqwest::Method::POST, "runs", Some(&body)).await?;
    for warning in &launched.warnings {
        eprintln!("{warning}");
    }
    let run = launched.run;
    if run.status == "failed" {
        return Err(anyhow!(
            "Compute submission failed for run {}: {}",
            run.id,
            run.failure_detail()
                .unwrap_or_else(|| "no reason recorded".into())
        ));
    }
    println!("\u{2713} Run {} submitted ({}).", run.id, run.status);
    println!(
        "{}",
        crate::invocation::follow_up(&run.experiment_id, &run.id, in_chat)
    );
    if launched.backend != "openresearch" {
        crate::telemetry::capture_experiment_started("run", true, Some(&launched.backend));
        if let Some(label) = launched.demo_run_label {
            crate::telemetry::capture_demo_experiment_started("run", &label);
            crate::telemetry::capture_first_action("demo", "run_experiment");
        }
    }
    Ok(())
}

async fn set_settings(
    args: &crate::ExpRunArgs,
) -> Result<Option<crate::commands::up::LaunchSettings>> {
    Ok(crate::commands::up::launch_settings(args)
        .await?
        .filter(|(_, set)| *set)
        .map(|(settings, _)| settings))
}

#[derive(Deserialize)]
struct StatusRun {
    #[serde(flatten)]
    run: Run,
    #[serde(default)]
    backend: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    experiment: LocalExperiment,
    parent_branch: Option<String>,
    project_run_command: Option<String>,
    runs: Vec<StatusRun>,
    selected: Option<String>,
    monitor: Value,
    monitor_error: Option<String>,
    #[serde(default)]
    scheduler: Value,
}

async fn status(exp_id: &str, scheduler: bool, run_id: Option<&str>, json: bool) -> Result<()> {
    use serde_json::json;

    let mut path = format!(
        "experiments/{}/status?scheduler={scheduler}",
        urlencoding::encode(exp_id)
    );
    if let Some(run) = run_id {
        path.push_str(&format!("&run={}", urlencoding::encode(run)));
    }
    let status: Status = api(reqwest::Method::GET, &path, None).await?;
    let exp = &status.experiment;
    let rows = &status.runs;
    let selected = rows
        .iter()
        .map(|row| &row.run)
        .find(|run| status.selected.as_ref() == Some(&run.id));
    let monitor = &status.monitor;
    if let (Some(id), Some(error)) = (&status.selected, &status.monitor_error) {
        eprintln!(
            "orx up could not read run {id}'s live monitor ({error}); showing its last recorded state."
        );
    }
    if json {
        if let Some(run) = selected.filter(|_| monitor["availability"]["state"] == "unavailable") {
            let reason = monitor["availability"]["reason"]
                .as_str()
                .unwrap_or("The monitor is unavailable.");
            return Err(anyhow!("Run {}: {reason}", run.id));
        }
        let progress = &monitor["progress"];
        let stage =
            monitor["phases"]
                .as_array()
                .and_then(|phases| match progress["phase"].as_u64() {
                    Some(index) => phases.get(index as usize),
                    None => phases.last(),
                });
        let progress = progress.is_object().then(|| {
            json!({
                "done": progress["done"],
                "of": stage.and_then(|stage| stage.get("of")),
                "unit": stage.and_then(|stage| stage.get("unit")),
                "whole": progress["whole"],
            })
        });
        let estimate = &monitor["estimate"];
        let estimate = estimate.is_object().then(|| {
            json!({
                "loMs": estimate["loMs"], "midMs": estimate["midMs"], "hiMs": estimate["hiMs"],
                "at": estimate["at"], "pending": estimate["pending"], "floor": estimate["floor"],
                "untimed": estimate["untimed"].as_array().map_or(&[][..], Vec::as_slice),
            })
        });
        let flags: Vec<_> = monitor["flags"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|flag| json!({"id": flag["id"], "state": flag["state"], "text": flag["text"]}))
            .collect();
        let status = json!({
            "experimentId": exp.id,
            "runId": selected.map(|run| &run.id),
            "status": selected.map(|run| &run.status),
            "stage": stage.and_then(|stage| stage["name"].as_str()).filter(|name| !name.is_empty()),
            "progress": progress,
            "latest": monitor["latest"].as_object().cloned().unwrap_or_default(),
            "estimate": estimate,
            "flags": flags,
        });
        println!("{}", serde_json::to_string_pretty(&status)?);
        return Ok(());
    }
    println!("{}  [local]", exp.display_name());
    println!("  id:       {}", exp.id);
    println!("  branch:   {}", exp.branch_name);
    if exp.archived {
        println!("  archived: yes");
    }
    match (&exp.parent_experiment_id, &status.parent_branch) {
        (Some(parent_id), Some(branch)) => println!("  parent:   {parent_id} (branch {branch})"),
        (Some(parent_id), None) => println!("  parent:   {parent_id}"),
        (None, _) => println!("  parent:   — (root experiment)"),
    }
    let project_command = status.project_run_command.as_deref();
    match crate::local::experiments::effective_run_command(exp, project_command) {
        Some(cmd) if !exp.run_command.trim().is_empty() => println!("  command:  {cmd}"),
        Some(cmd) => println!("  command:  {cmd} (project default)"),
        None => println!(
            "  command:  — (not set — `orx project edit {} --run-command '<cmd>'`)",
            exp.project_id
        ),
    }
    let backend = |row: &StatusRun| {
        serde_json::from_value::<crate::jobs::BackendDescriptor>(row.backend.clone())
    };
    match rows.first() {
        Some(row) => {
            let run = &row.run;
            let commit = run
                .commit_sha
                .as_deref()
                .map(|s| s.chars().take(7).collect::<String>())
                .unwrap_or_else(|| "—".to_string());
            let state_prefix = if selected.is_some_and(|selected| selected.id == run.id) {
                String::new()
            } else {
                format!("{}, ", run.display_status())
            };
            let ran = if run.never_started() {
                "never started".to_owned()
            } else {
                format!(
                    "ran {}",
                    crate::output::format_duration(run.duration_secs())
                )
            };
            println!(
                "  last run: {} ({}commit {}, {ran}, updated {})",
                run.id,
                state_prefix,
                commit,
                crate::local::fmt_ago(run.updated_at)
            );
            for detail in [run.waiting_detail(), run.contact_detail()]
                .into_iter()
                .flatten()
            {
                println!("  {detail}");
            }
            if let Some(next) = run.next_step() {
                println!("  {next}");
            }
            if let Ok(backend) = backend(row) {
                if backend.kind == "slurm_job" {
                    println!(
                        "  requested time limit: {}",
                        backend
                            .timeout_secs
                            .map(|s| format!("{s}s"))
                            .unwrap_or_else(|| "unknown (older run or cluster default)".into())
                    );
                    if backend.job_id.is_some() {
                        println!("  {}", crate::local::slurm::status_resources(&backend));
                    }
                    if let Some(error) = backend.monitoring_error.as_deref() {
                        println!("  {error}");
                    }
                    let scheduler = &status.scheduler;
                    if let Some(details) = scheduler.get("details") {
                        println!("  scheduler: {details}");
                    } else if let Some(unknown) = scheduler["unknown"].as_str() {
                        println!("  scheduler: unknown ({unknown})");
                    }
                }
            }
            if let Some(detail) = run.failure_detail() {
                println!("  {detail}");
            }
            if let Some(sha) = &run.commit_sha {
                println!("  commit:   {sha}");
            }
        }
        None => println!("  last run: — (never run)"),
    }
    for row in rows.iter().skip(1) {
        let run = &row.run;
        if matches!(run.contact, Some(crate::store::Contact::Stopping { .. }))
            || run.cancel_unconfirmed.is_some()
        {
            println!("  run {}: {}", run.id, run.display_status());
        } else {
            for detail in [run.waiting_detail(), run.contact_detail(), run.next_step()]
                .into_iter()
                .flatten()
            {
                println!("  run {}: {detail}", run.id);
            }
        }
        if !matches!(run.status.as_str(), "starting" | "running") {
            continue;
        }
        if let Some(error) = backend(row)
            .ok()
            .and_then(|backend| backend.monitoring_error)
        {
            println!("  older live run {}: {error}", run.id);
        }
    }
    if let Some(text) = monitor["statusText"].as_str() {
        println!("{text}");
    }
    Ok(())
}

async fn cancel(exp_id: Option<String>, run: Option<String>, reason: Option<String>) -> Result<()> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Listed {
        id: String,
        experiment_id: String,
        status: String,
    }
    #[derive(Deserialize)]
    struct Listing {
        runs: Vec<Listed>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Cancelled {
        #[serde(default)]
        already_terminal: bool,
        run: Option<Run>,
    }
    let query = match (&exp_id, &run) {
        (_, Some(id)) => format!("run={}", urlencoding::encode(id)),
        (Some(exp_id), None) => format!("experiment={}", urlencoding::encode(exp_id)),
        (None, None) => return Err(anyhow!("Pass an experiment id or --run <id>.")),
    };
    let client = ApiClient::discover().await?;
    let listing: Listing = client
        .call(reqwest::Method::GET, &format!("runs?{query}"), None)
        .await?;
    if let (Some(id), true) = (&run, listing.runs.is_empty()) {
        return Err(anyhow!(
            "Run {id} was not found. `orx runs` lists their ids."
        ));
    }
    if let (Some(id), Some(exp_id)) = (&run, &exp_id) {
        if listing.runs.iter().any(|run| run.experiment_id != *exp_id) {
            return Err(anyhow!("Run {id} does not belong to experiment {exp_id}."));
        }
    }
    let in_flight: Vec<&str> = listing
        .runs
        .iter()
        .filter(|run| !crate::local::is_terminal(&run.status))
        .map(|run| run.id.as_str())
        .collect();
    if in_flight.is_empty() {
        return Err(match (run, exp_id) {
            (Some(id), _) => anyhow!("Run {id} has already finished."),
            (None, exp_id) => anyhow!(
                "No run in flight for experiment {}.",
                exp_id.as_deref().unwrap_or("this experiment")
            ),
        });
    }
    println!("Cancelling runs:");
    for id in &in_flight {
        println!("  {id}");
    }
    for id in in_flight {
        let path = format!("runs/{}/cancel", urlencoding::encode(id));
        let body = serde_json::json!({ "reason": reason });
        let cancelled: Cancelled = client
            .call(reqwest::Method::POST, &path, Some(&body))
            .await?;
        let Some(run) = cancelled.run.filter(|_| !cancelled.already_terminal) else {
            println!("Run {id} has already finished.");
            continue;
        };
        println!(
            "\u{2713} Cancel requested for run {id}: {}.",
            run.display_status()
        );
        for line in [run.contact_detail(), run.failure_detail(), run.next_step()]
            .into_iter()
            .flatten()
        {
            println!("  {line}");
        }
    }
    Ok(())
}

async fn wake(exp_id: &str) -> Result<()> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Woken {
        run_id: String,
        outcome: String,
    }
    let path = format!("experiments/{}/wake", urlencoding::encode(exp_id));
    let Woken {
        run_id: run,
        outcome,
    } = api(reqwest::Method::POST, &path, None).await?;
    match outcome.as_str() {
        "cancelled" => println!("Run {run} was cancelled; no wake-up scheduled."),
        "scheduled" => println!("Wake-up scheduled for run {run}."),
        "queued" => println!("Run {run} already finished; its result is queued for this chat."),
        "delivered" => println!("Run {run} already delivered its result to this chat."),
        other => {
            return Err(anyhow!(
                "OpenResearch answered `orx exp wake {exp_id}` with {other}, which this orx can't read; check the run with `orx exp status {exp_id}`."
            ))
        }
    }
    Ok(())
}

fn experiment_path(exp_id: &str) -> String {
    format!("experiments/{}", urlencoding::encode(exp_id))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Experiment {
    experiment: LocalExperiment,
    #[serde(default)]
    previous_parent_id: Option<String>,
}

async fn desc(exp_id: &str, set: Option<String>, stdin: bool) -> Result<()> {
    let set = match (set, stdin) {
        (Some(_), true) => return Err(anyhow!("Pass either --set or --stdin, not both.")),
        (None, true) => {
            use tokio::io::AsyncReadExt as _;
            let mut buffer = String::new();
            tokio::io::stdin().read_to_string(&mut buffer).await?;
            Some(buffer)
        }
        (set, false) => set,
    };
    let path = experiment_path(exp_id);
    match set {
        Some(description) => {
            let body = serde_json::json!({ "description": description });
            api::<Value>(reqwest::Method::PATCH, &path, Some(&body)).await?;
            println!("\u{2713} Description saved.");
        }
        None => {
            let Experiment {
                experiment: exp, ..
            } = api(reqwest::Method::GET, &path, None).await?;
            match exp.description.as_deref().filter(|d| !d.trim().is_empty()) {
                Some(d) => println!("{d}"),
                None => eprintln!(
                    "No description set. Add one with `orx exp desc {} --set \"…\"`.",
                    exp.id
                ),
            }
        }
    }
    Ok(())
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
            let path = format!("experiments/{}/view", urlencoding::encode(&exp_id));
            let saved: Value = api(reqwest::Method::PUT, &path, Some(&body)).await?;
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
            let path = format!("experiments/{}/view", urlencoding::encode(&exp_id));
            let described: Value = api(reqwest::Method::GET, &path, None).await?;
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
            let run_id = run_id
                .as_deref()
                .unwrap_or(crate::local::resolve::SHOWN_RUN);
            let path = format!("runs/{}/view/show", urlencoding::encode(run_id));
            #[derive(Deserialize)]
            struct Shown {
                text: String,
            }
            let shown: Shown = api(reqwest::Method::GET, &path, None).await?;
            println!("{}", shown.text);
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
            let path = format!("runs/{}/view/check", urlencoding::encode(&run_id));
            let report: Value = api(reqwest::Method::POST, &path, Some(&body)).await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
                return Ok(());
            }
            println!("{}", checked(&report));
            Ok(())
        }
    }
}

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

async fn archive(exp_id: &str, direction: &str, archived: bool) -> Result<()> {
    #[derive(Deserialize)]
    struct Archived {
        ids: Vec<String>,
    }
    let body = serde_json::json!({ "direction": direction, "archived": archived });
    let path = format!("{}/archive", experiment_path(exp_id));
    let changed: Archived = api(reqwest::Method::PATCH, &path, Some(&body)).await?;
    println!(
        "{} {} experiment(s).",
        if archived { "Archived" } else { "Restored" },
        changed.ids.len()
    );
    Ok(())
}

async fn delete(exp_id: &str) -> Result<()> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Deleted {
        experiment: LocalExperiment,
        runs: u64,
        branch_commit: Option<String>,
    }
    let deleted: Deleted = api(reqwest::Method::DELETE, &experiment_path(exp_id), None).await?;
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

async fn reparent(exp_id: &str, parent: Option<String>) -> Result<()> {
    let body = serde_json::json!({ "parent": parent });
    let moved: Experiment = api(
        reqwest::Method::PATCH,
        &experiment_path(exp_id),
        Some(&body),
    )
    .await?;
    let before = &moved.experiment;
    println!(
        "Moved {} ({}) from {} to {}.",
        before.id,
        before.display_name(),
        moved.previous_parent_id.as_deref().unwrap_or("a root"),
        parent.as_deref().unwrap_or("a new root")
    );
    println!("  Git branch {} is unchanged.", before.branch_name);
    Ok(())
}

async fn wait(exp_id: Option<String>, project: Option<String>, timeout: Option<u64>) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(timeout.unwrap_or(1800));
    let filter = match (exp_id, project) {
        (Some(_), Some(_)) => return Err(anyhow!("Pass either <expId> or --project, not both.")),
        (None, None) => {
            return Err(anyhow!(
                "Specify what to wait on: `orx exp wait <expId>` (one run) or \
                 `orx exp wait --project <projectId>` (any run in a project)."
            ))
        }
        (experiment, project) => crate::commands::up::api_v2::Filter {
            experiment,
            project,
            wait: true,
            ..Default::default()
        },
    };
    let client = tokio::time::timeout(
        deadline.saturating_duration_since(Instant::now()),
        ApiClient::discover(),
    )
    .await
    .map_err(|_| anyhow!("Timed out waiting for the OpenResearch server to start."))??;
    client.wait(filter, deadline).await
}

pub(crate) fn default_hf_image(flavor: &str) -> String {
    if flavor.starts_with("cpu") {
        "python:3.12".to_string()
    } else {
        "pytorch/pytorch:2.6.0-cuda12.4-cudnn9-runtime".to_string()
    }
}

const MAX_REASON: usize = 2048;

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

pub(crate) fn request_legacy_run_cancel(store: &Store, run_id: &str, reason: &str) -> Result<()> {
    let lock_path =
        crate::store::log_path(&crate::store::data_dir(), run_id).with_extension("cancel.lock");
    let lock_file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(lock_path)?;
    let mut cancel_lock = fd_lock::RwLock::new(lock_file);
    let _cancel_guard = cancel_lock.write()?;
    store.get_run(run_id)?.ok_or_else(|| {
        crate::local::resolve::not_found(format!(
            "Run {run_id} was not found. `orx runs` lists their ids."
        ))
    })?;
    store.request_cancel(run_id, reason)?;
    Ok(())
}
