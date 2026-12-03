use std::fmt::Write as _;
use std::time::{Duration, Instant};

use crate::error::{anyhow, Result};
use crate::plane::local_plane::ApiClient;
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
        ExpCommand::Run(run) => ApiClient::discover().await?.launch(*run).await,
        ExpCommand::View { command } => view(command).await,
        ExpCommand::Abandon { run } => {
            let path = format!("runs/{}/abandon", urlencoding::encode(&run));
            ApiClient::discover()
                .await?
                .call(reqwest::Method::POST, &path, None)
                .await?;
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
            let accepted = ApiClient::discover()
                .await?
                .call(reqwest::Method::POST, &path, Some(&request))
                .await?;
            let state = accepted["flag"]["state"].as_str().ok_or_else(|| {
                anyhow!("OpenResearch did not return a state for flag {flag} on run {run}. Check it with `orx exp status <expId> --run {run}`.")
            })?;
            println!("\u{2713} Flag {flag} on run {run}: {state}.");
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
            let set = match crate::plane::DescInput::resolve(set, stdin).await? {
                crate::plane::DescInput::Set(text) => Some(text),
                crate::plane::DescInput::Get => None,
            };
            desc(&exp_id, set).await
        }
        ExpCommand::Cancel {
            exp_id,
            run,
            reason,
        } => cancel(exp_id, run, reason).await,
        ExpCommand::Wake { exp_id } => wake(&exp_id).await,
        ExpCommand::Revise { exp_id, run } => {
            let path = format!("runs/{}/revise", urlencoding::encode(&run));
            ApiClient::discover()
                .await?
                .call(
                    reqwest::Method::POST,
                    &path,
                    Some(&serde_json::json!({ "experimentId": exp_id })),
                )
                .await?;
            println!(
                "\u{2713} Run {run} shows as Revising until experiment {exp_id}'s next run starts or this turn ends."
            );
            Ok(())
        }
    }
}

async fn status(exp_id: &str, scheduler: bool, run_id: Option<&str>, json: bool) -> Result<()> {
    use serde_json::{json, Value};

    let client = ApiClient::discover().await?;
    let path = format!(
        "experiments/{}/status{}",
        urlencoding::encode(exp_id),
        if scheduler { "?scheduler=true" } else { "" }
    );
    let status = client.call(reqwest::Method::GET, &path, None).await?;
    let exp = &status["experiment"];
    let exp_id = exp["id"].as_str().unwrap_or(exp_id);
    let rows = status["runs"].as_array().map_or(&[][..], Vec::as_slice);
    let selected = match run_id {
        Some(id) => Some(
            rows.iter()
                .find(|run| run["id"] == id)
                .ok_or_else(|| anyhow!("Run {id} does not belong to experiment {exp_id}"))?,
        ),
        None => rows
            .iter()
            .find(|run| {
                matches!(
                    run["status"].as_str(),
                    Some("submitting" | "starting" | "running")
                )
            })
            .or_else(|| rows.first()),
    };
    let monitor = match selected.and_then(|run| run["id"].as_str()) {
        Some(id) => {
            let path = format!("runs/{}/monitor?offline=true", urlencoding::encode(id));
            let monitor = client.call(reqwest::Method::GET, &path, None).await?;
            if let Some(error) = monitor["offline"].as_str() {
                eprintln!(
                    "orx up could not read run {id}'s monitor ({error}); reading it from disk."
                );
            }
            Some(monitor)
        }
        None => None,
    };
    if json {
        let monitor = monitor.as_ref().unwrap_or(&Value::Null);
        if let Some(run) = selected.filter(|_| monitor["availability"]["state"] == "unavailable") {
            let reason = monitor["availability"]["reason"]
                .as_str()
                .unwrap_or("The monitor is unavailable.");
            return Err(anyhow!(
                "Run {}: {reason}",
                run["id"].as_str().unwrap_or_default()
            ));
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
            "experimentId": exp_id,
            "runId": selected.map(|run| &run["id"]),
            "status": selected.map(|run| &run["status"]),
            "stage": stage.and_then(|stage| stage["name"].as_str()).filter(|name| !name.is_empty()),
            "progress": progress,
            "latest": monitor["latest"].as_object().cloned().unwrap_or_default(),
            "estimate": estimate,
            "flags": flags,
        });
        println!("{}", serde_json::to_string_pretty(&status)?);
        return Ok(());
    }
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let mut out = String::new();
    writeln!(out, "{}  [local]", text(&status["displayName"]))?;
    writeln!(out, "  id:       {exp_id}")?;
    writeln!(out, "  branch:   {}", text(&exp["branchName"]))?;
    if exp["archived"] == true {
        writeln!(out, "  archived: yes")?;
    }
    match (
        exp["parentExperimentId"].as_str(),
        status["parentBranch"].as_str(),
    ) {
        (Some(parent_id), Some(branch)) => {
            writeln!(out, "  parent:   {parent_id} (branch {branch})")?
        }
        (Some(parent_id), None) => writeln!(out, "  parent:   {parent_id}")?,
        (None, _) => writeln!(out, "  parent:   — (root experiment)")?,
    }
    let command = |value: &Value| {
        value
            .as_str()
            .filter(|command| !command.trim().is_empty())
            .map(str::to_owned)
    };
    match (
        command(&exp["runCommand"]),
        command(&status["projectRunCommand"]),
    ) {
        (Some(cmd), _) => writeln!(out, "  command:  {cmd}")?,
        (None, Some(cmd)) => writeln!(out, "  command:  {cmd} (project default)")?,
        (None, None) => writeln!(
            out,
            "  command:  — (not set — `orx project edit {} --run-command '<cmd>'`)",
            text(&exp["projectId"])
        )?,
    }
    let backend = |row: &Value| crate::jobs::BackendDescriptor::parse(&text(&row["backendJson"]));
    match rows.first() {
        Some(row) => {
            let run: Run = serde_json::from_value(row.clone())?;
            let commit = run
                .commit_sha
                .as_deref()
                .map(|s| s.chars().take(7).collect::<String>())
                .unwrap_or_else(|| "—".to_string());
            let state_prefix = if selected.is_some_and(|selected| selected["id"] == run.id.as_str())
            {
                String::new()
            } else {
                format!("{}, ", run.display_status())
            };
            let ran = if run.never_started() {
                "never started".to_owned()
            } else {
                format!("ran {}", crate::output::format_duration(run.duration_secs))
            };
            writeln!(
                out,
                "  last run: {} ({}commit {}, {ran}, updated {})",
                run.id, state_prefix, commit, run.updated_display
            )?;
            for detail in [run.waiting_detail(), run.contact_detail()]
                .into_iter()
                .flatten()
            {
                writeln!(out, "  {detail}")?;
            }
            if let Some(next) = run.next_step() {
                writeln!(out, "  {next}")?;
            }
            if let Ok(backend) = backend(row) {
                if backend.kind == "slurm_job" {
                    writeln!(
                        out,
                        "  requested time limit: {}",
                        backend
                            .timeout_secs
                            .map(|s| format!("{s}s"))
                            .unwrap_or_else(|| "unknown (older run or cluster default)".into())
                    )?;
                    if backend.job_id.is_some() {
                        writeln!(out, "  {}", crate::local::slurm::status_resources(&backend))?;
                    }
                    if let Some(error) = backend.monitoring_error.as_deref() {
                        writeln!(out, "  {error}")?;
                    }
                    let scheduler = &status["scheduler"];
                    if let Some(details) = scheduler.get("details") {
                        writeln!(out, "  scheduler: {details}")?;
                    } else if let Some(unknown) = scheduler["unknown"].as_str() {
                        writeln!(out, "  scheduler: unknown ({unknown})")?;
                    }
                }
            }
            if let Some(detail) = run.failure_detail() {
                writeln!(out, "  {detail}")?;
            }
            if let Some(sha) = &run.commit_sha {
                writeln!(out, "  commit:   {}", sha)?;
            }
        }
        None => writeln!(out, "  last run: — (never run)")?,
    }
    for row in rows.iter().skip(1) {
        let run: Run = serde_json::from_value(row.clone())?;
        if matches!(run.contact, crate::store::Contact::Stopping { .. })
            || run.cancel_unconfirmed.is_some()
        {
            writeln!(out, "  run {}: {}", run.id, run.display_status())?;
        } else {
            for detail in [run.waiting_detail(), run.contact_detail(), run.next_step()]
                .into_iter()
                .flatten()
            {
                writeln!(out, "  run {}: {detail}", run.id)?;
            }
        }
        if !matches!(run.status.as_str(), "starting" | "running") {
            continue;
        }
        if let Some(error) = backend(row)
            .ok()
            .and_then(|backend| backend.monitoring_error)
        {
            writeln!(out, "  older live run {}: {error}", run.id)?;
        }
    }
    if let Some(text) = monitor.as_ref().and_then(|m| m["statusText"].as_str()) {
        writeln!(out, "{text}")?;
    }
    print!("{out}");
    Ok(())
}

async fn cancel(exp_id: Option<String>, run: Option<String>, reason: Option<String>) -> Result<()> {
    let client = ApiClient::discover().await?;
    let runs: Vec<Run> = match (&exp_id, &run) {
        (_, Some(id)) => {
            let path = format!("runs/{}/cancel", urlencoding::encode(id));
            let body = serde_json::json!({ "experimentId": exp_id, "reason": reason });
            let cancelled = client
                .call(reqwest::Method::POST, &path, Some(&body))
                .await?;
            if cancelled["alreadyTerminal"] == true {
                return Err(anyhow!("Run {id} has already finished."));
            }
            vec![serde_json::from_value(cancelled["run"].clone())?]
        }
        (Some(exp_id), None) => {
            let path = format!("experiments/{}/cancel", urlencoding::encode(exp_id));
            let body = serde_json::json!({ "reason": reason });
            let cancelled = client
                .call(reqwest::Method::POST, &path, Some(&body))
                .await?;
            serde_json::from_value(cancelled["runs"].clone())?
        }
        (None, None) => return Err(anyhow!("Pass an experiment id or --run <id>.")),
    };
    for run in runs {
        println!(
            "\u{2713} Cancel requested for run {}: {}.",
            run.id,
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
    let path = format!("experiments/{}/wake", urlencoding::encode(exp_id));
    let woken = ApiClient::discover()
        .await?
        .call(reqwest::Method::POST, &path, None)
        .await?;
    let run = woken["runId"].as_str().unwrap_or_default();
    match woken["outcome"].as_str() {
        Some("cancelled") => println!("Run {run} was cancelled; no wake-up scheduled."),
        Some("scheduled") => println!("Wake-up scheduled for run {run}."),
        Some("queued") => {
            println!("Run {run} already finished; its result is queued for this chat.")
        }
        Some("delivered") => println!("Run {run} already delivered its result to this chat."),
        _ => {
            return Err(anyhow!(
                "OpenResearch answered `orx exp wake {exp_id}` with {woken}, which this orx can't read; check the run with `orx exp status {exp_id}`."
            ))
        }
    }
    Ok(())
}

fn experiment_path(exp_id: &str) -> String {
    format!("experiments/{}", urlencoding::encode(exp_id))
}

fn experiment(answer: &serde_json::Value) -> Result<crate::local::model::LocalExperiment> {
    Ok(serde_json::from_value(answer["experiment"].clone())?)
}

async fn desc(exp_id: &str, set: Option<String>) -> Result<()> {
    let client = ApiClient::discover().await?;
    let path = experiment_path(exp_id);
    match set {
        Some(description) => {
            let body = serde_json::json!({ "description": description });
            client
                .call(reqwest::Method::PATCH, &path, Some(&body))
                .await?;
            println!("\u{2713} Description saved.");
        }
        None => {
            let exp = experiment(&client.call(reqwest::Method::GET, &path, None).await?)?;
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
        ViewCommand::Get { exp_id, json } => view_get(&exp_id, json).await,
        ViewCommand::Show { run_id } => {
            let run_id = run_id
                .as_deref()
                .unwrap_or(crate::local::resolve::SHOWN_RUN);
            let path = format!("runs/{}/view/show", urlencoding::encode(run_id));
            let report = ApiClient::discover()
                .await?
                .call(reqwest::Method::GET, &path, None)
                .await?;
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
            let path = format!("runs/{}/view/check", urlencoding::encode(&run_id));
            let report = ApiClient::discover()
                .await?
                .call(reqwest::Method::POST, &path, Some(&body))
                .await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
                return Ok(());
            }
            println!("{}", checked(&report));
            Ok(())
        }
    }
}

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

async fn set_view(exp_id: &str, body: serde_json::Value) -> Result<serde_json::Value> {
    let client = crate::plane::local_plane::ApiClient::discover().await?;
    let path = format!("experiments/{}/view", urlencoding::encode(exp_id));
    let current = client
        .api_request(reqwest::Method::HEAD, &path)
        .send()
        .await?;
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
        .api_request(reqwest::Method::PUT, &path)
        .header(reqwest::header::IF_MATCH, etag)
        .json(&body);
    answer(request).await
}

async fn view_get(exp_id: &str, json: bool) -> Result<()> {
    let path = format!("experiments/{}/view", urlencoding::encode(exp_id));
    let described = ApiClient::discover()
        .await?
        .call(reqwest::Method::GET, &path, None)
        .await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&described)?);
        return Ok(());
    }
    let mut out = String::new();
    match described["markup"].as_str() {
        Some(markup) => write!(out, "{markup}")?,
        None => {
            writeln!(
                out,
                "No view set for {exp_id}. OpenResearch draws a default from its first signal:\n"
            )?;
            write!(out, "{}", described["derived"].as_str().unwrap_or_default())?;
        }
    }
    if described["patterns"]
        .as_array()
        .is_some_and(|p| !p.is_empty())
    {
        writeln!(
            out,
            "\nPatterns:\n{}",
            serde_json::to_string_pretty(&described["patterns"])?
        )?;
    }
    let config: serde_json::Map<String, serde_json::Value> = ["plan", "rules", "brief", "watch"]
        .into_iter()
        .filter(|key| {
            described[*key].as_array().is_some_and(|p| !p.is_empty()) || described[*key].is_object()
        })
        .map(|key| (key.to_owned(), described[key].clone()))
        .collect();
    if !config.is_empty() {
        writeln!(out, "\nConfig:\n{}", serde_json::to_string_pretty(&config)?)?;
    }
    print!("{out}");
    Ok(())
}

async fn archive(exp_id: &str, direction: &str, archived: bool) -> Result<()> {
    let body = serde_json::json!({ "direction": direction, "archived": archived });
    let changed = ApiClient::discover()
        .await?
        .call(
            reqwest::Method::PATCH,
            &format!("{}/archive", experiment_path(exp_id)),
            Some(&body),
        )
        .await?;
    let count = changed["ids"].as_array().map(Vec::len).ok_or_else(|| {
        anyhow!("OpenResearch archived {exp_id}'s experiments but did not say which. Check them with `orx project view`.")
    })?;
    println!(
        "{} {count} experiment(s).",
        if archived { "Archived" } else { "Restored" }
    );
    Ok(())
}

async fn delete(exp_id: &str) -> Result<()> {
    let deleted = ApiClient::discover()
        .await?
        .call(reqwest::Method::DELETE, &experiment_path(exp_id), None)
        .await?;
    let exp = experiment(&deleted)?;
    let runs = deleted["runs"].as_u64().ok_or_else(|| {
        anyhow!("OpenResearch deleted experiment {exp_id} but did not say how many runs it had.")
    })?;
    println!(
        "Deleted experiment {} ({}) and {runs} run(s).",
        exp.id,
        exp.display_name()
    );
    if let Some(sha) = deleted["branchCommit"].as_str() {
        let branch = &exp.branch_name;
        println!("  Deleted branch {branch} (restore with `git branch {branch} {sha}`).");
    }
    Ok(())
}

async fn reparent(exp_id: &str, parent: Option<String>) -> Result<()> {
    let body = serde_json::json!({ "parent": parent });
    let moved = ApiClient::discover()
        .await?
        .call(
            reqwest::Method::PATCH,
            &experiment_path(exp_id),
            Some(&body),
        )
        .await?;
    let exp = experiment(&moved)?;
    println!(
        "Moved {} ({}) from {} to {}.",
        exp.id,
        exp.display_name(),
        moved["previousParentId"].as_str().unwrap_or("a root"),
        parent.as_deref().unwrap_or("a new root")
    );
    println!("  Git branch {} is unchanged.", exp.branch_name);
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
