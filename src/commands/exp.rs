use std::fmt::Write as _;
use std::time::{Duration, Instant};

use crate::commands::up::cli::{self, Caller, Command, Reply};
use crate::error::{anyhow, Result};
use crate::plane::local_plane::ApiClient;
use crate::plane::Run;
use crate::store::Store;
use crate::{ExpCommand, ViewCommand};

pub async fn run(args: crate::ExpArgs) -> Result<()> {
    let archive = |exp_id, ancestors, only, archived| {
        use crate::local::experiments::ArchiveDirection;
        let direction = if ancestors {
            ArchiveDirection::Ancestors
        } else if only {
            ArchiveDirection::Only
        } else {
            ArchiveDirection::Descendants
        };
        Command::ExpArchive {
            exp_id,
            direction,
            archived,
        }
    };
    let command = match args.command {
        ExpCommand::Run(run) if run.estimate => Command::ExpEstimate(run),
        ExpCommand::Run(run) => return ApiClient::discover().await?.launch(*run).await,
        ExpCommand::View { command } => return view(command).await,
        ExpCommand::Abandon { run } => return ApiClient::discover().await?.abandon(&run).await,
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
            return ApiClient::discover()
                .await?
                .flag(&run, &flag, choice, reason.as_deref())
                .await;
        }
        ExpCommand::Wait {
            exp_id,
            project,
            timeout,
            interval: _,
        } => return wait(exp_id, project, timeout).await,
        ExpCommand::Archive {
            exp_id,
            ancestors,
            only,
            ..
        } => archive(exp_id, ancestors, only, true),
        ExpCommand::Unarchive {
            exp_id,
            ancestors,
            only,
            ..
        } => archive(exp_id, ancestors, only, false),
        ExpCommand::Delete { exp_id } => Command::ExpDelete { exp_id },
        ExpCommand::Move { exp_id, parent, .. } => Command::ExpMove { exp_id, parent },
        ExpCommand::Status {
            exp_id,
            scheduler,
            run,
            json,
        } => {
            crate::local::chat::record_chat_target("experiments", &exp_id);
            Command::ExpStatus {
                exp_id,
                scheduler,
                run,
                json,
            }
        }
        ExpCommand::Desc { exp_id, set, stdin } => {
            crate::local::chat::record_chat_target("experiments", &exp_id);
            let set = match crate::plane::DescInput::resolve(set, stdin).await? {
                crate::plane::DescInput::Set(text) => Some(text),
                crate::plane::DescInput::Get => None,
            };
            Command::ExpDesc { exp_id, set }
        }
        ExpCommand::Cancel {
            exp_id,
            run,
            reason,
        } => {
            return ApiClient::discover()
                .await?
                .cancel(exp_id.as_deref(), run.as_deref(), reason.as_deref())
                .await
        }
        ExpCommand::Wake { exp_id } => Command::ExpWake { exp_id },
        ExpCommand::Revise { exp_id, run } => {
            return ApiClient::discover().await?.revise(&exp_id, &run).await
        }
    };
    cli::ask(command).await?;
    Ok(())
}

pub(crate) async fn status(
    store: &Store,
    exp_id: &str,
    scheduler: bool,
    run_id: Option<&str>,
    json: bool,
    reply: &mut Reply,
) -> Result<()> {
    let exp = &crate::local::resolve::resolve_experiment(store, exp_id)?;
    let runs = store.list_runs_by_experiment(&exp.id)?;
    let selected = match run_id {
        Some(id) => Some(
            runs.iter()
                .find(|run| run.id == id)
                .ok_or_else(|| anyhow!("Run {id} does not belong to experiment {}", exp.id))?,
        ),
        None => runs
            .iter()
            .find(|run| matches!(run.status.as_str(), "submitting" | "starting" | "running"))
            .or_else(|| runs.first()),
    };
    let monitor = match selected {
        Some(row) => Some(run_monitor(store, row, reply)?),
        None => None,
    };
    if json {
        use serde_json::{json, Value};

        let monitor = monitor.as_ref().unwrap_or(&Value::Null);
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
        writeln!(reply.out, "{}", serde_json::to_string_pretty(&status)?)?;
        return Ok(());
    }
    let out = &mut reply.out;
    writeln!(out, "{}  [local]", exp.display_name())?;
    writeln!(out, "  id:       {}", exp.id)?;
    writeln!(out, "  branch:   {}", exp.branch_name)?;
    if exp.archived {
        writeln!(out, "  archived: yes")?;
    }
    match &exp.parent_experiment_id {
        Some(parent_id) => match store.get_local_experiment(parent_id)? {
            Some(parent) => writeln!(
                out,
                "  parent:   {} (branch {})",
                parent_id, parent.branch_name
            )?,
            None => writeln!(out, "  parent:   {}", parent_id)?,
        },
        None => writeln!(out, "  parent:   — (root experiment)")?,
    }
    let project = store.get_local_project(&exp.project_id)?;
    let project_command = project.as_ref().and_then(|p| p.run_command.as_deref());
    match crate::local::experiments::effective_run_command(exp, project_command) {
        Some(cmd) if !exp.run_command.trim().is_empty() => writeln!(out, "  command:  {cmd}")?,
        Some(cmd) => writeln!(out, "  command:  {cmd} (project default)")?,
        None => writeln!(
            out,
            "  command:  — (not set — `orx project edit {} --run-command '<cmd>'`)",
            exp.project_id
        )?,
    }

    match runs.first() {
        Some(r) => {
            let state = store.engine_run_state(&r.id)?;
            let run = Run::from_store(store, r)?;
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
            let launch = state.and_then(|state| state.launch);
            let backend = crate::store::public_backend(&r.backend_json, launch.as_ref())
                .map(|backend| backend.to_string())
                .unwrap_or_default();
            if let Ok(backend) = crate::jobs::BackendDescriptor::parse(&backend) {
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
                    if scheduler {
                        match backend.slurm_ref() {
                            Ok((host, job_id)) => match tokio::time::timeout(
                                Duration::from_secs(15),
                                crate::jobs::slurm::diagnostics(host, job_id),
                            )
                            .await
                            {
                                Ok(Ok(details)) => writeln!(out, "  scheduler: {details}")?,
                                Ok(Err(error)) => writeln!(out, "  scheduler: unknown ({error})")?,
                                Err(_) => writeln!(out, "  scheduler: unknown (query timed out)")?,
                            },
                            Err(_) => writeln!(out, "  scheduler: unknown (job not submitted)")?,
                        }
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
    for older in runs.iter().skip(1) {
        let run = Run::from_store(store, older)?;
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
        if !matches!(older.status.as_str(), "starting" | "running") {
            continue;
        }
        let error = crate::jobs::BackendDescriptor::parse(&older.backend_json)
            .ok()
            .and_then(|backend| backend.monitoring_error);
        if let Some(error) = error {
            writeln!(out, "  older live run {}: {error}", older.id)?;
        }
    }
    if let Some(text) = monitor.as_ref().and_then(|m| m["statusText"].as_str()) {
        writeln!(out, "{text}")?;
    }
    Ok(())
}

fn run_monitor(
    store: &Store,
    run: &crate::store::StoredRun,
    reply: &mut Reply,
) -> Result<serde_json::Value> {
    match crate::engine::monitor::monitor(store, run) {
        Ok((_, monitor)) => Ok(crate::engine::monitor::bounded(monitor)),
        Err(error) => {
            writeln!(
                reply.err,
                "orx up could not read run {}'s monitor ({error:#}); reading it from disk.",
                run.id
            )?;
            crate::engine::monitor::offline(store, run, crate::store::now_ms())
        }
    }
}

pub(crate) fn desc(
    store: &Store,
    exp_id: &str,
    set: Option<String>,
    reply: &mut Reply,
) -> Result<()> {
    let mut exp = crate::local::resolve::resolve_experiment(store, exp_id)?;
    match set {
        Some(description) => {
            exp.description = Some(description);
            store.update_local_experiment(&exp)?;
            writeln!(reply.out, "\u{2713} Description saved.")?;
        }
        None => match exp.description.as_deref().filter(|d| !d.trim().is_empty()) {
            Some(d) => writeln!(reply.out, "{d}")?,
            None => writeln!(
                reply.err,
                "No description set. Add one with `orx exp desc {} --set \"…\"`.",
                exp.id
            )?,
        },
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
        ViewCommand::Get { exp_id, json } => {
            cli::ask(Command::ExpViewGet { exp_id, json }).await?;
            Ok(())
        }
        ViewCommand::Show { run_id } => {
            let run_id = match run_id {
                Some(id) => id,
                None => cli::ask(Command::ShownRun)
                    .await?
                    .as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| anyhow!("OpenResearch named no shown run. Pass its id with `orx exp view show RUN`."))?,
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

pub(crate) fn view_get(store: &Store, exp_id: &str, json: bool, reply: &mut Reply) -> Result<()> {
    let described =
        crate::engine::view::described(store, exp_id).map_err(|refusal| match refusal {
            crate::engine::view::Refusal::Missing(message)
            | crate::engine::view::Refusal::Invalid(message)
            | crate::engine::view::Refusal::Changed(message)
            | crate::engine::view::Refusal::Failed(message) => anyhow!("{message}"),
        })?;
    let out = &mut reply.out;
    if json {
        writeln!(out, "{}", serde_json::to_string_pretty(&described)?)?;
        return Ok(());
    }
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
    Ok(())
}

pub(crate) fn shown_run(store: &Store, caller: &Caller, reply: &mut Reply) -> Result<()> {
    let chat = caller.chat_session_id.as_deref().ok_or_else(|| {
        anyhow!("Pass a run id: `orx exp view show RUN`. Find run ids with `orx runs <projectId>`.")
    })?;
    let runs: Vec<_> = store
        .chat_shown_runs()?
        .into_iter()
        .filter(|shown| shown.session_id == chat)
        .collect();
    reply.data = match runs.as_slice() {
        [shown] => serde_json::json!(shown.run.id),
        [] => {
            return Err(anyhow!(
                "No run is shown in this chat. Pass its id with `orx exp view show RUN`."
            ))
        }
        _ => {
            return Err(anyhow!(
                "This chat shows several runs: {}. Choose one with `orx exp view show RUN`.",
                runs.iter()
                    .map(|shown| shown.run.id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
        }
    };
    Ok(())
}

pub(crate) fn archive(
    store: &mut Store,
    id: &str,
    direction: crate::local::experiments::ArchiveDirection,
    archived: bool,
    reply: &mut Reply,
) -> Result<()> {
    let ids = crate::local::experiments::set_archived(store, id, direction, archived)?;
    writeln!(
        reply.out,
        "{} {} experiment(s).",
        if archived { "Archived" } else { "Restored" },
        ids.len()
    )?;
    Ok(())
}

pub(crate) fn delete(store: &Store, id: &str, reply: &mut Reply) -> Result<()> {
    let deleted = crate::local::experiments::delete_experiment(store, id)?;
    writeln!(
        reply.out,
        "Deleted experiment {} ({}) and {} run(s).",
        deleted.experiment.id,
        deleted.experiment.display_name(),
        deleted.runs
    )?;
    if let Some(sha) = &deleted.branch_commit {
        let branch = &deleted.experiment.branch_name;
        writeln!(
            reply.out,
            "  Deleted branch {branch} (restore with `git branch {branch} {sha}`)."
        )?;
    }
    Ok(())
}

pub(crate) fn reparent(
    store: &Store,
    id: &str,
    parent: Option<&str>,
    reply: &mut Reply,
) -> Result<()> {
    let before = crate::local::experiments::move_experiment(store, id, parent)?;
    writeln!(
        reply.out,
        "Moved {} ({}) from {} to {}.",
        before.id,
        before.display_name(),
        before.parent_experiment_id.as_deref().unwrap_or("a root"),
        parent.unwrap_or("a new root")
    )?;
    writeln!(
        reply.out,
        "  Git branch {} is unchanged.",
        before.branch_name
    )?;
    Ok(())
}

pub(crate) fn wake(store: &Store, caller: &Caller, exp_id: &str, reply: &mut Reply) -> Result<()> {
    if !caller.in_local_session {
        return Err(anyhow!(
            "`orx exp wake` is only available inside a local `orx up` agent session."
        ));
    }
    let session_id = caller
        .chat_session_id
        .as_deref()
        .ok_or_else(|| anyhow!("This agent session has no chat id to wake."))?;
    if store.get_chat_session(session_id)?.is_none() {
        return Err(anyhow!("The current chat session no longer exists."));
    }
    let run = store
        .latest_run_for_experiment(exp_id)?
        .ok_or_else(|| anyhow!("Experiment {exp_id} has no runs to wake for."))?;
    let out = &mut reply.out;
    if run.status == "cancelled" {
        writeln!(out, "Run {} was cancelled; no wake-up scheduled.", run.id)?;
        return Ok(());
    }
    let now = crate::store::now_ms();
    store.subscribe_run(&run.id, session_id, now)?;
    if !crate::local::is_terminal(&run.status) {
        writeln!(out, "Wake-up scheduled for run {}.", run.id)?;
        return Ok(());
    }
    let body = store.terminal_notice_body(&run)?;
    let terminal = crate::store::TERMINAL;
    if store.insert_run_notice(&run.id, session_id, terminal, terminal, &body, now)? {
        writeln!(
            out,
            "Run {} already finished; its result is queued for this chat.",
            run.id
        )?;
    } else {
        writeln!(
            out,
            "Run {} already delivered its result to this chat.",
            run.id
        )?;
    }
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
