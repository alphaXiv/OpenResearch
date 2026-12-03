use std::time::{Duration, Instant};

use super::Run;
use crate::commands::remote_host::RELAUNCH_WAIT;
use crate::error::{anyhow, Result};
use crate::ExpRunArgs;

fn experiment_wait_progress(run: Option<(&str, &str)>, last_status: &mut Option<String>) {
    match run {
        Some((id, status)) if last_status.as_deref() != Some(status) => {
            eprintln!("{id}  {status}");
            *last_status = Some(status.into());
        }
        None if last_status.is_none() => {
            eprintln!("No run yet for this experiment — waiting for one to start…");
            *last_status = Some(String::new());
        }
        _ => {}
    }
}

fn project_wait_progress(total: usize, in_flight: usize) {
    if in_flight == 0 {
        eprintln!("No runs in flight in this project ({total} run(s), all terminal).");
    } else {
        eprintln!("Watching {total} run(s) in project ({in_flight} in flight) — returning on the first completion…");
    }
}

#[derive(Clone)]
pub(crate) struct ApiClient {
    server: crate::commands::remote_host::ServerDescriptor,
    http: reqwest::Client,
}

impl ApiClient {
    pub async fn discover() -> Result<Self> {
        Self::new(crate::commands::remote_host::discover().await?)
    }

    pub(crate) fn new(server: crate::commands::remote_host::ServerDescriptor) -> Result<Self> {
        if let Some(refusal) =
            crate::commands::up::cli::version_mismatch(env!("CARGO_PKG_VERSION"), &server.version)
        {
            return Err(anyhow!("{refusal}"));
        }
        Ok(Self {
            server,
            http: crate::net::loopback_client().build()?,
        })
    }

    pub fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        self.http
            .request(
                method,
                format!("http://127.0.0.1:{}/api/v2/{path}", self.server.port),
            )
            .bearer_auth(&self.server.token)
            .header(
                crate::commands::up::cli::VERSION_HEADER,
                env!("CARGO_PKG_VERSION"),
            )
    }

    async fn send_waiting(
        &self,
        repeatable: bool,
        deadline: Option<Instant>,
        request: impl Fn(&Self) -> reqwest::RequestBuilder,
    ) -> Result<reqwest::Response> {
        let started = Instant::now();
        let restart = started + RELAUNCH_WAIT;
        let deadline = deadline.map_or(restart, |deadline| deadline.min(restart));
        let mut backoff = Duration::from_millis(250);
        let mut client = self.clone();
        loop {
            let response = request(&client).send().await;
            let retry = match &response {
                Ok(response) => response.status() == reqwest::StatusCode::SERVICE_UNAVAILABLE,
                Err(error) => error.is_connect() || repeatable && error.is_request(),
            };
            if !retry {
                return Ok(response?);
            }
            if Instant::now() + backoff > deadline {
                let port = client.server.port;
                let seconds = started.elapsed().as_secs();
                return Err(match response {
                    Ok(response) => anyhow!(
                        "The OpenResearch server on port {port} still answered {} after {seconds} seconds. Ask the user to check that OpenResearch is running.",
                        response.status()
                    ),
                    Err(error) => anyhow!(
                        "Could not reach the OpenResearch server on port {port} for {seconds} seconds ({error}). Ask the user to check that OpenResearch is running."
                    ),
                });
            }
            drop(response);
            tokio::time::sleep(backoff).await;
            backoff = (backoff * 2).min(Duration::from_secs(5));
            client = Self::discover().await?;
        }
    }

    pub async fn json(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<serde_json::Value> {
        let response = self
            .send_waiting(method == reqwest::Method::GET, None, |client| {
                let mut request = client.request(method.clone(), path);
                if let Some(body) = body {
                    request = request.json(body);
                }
                request
            })
            .await?;
        if !response.status().is_success() {
            return Err(anyhow!("{}", response.text().await?));
        }
        Ok(response.json().await?)
    }

    pub(crate) async fn ask(&self, ask: &impl serde::Serialize) -> Result<serde_json::Value> {
        let response = self
            .send_waiting(false, None, |client| {
                client.request(reqwest::Method::POST, "cli").json(ask)
            })
            .await?;
        let status = response.status();
        let text = response.text().await?;
        let Ok(reply) = serde_json::from_str::<serde_json::Value>(&text) else {
            return Err(anyhow!(
                "{}",
                if text.trim().is_empty() {
                    format!("OpenResearch answered {status}.")
                } else {
                    text
                }
            ));
        };
        crate::commands::up::cli::print(
            reply["out"].as_str().unwrap_or_default(),
            reply["err"].as_str().unwrap_or_default(),
        );
        match reply["error"].as_str() {
            Some(error) => Err(anyhow!("{error}")),
            None if status.is_success() => Ok(reply["data"].clone()),
            None => Err(anyhow!("OpenResearch answered {status}.")),
        }
    }

    pub async fn connect(
        &self,
        mut body: serde_json::Value,
        prompt: crate::engine::transport::Prompt,
    ) -> Result<serde_json::Value> {
        use axum::response::IntoResponse as _;
        use sha2::{Digest as _, Sha256};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let token = format!("{}{}", uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
        body["prompt"] = serde_json::json!({"port":listener.local_addr()?.port(), "token":token});
        let auth = crate::commands::remote_host::RemoteAuth::new(&token);
        let app = axum::Router::new().route(
            "/prompt",
            axum::routing::post(
                move |headers: axum::http::HeaderMap, axum::Json(question): axum::Json<String>| {
                    let auth = auth.clone();
                    let prompt = prompt.clone();
                    async move {
                        let authorized = headers
                            .get("authorization")
                            .and_then(|value| value.to_str().ok())
                            .and_then(|value| value.strip_prefix("Bearer "))
                            .is_some_and(|token| {
                                auth.matches_callback(&Sha256::digest(token.as_bytes()))
                            });
                        if !authorized {
                            return axum::http::StatusCode::UNAUTHORIZED.into_response();
                        }
                        match prompt(question).await {
                            Ok(answer) => axum::Json(answer).into_response(),
                            Err(error) => (axum::http::StatusCode::BAD_REQUEST, error.to_string())
                                .into_response(),
                        }
                    }
                },
            ),
        );
        let mut server = tokio::task::JoinSet::new();
        server.spawn(async move { axum::serve(listener, app).await });
        self.json(reqwest::Method::POST, "compute/connect", Some(&body))
            .await
    }

    pub async fn launch(&self, mut args: ExpRunArgs) -> Result<()> {
        args.chat_session_id = args.launching_chat_session();
        let in_chat = args.chat_session_id.is_some();
        args.agent_origin = crate::agent_origin();
        args.caller_config_dir = Some(crate::commands::up::absolute_config_dir());
        args.caller_python_overrides = crate::jobs::caller_python_overrides();
        args.caller_compute_settings = Some(
            crate::commands::up::launch_settings(&args)
                .await?
                .filter(|(_, set)| *set)
                .map(|(settings, _)| settings)
                .unwrap_or_default(),
        );
        args.invocation_context = args
            .invocation_context
            .take()
            .or_else(|| std::env::var("ORX_INVOCATION_CONTEXT").ok());
        if args.invocation_context.is_none() && in_chat {
            args.codex_thread_id = std::env::var("CODEX_THREAD_ID").ok();
        }
        let launched = self
            .json(
                reqwest::Method::POST,
                "runs",
                Some(&serde_json::to_value(args)?),
            )
            .await?;
        for warning in launched["warnings"].as_array().into_iter().flatten() {
            eprintln!("{}", warning.as_str().unwrap_or_default());
        }
        let demo = launched["demoRunLabel"].as_str().map(str::to_owned);
        let backend = launched["backend"].as_str().unwrap_or("local").to_owned();
        let run: Run = serde_json::from_value(launched)?;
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
        if backend != "openresearch" {
            crate::telemetry::capture_experiment_started("run", true, Some(&backend));
            if let Some(label) = demo {
                crate::telemetry::capture_demo_experiment_started("run", &label);
                crate::telemetry::capture_first_action("demo", "run_experiment");
            }
        }
        Ok(())
    }

    pub async fn revise(&self, experiment: &str, run: &str) -> Result<()> {
        let request = serde_json::json!({
            "experimentId": experiment,
            "chatSessionId": crate::local::chat::launching_chat_session(),
        });
        let path = format!("runs/{}/revise", urlencoding::encode(run));
        self.json(reqwest::Method::POST, &path, Some(&request))
            .await?;
        println!(
            "\u{2713} Run {run} shows as Revising until experiment {experiment}'s next run starts or this turn ends."
        );
        Ok(())
    }

    pub async fn flag(
        &self,
        run: &str,
        flag: &str,
        choice: &str,
        reason: Option<&str>,
    ) -> Result<()> {
        let request = serde_json::json!({
            "flagId": flag,
            "choice": choice,
            "reason": reason,
            "chatSessionId": crate::local::chat::launching_chat_session(),
            "requestId": uuid::Uuid::new_v4().to_string(),
        });
        let path = format!("runs/{}/flag", urlencoding::encode(run));
        let accepted = self
            .json(reqwest::Method::POST, &path, Some(&request))
            .await?;
        let state = accepted["flag"]["state"].as_str().ok_or_else(|| {
            anyhow!("orx up did not return a state for flag {flag} on run {run}.")
        })?;
        println!("✓ Flag {flag} on run {run}: {state}.");
        Ok(())
    }

    pub async fn abandon(&self, run: &str) -> Result<()> {
        let path = format!("runs/{}/abandon", urlencoding::encode(run));
        self.json(reqwest::Method::POST, &path, None).await?;
        println!("Run {run} abandoned; its cancel stays pending until the job is confirmed gone.");
        Ok(())
    }

    pub async fn cancel(
        &self,
        experiment: Option<&str>,
        selected: Option<&str>,
        reason: Option<&str>,
    ) -> Result<()> {
        let path = match (experiment, selected) {
            (_, Some(run)) => format!("runs/{}", urlencoding::encode(run)),
            (Some(experiment), None) => {
                format!("runs?experiment={}", urlencoding::encode(experiment))
            }
            (None, None) => return Err(anyhow!("Pass an experiment id or --run <id>.")),
        };
        let response = self.json(reqwest::Method::GET, &path, None).await?;
        let rows = if selected.is_some() {
            if experiment
                .is_some_and(|experiment| response["experimentId"].as_str() != Some(experiment))
            {
                return Err(anyhow!("Run does not belong to this experiment."));
            }
            vec![response]
        } else {
            response["runs"]
                .as_array()
                .ok_or_else(|| anyhow!("Server returned no runs"))?
                .clone()
        };
        let in_flight: Vec<_> = rows
            .iter()
            .filter(|run| {
                !crate::engine::Phase::parse(run["status"].as_str().unwrap_or_default())
                    .is_some_and(crate::engine::Phase::is_terminal)
            })
            .map(|run| {
                run["id"]
                    .as_str()
                    .ok_or_else(|| anyhow!("Server returned no run id"))
            })
            .collect::<Result<_>>()?;
        if in_flight.is_empty() {
            return Err(match selected {
                Some(id) => anyhow!("Run {id} has already finished."),
                None => anyhow!("No run in flight for this experiment."),
            });
        }
        println!("Cancelling runs:");
        for id in &in_flight {
            println!("  {id}");
        }
        for id in in_flight {
            let request = serde_json::json!({
                "chatSessionId": crate::local::chat::launching_chat_session(),
                "reason": reason,
            });
            let run: Run = serde_json::from_value(
                self.json(
                    reqwest::Method::POST,
                    &format!("runs/{}/cancel", urlencoding::encode(id)),
                    Some(&request),
                )
                .await?,
            )?;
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

    pub async fn wait(
        &self,
        filter: crate::commands::up::api_v2::Filter,
        deadline: Instant,
    ) -> Result<()> {
        let waiting_on = std::cell::RefCell::new(format!(
            "the OpenResearch server at 127.0.0.1:{} to answer. Ask the user to check that OpenResearch is running",
            self.server.port
        ));
        tokio::time::timeout_at(deadline.into(), self.follow(&filter, deadline, &waiting_on))
            .await
            .unwrap_or_else(|_| Err(anyhow!("Timed out waiting for {}.", waiting_on.borrow())))
    }

    async fn follow(
        &self,
        filter: &crate::commands::up::api_v2::Filter,
        deadline: Instant,
        waiting_on: &std::cell::RefCell<String>,
    ) -> Result<()> {
        use futures::StreamExt;
        let mut client = self.clone();
        let mut original_in_flight: Option<std::collections::HashSet<String>> = None;
        let mut last_status = None;
        loop {
            let mut events = client.events(filter, Some(deadline)).await?;
            *waiting_on.borrow_mut() = "a run state change".into();
            loop {
                let Some(event) = events.next().await else {
                    break;
                };
                let mut value = match event {
                    Ok(value) => value,
                    Err(error)
                        if error.chain().any(|cause| {
                            cause.is::<std::io::Error>() || cause.is::<reqwest::Error>()
                        }) =>
                    {
                        break
                    }
                    Err(error) => return Err(error),
                };
                if let Some(rows) = value["snapshot"].as_array() {
                    let first = original_in_flight.is_none();
                    let original = original_in_flight.get_or_insert_with(|| {
                        rows.iter()
                            .filter(|run| {
                                !crate::engine::Phase::parse(
                                    run["status"].as_str().unwrap_or_default(),
                                )
                                .is_some_and(crate::engine::Phase::is_terminal)
                            })
                            .filter_map(|run| run["id"].as_str().map(str::to_owned))
                            .collect()
                    });
                    if filter.project.is_some() {
                        if first {
                            project_wait_progress(rows.len(), original.len());
                        }
                        if let Some(run) = rows.iter().find(|run| {
                            run["id"].as_str().is_some_and(|id| original.contains(id))
                                && crate::engine::Phase::parse(
                                    run["status"].as_str().unwrap_or_default(),
                                )
                                .is_some_and(crate::engine::Phase::is_terminal)
                        }) {
                            value = run.clone();
                        } else if first && original.is_empty() {
                            println!("drained: no runs in flight");
                            return Ok(());
                        } else {
                            continue;
                        }
                    } else if let Some(run) = rows.first() {
                        value = run.clone();
                    } else {
                        experiment_wait_progress(None, &mut last_status);
                        continue;
                    }
                }
                if value["drained"] == true {
                    println!("drained: no runs in flight");
                    return Ok(());
                }
                let run: Run = serde_json::from_value(value)?;
                if crate::engine::Phase::parse(&run.status)
                    .is_some_and(crate::engine::Phase::is_terminal)
                {
                    println!("{} {}", run.id, run.display_status());
                    if let Some(detail) = run.contact_detail() {
                        eprintln!("{detail}");
                    }
                    if let Some(detail) = run.failure_detail() {
                        eprintln!("{detail}");
                    }
                    return Ok(());
                }
                if filter.project.is_none() {
                    experiment_wait_progress(
                        Some((&run.id, &run.display_status())),
                        &mut last_status,
                    );
                }
            }
            drop(events);
            *waiting_on.borrow_mut() = "the OpenResearch server to start".into();
            client = Self::discover().await?;
        }
    }

    pub async fn events(
        &self,
        filter: &crate::commands::up::api_v2::Filter,
        deadline: Option<Instant>,
    ) -> Result<impl futures::Stream<Item = Result<serde_json::Value>>> {
        use futures::{StreamExt, TryStreamExt};
        let response = self
            .send_waiting(true, deadline, |client| {
                client.request(reqwest::Method::GET, "events").query(filter)
            })
            .await?;
        if !response.status().is_success() {
            return Err(anyhow!("{}", response.text().await?));
        }
        let stream = response.bytes_stream().map_err(std::io::Error::other);
        let reader = tokio_util::io::StreamReader::new(stream);
        let lines = tokio::io::AsyncBufReadExt::lines(tokio::io::BufReader::new(reader));
        Ok(futures::stream::try_unfold(
            (lines, String::new(), String::new()),
            |(mut lines, mut data, mut kind)| async move {
                while let Some(line) = lines.next_line().await? {
                    if line.is_empty() {
                        if data.is_empty() {
                            kind.clear();
                            continue;
                        }
                        if kind == "error" {
                            return Err(anyhow!("{data}"));
                        }
                        if !matches!(kind.as_str(), "run" | "snapshot") {
                            data.clear();
                            kind.clear();
                            continue;
                        }
                        let value: serde_json::Value = serde_json::from_str(&data)?;
                        return Ok(Some((value, (lines, String::new(), String::new()))));
                    }
                    if let Some(value) = line.strip_prefix("data:") {
                        if !data.is_empty() {
                            data.push('\n');
                        }
                        data.push_str(value.strip_prefix(' ').unwrap_or(value));
                    } else if let Some(value) = line.strip_prefix("event:") {
                        kind = value.trim().into();
                    }
                    if data.len() > 2 * 1024 * 1024 {
                        return Err(anyhow!("Server event exceeds 2 MiB"));
                    }
                }
                Ok(None)
            },
        )
        .boxed())
    }

    pub async fn logs(&self, id: &str, follow: bool) -> Result<()> {
        let result = self.logs_to(id, follow, &mut std::io::stdout()).await;
        if let Err(error) = &result {
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == std::io::ErrorKind::BrokenPipe)
            {
                crate::output::stdout_closed();
            }
        }
        result
    }

    pub(crate) async fn logs_to(
        &self,
        id: &str,
        follow: bool,
        output: &mut (impl std::io::Write + Send),
    ) -> Result<()> {
        use futures::StreamExt;
        let filter = crate::commands::up::api_v2::Filter {
            run: Some(id.into()),
            follow: true,
            ..Default::default()
        };
        let mut client = self.clone();
        let mut events = if follow {
            Some(client.events(&filter, None).await?)
        } else {
            None
        };
        let mut cursor = 0;
        let mut identity: Option<crate::engine::FileIdent> = None;
        let mut finished = !follow;
        let mut backoff = Duration::from_millis(250);
        'follow: loop {
            let mut reset = false;
            loop {
                let mut request = client
                    .request(
                        reqwest::Method::GET,
                        &format!("runs/{}/log", urlencoding::encode(id)),
                    )
                    .timeout(Duration::from_secs(35))
                    .query(&[
                        ("start", cursor),
                        ("end", cursor + orx_host_proto::MAX_PAGE_LEN),
                    ]);
                if let Some(ident) = &identity {
                    request = request.query(&[("ident", String::from(ident.clone()))]);
                }
                let response = match request.send().await {
                    Ok(response) => response,
                    Err(error)
                        if follow
                            && (error.is_connect() || error.is_request() || error.is_body()) =>
                    {
                        client = Self::discover().await?;
                        events = Some(client.events(&filter, None).await?);
                        continue 'follow;
                    }
                    Err(error) => return Err(error.into()),
                };
                if follow && response.status() == reqwest::StatusCode::SERVICE_UNAVAILABLE {
                    drop(response);
                    tokio::time::sleep(backoff).await;
                    backoff = (backoff * 2).min(Duration::from_secs(5));
                    continue;
                }
                if !response.status().is_success() {
                    return Err(anyhow!("{}", response.text().await?));
                }
                let bytes = match response.bytes().await {
                    Ok(bytes) => bytes,
                    Err(error) if follow && error.is_body() => {
                        client = Self::discover().await?;
                        events = Some(client.events(&filter, None).await?);
                        continue 'follow;
                    }
                    Err(error) => return Err(error.into()),
                };
                backoff = Duration::from_millis(250);
                let page: crate::engine::LogPage = serde_json::from_slice(&bytes)?;
                match page {
                    crate::engine::LogPage::Data {
                        len: _,
                        ident,
                        start,
                        bytes,
                        eof,
                    } => {
                        if start != cursor
                            || identity.as_ref().is_some_and(|expected| *expected != ident)
                        {
                            return Err(anyhow!(
                                "Server returned an unexpected log generation or offset"
                            ));
                        }
                        identity = Some(ident);
                        output.write_all(&bytes)?;
                        cursor += bytes.len() as u64;
                        if eof || bytes.is_empty() {
                            break;
                        }
                    }
                    crate::engine::LogPage::Reset { info } => {
                        if reset {
                            return Err(anyhow!("Log keeps changing; try again"));
                        }
                        reset = true;
                        if cursor != 0 || identity.is_some() {
                            writeln!(output, "\n[log replaced; starting new generation]")?;
                        }
                        cursor = 0;
                        identity = info.as_ref().map(|info| info.ident.clone());
                        if info.is_none() {
                            break;
                        }
                    }
                }
            }
            output.flush()?;
            if finished {
                return Ok(());
            }
            let event = events
                .as_mut()
                .expect("following has an event stream")
                .next()
                .await;
            match event {
                Some(Ok(event)) => {
                    finished =
                        crate::engine::Phase::parse(event["status"].as_str().unwrap_or_default())
                            .is_some_and(crate::engine::Phase::is_terminal)
                }
                Some(Err(error))
                    if !error.chain().any(|cause| {
                        cause.is::<std::io::Error>() || cause.is::<reqwest::Error>()
                    }) =>
                {
                    return Err(error)
                }
                _ => {
                    client = Self::discover().await?;
                    events = Some(client.events(&filter, None).await?);
                }
            }
        }
    }
}
