use std::time::{Duration, Instant};

use crate::commands::remote_host::RELAUNCH_WAIT;
use crate::commands::up::command::Command;
use crate::engine::run::Run;
use reqwest::Method;
use system::error::{anyhow, Result};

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
    caller: crate::commands::up::caller::Caller,
    server: crate::commands::remote_host::ServerDescriptor,
    http: reqwest::Client,
}

pub(crate) async fn api<T: serde::de::DeserializeOwned>(
    method: reqwest::Method,
    path: &str,
    body: Option<&serde_json::Value>,
) -> Result<T> {
    ApiClient::discover().await?.call(method, path, body).await
}

pub(crate) async fn invoke<C: Command>(path: &C::Path, input: &C::Input) -> Result<C::Output>
where
    C::Path: serde::Serialize,
    C::Input: serde::Serialize,
    C::Output: serde::de::DeserializeOwned,
{
    ApiClient::discover().await?.invoke::<C>(path, input).await
}

pub(crate) async fn relay<C: Command>(path: &C::Path, input: &C::Input) -> Result<serde_json::Value>
where
    C::Path: serde::Serialize,
    C::Input: serde::Serialize,
{
    ApiClient::discover().await?.relay::<C>(path, input).await
}

fn text(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(text) => urlencoding::encode(text).into_owned(),
        other => other.to_string(),
    }
}

pub(crate) async fn connect(
    mut body: crate::commands::up::api_v2::ComputeArgs,
    prompt: remote::transport::Prompt,
) -> Result<serde_json::Value> {
    use axum::response::IntoResponse as _;
    use sha2::{Digest as _, Sha256};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let token = format!("{}{}", uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
    body.prompt = Some(crate::commands::up::api_v2::PromptEndpoint {
        port: listener.local_addr()?.port(),
        token: token.clone(),
    });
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
                        Err(error) => {
                            (axum::http::StatusCode::BAD_REQUEST, error.to_string()).into_response()
                        }
                    }
                }
            },
        ),
    );
    let mut server = tokio::task::JoinSet::new();
    server.spawn(async move { axum::serve(listener, app).await });
    invoke::<crate::commands::up::api_v2::Compute>(
        &crate::commands::up::api_v2::ComputeActionPath {
            action: "connect".to_owned(),
        },
        &body,
    )
    .await
    .map(|check| check.0)
}

pub(crate) async fn refused(response: reqwest::Response) -> system::error::Error {
    let status = response.status();
    let path = response.url().path().to_owned();
    let text = match response.text().await {
        Ok(text) => text,
        Err(error) => return anyhow!("OpenResearch answered {status} to {path}: {error}"),
    };
    let body = serde_json::from_str::<serde_json::Value>(&text).ok();
    match body.as_ref().and_then(|body| body["error"].as_str()) {
        Some(error) => anyhow!("{error}"),
        None => anyhow!("OpenResearch answered {status} to {path}: {}", text.trim()),
    }
}

impl ApiClient {
    pub async fn discover() -> Result<Self> {
        Self::checked(
            crate::commands::remote_host::discover().await?,
            None,
            crate::commands::up::caller::Caller::here(),
        )
    }

    async fn rediscover(&self) -> Result<Self> {
        let server = crate::commands::remote_host::discover().await?;
        Self::checked(server, Some(&self.server.version), self.caller.clone())
    }

    fn checked(
        server: crate::commands::remote_host::ServerDescriptor,
        previous: Option<&str>,
        caller: crate::commands::up::caller::Caller,
    ) -> Result<Self> {
        if let Some(refusal) = crate::commands::up::caller::version_mismatch(
            env!("CARGO_PKG_VERSION"),
            &server.version,
        ) {
            return Err(match previous {
                Some(previous) if previous != server.version => anyhow!(
                    "OpenResearch updated to {} while this command waited; run it again.",
                    server.version
                ),
                _ => anyhow!("{refusal}"),
            });
        }
        Ok(Self {
            caller,
            server,
            http: system::net::loopback_client().build()?,
        })
    }

    pub fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        self.caller.send(
            self.http
                .request(
                    method,
                    format!("http://127.0.0.1:{}/api/{path}", self.server.port),
                )
                .bearer_auth(&self.server.token)
                .header(
                    crate::commands::up::caller::VERSION_HEADER,
                    env!("CARGO_PKG_VERSION"),
                ),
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
            let failure = match request(&client).send().await {
                Ok(response) if response.status() == reqwest::StatusCode::SERVICE_UNAVAILABLE => {
                    let text = response.text().await.unwrap_or_default();
                    let said = serde_json::from_str::<serde_json::Value>(&text)
                        .ok()
                        .and_then(|body| body["error"].as_str().map(str::to_owned));
                    match said {
                        Some(error) if !repeatable => return Err(anyhow!("{error}")),
                        Some(error) => format!("still answered: {error}"),
                        None => "still answered 503 Service Unavailable".to_owned(),
                    }
                }
                Ok(response) => return Ok(response),
                Err(error) if error.is_connect() || repeatable && error.is_request() => {
                    format!("could not be reached ({error})")
                }
                Err(error) => return Err(error.into()),
            };
            if Instant::now() + backoff > deadline {
                return Err(anyhow!(
                    "The OpenResearch server on port {} {failure} after {} seconds. Ask the user to check that OpenResearch is running.",
                    client.server.port,
                    started.elapsed().as_secs()
                ));
            }
            tokio::time::sleep(backoff).await;
            backoff = (backoff * 2).min(Duration::from_secs(5));
            client = client.rediscover().await?;
        }
    }

    pub(crate) async fn call<T: serde::de::DeserializeOwned>(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<T> {
        let repeatable = method == Method::GET;
        let response = self
            .send_waiting(repeatable, None, |client| {
                let mut request = client.request(method.clone(), path);
                if let Some(body) = body {
                    request = request.json(body);
                }
                request
            })
            .await?;
        if !response.status().is_success() {
            return Err(refused(response).await);
        }
        let path = response.url().path().to_owned();
        let text = response.text().await?;
        let json = if text.trim().is_empty() {
            "null"
        } else {
            &text
        };
        serde_json::from_str(json).map_err(|error| {
            anyhow!(
                "OpenResearch answered {path} with something this orx can't read ({error}): {text}"
            )
        })
    }

    pub(crate) async fn invoke<C: Command>(
        &self,
        path: &C::Path,
        input: &C::Input,
    ) -> Result<C::Output>
    where
        C::Path: serde::Serialize,
        C::Input: serde::Serialize,
        C::Output: serde::de::DeserializeOwned,
    {
        let (method, url, body) = Self::route::<C>(path, input)?;
        self.call(method, &url, body.as_ref()).await
    }

    pub(crate) async fn relay<C: Command>(
        &self,
        path: &C::Path,
        input: &C::Input,
    ) -> Result<serde_json::Value>
    where
        C::Path: serde::Serialize,
        C::Input: serde::Serialize,
    {
        let (method, url, body) = Self::route::<C>(path, input)?;
        self.call(method, &url, body.as_ref()).await
    }

    fn route<C: Command>(
        path: &C::Path,
        input: &C::Input,
    ) -> Result<(Method, String, Option<serde_json::Value>)>
    where
        C::Path: serde::Serialize,
        C::Input: serde::Serialize,
    {
        let method = C::METHOD.ok_or_else(|| anyhow!("{} has no route", C::NAME))?;
        let params = serde_json::to_value(path)?;
        let mut url = C::PATH
            .trim_start_matches("/api/")
            .split('/')
            .map(|segment| {
                match segment
                    .strip_prefix('{')
                    .and_then(|name| name.strip_suffix('}'))
                {
                    Some(name) => text(&params[name]),
                    None => segment.to_owned(),
                }
            })
            .collect::<Vec<_>>()
            .join("/");
        let input = serde_json::to_value(input)?;
        let body = if C::QUERY || method == Method::GET || method == Method::DELETE {
            let query = input
                .as_object()
                .into_iter()
                .flatten()
                .filter(|(_, value)| !value.is_null())
                .map(|(name, value)| format!("{name}={}", text(value)))
                .collect::<Vec<_>>()
                .join("&");
            if !query.is_empty() {
                url = format!("{url}?{query}");
            }
            None
        } else {
            Some(input).filter(|input| !input.is_null())
        };
        Ok((method, url, body))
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
                                !store::is_terminal_status(
                                    run["status"].as_str().unwrap_or_default(),
                                )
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
                                && store::is_terminal_status(
                                    run["status"].as_str().unwrap_or_default(),
                                )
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
                if store::is_terminal_status(run.status.as_str()) {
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
            client = client.rediscover().await?;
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
                client
                    .request(reqwest::Method::GET, "run-events")
                    .query(filter)
            })
            .await?;
        if !response.status().is_success() {
            return Err(refused(response).await);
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

    pub async fn logs(&self, id: &str) -> Result<()> {
        self.follow_log(id).await.inspect_err(|error| {
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == std::io::ErrorKind::BrokenPipe)
            {
                system::output::stdout_closed();
            }
        })
    }

    async fn follow_log(&self, id: &str) -> Result<()> {
        use futures::StreamExt;
        use std::io::Write;
        let output = &mut std::io::stdout();
        let filter = crate::commands::up::api_v2::Filter {
            run: Some(id.into()),
            follow: true,
            ..Default::default()
        };
        let mut client = self.clone();
        let mut events = client.events(&filter, None).await?;
        let mut cursor = 0;
        let mut identity: Option<compute::api::FileIdent> = None;
        let mut finished = false;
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
                    Err(error) if error.is_connect() || error.is_request() || error.is_body() => {
                        client = client.rediscover().await?;
                        events = client.events(&filter, None).await?;
                        continue 'follow;
                    }
                    Err(error) => return Err(error.into()),
                };
                if response.status() == reqwest::StatusCode::SERVICE_UNAVAILABLE {
                    drop(response);
                    tokio::time::sleep(backoff).await;
                    backoff = (backoff * 2).min(Duration::from_secs(5));
                    continue;
                }
                if !response.status().is_success() {
                    return Err(refused(response).await);
                }
                let bytes = match response.bytes().await {
                    Ok(bytes) => bytes,
                    Err(error) if error.is_body() => {
                        client = client.rediscover().await?;
                        events = client.events(&filter, None).await?;
                        continue 'follow;
                    }
                    Err(error) => return Err(error.into()),
                };
                backoff = Duration::from_millis(250);
                let page: compute::api::LogPage = serde_json::from_slice(&bytes)?;
                match page {
                    compute::api::LogPage::Data {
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
                    compute::api::LogPage::Reset { info } => {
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
            match events.next().await {
                Some(Ok(event)) => {
                    finished =
                        store::is_terminal_status(event["status"].as_str().unwrap_or_default())
                }
                Some(Err(error))
                    if !error.chain().any(|cause| {
                        cause.is::<std::io::Error>() || cause.is::<reqwest::Error>()
                    }) =>
                {
                    return Err(error)
                }
                _ => {
                    client = client.rediscover().await?;
                    events = client.events(&filter, None).await?;
                }
            }
        }
    }
}
