use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot, watch};

use super::super::process::DatabaseLease;
use crate::process::native::local_models;
use crate::process::{prepare_database, start_server, AgentEndpoint, ResolvedBinary, ServerChild};
use agents_shared::agent_home::AgentHome;
use system::error::{anyhow, Result};

const ATTEMPT_LIMIT: usize = 8;
const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(600);

struct Server {
    child: ServerChild,
    endpoint: AgentEndpoint,
    database: DatabaseLease,
}

impl Server {
    async fn start(binary: &ResolvedBinary, provider: Option<(&str, &str)>) -> Result<Self> {
        let db = super::super::process::prepare_opencode(AgentHome::Isolated)?;
        let lease = prepare_database(binary, &db).await?;
        let directory = db
            .parent()
            .ok_or_else(|| anyhow!("OpenCode database has no directory"))?
            .to_owned();
        let mut cmd = system::process::tokio_command(&binary.path);
        if let Some((base, key)) = provider {
            local_models::prepare_provider_probe(&mut cmd, base, key)?;
        } else {
            local_models::prepare_env(&mut cmd, None)?;
        }
        cmd.env("OPENCODE_DB", lease.path())
            .env("OPENCODE_CONFIG_PROJECT_DISABLE", "1")
            .current_dir(&directory);
        let (child, endpoint) = start_server(binary, cmd).await?;
        Ok(Self {
            child,
            endpoint,
            database: lease,
        })
    }

    fn request(&self, method: Method, segments: &[&str]) -> reqwest::RequestBuilder {
        let mut url = reqwest::Url::parse(&self.endpoint.base_url).expect("OpenCode server URL");
        url.path_segments_mut()
            .expect("OpenCode HTTP URL")
            .extend(segments);
        self.endpoint
            .client
            .request(method, url)
            .query(&[(
                "location[directory]",
                self.database
                    .path()
                    .parent()
                    .expect("OpenCode database directory")
                    .to_string_lossy(),
            )])
            .timeout(Duration::from_secs(10))
    }

    async fn get(&self, segments: &[&str]) -> Result<Value> {
        Ok(self
            .request(Method::GET, segments)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?)
    }

    async fn stop(&mut self) {
        if let Err(error) = self.child.kill().await {
            eprintln!("orx up: failed to stop the OpenCode sign-in server: {error}");
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        system::process::kill_shell_group(self.child.id());
    }
}

async fn catalog(server: &Server, resource: &str) -> Result<Value> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        if !server.endpoint.plugins_active(deadline).await? {
            if tokio::time::Instant::now() >= deadline {
                return Err(anyhow!(
                    "OpenCode's plugins didn't start within 30 seconds, so its sign-ins are incomplete. Re-check OpenCode."
                ));
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
            continue;
        }
        let response = server
            .request(Method::GET, &["api", resource])
            .send()
            .await?;
        if response.status() == reqwest::StatusCode::SERVICE_UNAVAILABLE
            && tokio::time::Instant::now() < deadline
        {
            tokio::time::sleep(Duration::from_millis(200)).await;
            continue;
        }
        let value: Value = response.error_for_status()?.json().await?;
        if value["data"]
            .as_array()
            .is_some_and(std::vec::Vec::is_empty)
            && tokio::time::Instant::now() < deadline
        {
            tokio::time::sleep(Duration::from_millis(200)).await;
            continue;
        }
        if !value["data"].is_array() {
            return Err(anyhow!(
                "OpenCode returned an incomplete {resource} list. Re-check OpenCode."
            ));
        }
        return Ok(value);
    }
}

pub async fn add_provider(
    binary: Option<&ResolvedBinary>,
    req: local_models::AddProvider,
) -> Result<String> {
    if !local_models::is_provider_id(&req.provider) {
        return Err(anyhow!("{} is not an OpenCode provider id.", req.provider));
    }
    agents_shared::accounts::profiles::validate_key(&req.api_key)?;
    agents_shared::accounts::profiles::validate_identity(&req.name, req.icon.as_ref())?;
    let mut models = None;
    loop {
        {
            let _lock = local_models::WRITE_LOCK
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut records = local_models::providers()?;
            let duplicate = records.contains_key(&req.provider);
            if !duplicate || models.is_some() {
                let id = if duplicate {
                    local_models::alias_id(&req.provider, &records)
                } else {
                    req.provider.clone()
                };
                records.insert(
                    id.clone(),
                    local_models::Provider {
                        credential: local_models::ProviderCredential::Key {
                            key: req.api_key,
                            canonical: duplicate.then_some(req.provider),
                            models: if duplicate { models } else { None },
                        },
                        name: req.name.trim().to_owned(),
                        icon: req.icon,
                    },
                );
                local_models::save_providers(&records)?;
                return Ok(id);
            }
        }
        let binary = binary
            .ok_or_else(|| anyhow!("Install OpenCode to add another key for this provider."))?;
        models = Some(provider_models(binary, &req.provider, &req.api_key).await?);
    }
}

pub async fn refresh_alias_models(binary: &ResolvedBinary) -> Result<()> {
    for (id, record) in local_models::providers()? {
        let local_models::ProviderCredential::Key {
            ref key,
            canonical: Some(ref base),
            ..
        } = record.credential
        else {
            continue;
        };
        let refreshed = provider_models(binary, base, key).await?;
        let _lock = local_models::WRITE_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut records = local_models::providers()?;
        if let Some(local_models::Provider {
            credential:
                local_models::ProviderCredential::Key {
                    key: current_key,
                    canonical,
                    models,
                },
            ..
        }) = records.get_mut(&id)
        {
            if current_key == key && canonical.as_deref() == Some(base.as_str()) {
                *models = Some(refreshed);
                local_models::save_providers(&records)?;
            }
        }
    }
    Ok(())
}

pub async fn provider_models(
    binary: &ResolvedBinary,
    base: &str,
    key: &str,
) -> Result<Vec<String>> {
    let mut server = Server::start(binary, Some((base, key))).await?;
    let result = catalog(&server, "model").await;
    server.stop().await;
    let models: Vec<String> = result?["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|model| model["providerID"] == base)
        .filter_map(|model| model["id"].as_str().map(str::to_owned))
        .collect();
    if models.is_empty() {
        return Err(anyhow!(
            "OpenCode listed no models for this provider. Check the key and re-check OpenCode."
        ));
    }
    Ok(models)
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum MethodKind {
    Oauth,
    Key,
}

pub enum FormField {}

impl schemars::JsonSchema for FormField {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "OpenCodeFormField".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let answer = schemars::json_schema!({ "type": ["string", "number", "boolean"] });
        schemars::json_schema!({
            "type": "object",
            "properties": {
                "key": { "type": "string" },
                "type": { "type": "string" },
                "title": { "type": "string" },
                "description": { "type": "string" },
                "placeholder": { "type": "string" },
                "required": { "type": "boolean" },
                "hidden": { "type": "boolean" },
                "default": answer,
                "options": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "value": { "type": "string" },
                            "label": { "type": "string" },
                            "description": { "type": "string" },
                        },
                        "required": ["value", "label"],
                    },
                },
                "when": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "key": { "type": "string" },
                            "op": { "enum": ["eq", "neq"] },
                            "value": answer,
                        },
                        "required": ["key", "op", "value"],
                    },
                },
            },
            "required": ["key", "type"],
        })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct IntegrationMethod {
    #[serde(rename = "type")]
    kind: MethodKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<String>")]
    id: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<String>")]
    label: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<Vec<FormField>>")]
    form: Option<Value>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Integration {
    #[schemars(with = "String")]
    id: Value,
    #[schemars(with = "String")]
    name: Value,
    methods: Vec<IntegrationMethod>,
    connected: bool,
}

pub async fn integrations(binary: &ResolvedBinary) -> Result<Vec<Integration>> {
    let mut server = Server::start(binary, None).await?;
    let result = catalog(&server, "integration").await;
    server.stop().await;
    Ok(result?["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|integration| {
            let methods: Vec<IntegrationMethod> = integration["methods"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|method| {
                    let kind = match method["type"].as_str() {
                        Some("oauth") => MethodKind::Oauth,
                        Some("key") => MethodKind::Key,
                        _ => return None,
                    };
                    let oauth = matches!(kind, MethodKind::Oauth);
                    Some(IntegrationMethod {
                        kind,
                        id: oauth.then(|| method["id"].clone()),
                        label: method.get("label").cloned(),
                        form: (oauth && method["form"].is_array()).then(|| method["form"].clone()),
                    })
                })
                .collect();
            if methods.is_empty() {
                return None;
            }
            Some(Integration {
                id: integration["id"].clone(),
                name: integration["name"].clone(),
                methods,
                connected: integration["connections"]
                    .as_array()
                    .is_some_and(|items| items.iter().any(|item| item["type"] != "env")),
            })
        })
        .collect())
}

pub async fn sign_out(binary: &ResolvedBinary, integration: &str) -> Result<()> {
    let mut server = Server::start(binary, None).await?;
    let result = disconnect(&server, integration).await;
    server.stop().await;
    result
}

async fn disconnect(server: &Server, integration: &str) -> Result<()> {
    let catalog = catalog(server, "integration").await?;
    let info = catalog["data"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|item| item["id"] == integration)
        .ok_or_else(|| anyhow!("OpenCode could not find this provider. Re-check OpenCode."))?;
    for connection in info["connections"].as_array().into_iter().flatten() {
        if connection["type"] != "credential" {
            continue;
        }
        let id = connection["id"]
            .as_str()
            .ok_or_else(|| anyhow!("OpenCode returned a connection without an id"))?;
        server
            .request(Method::DELETE, &["api", "credential", id])
            .send()
            .await?
            .error_for_status()?;
    }
    Ok(())
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct SignIn {
    pub integration: String,
    pub method: String,
    pub name: String,
    pub icon: Option<Value>,
    pub answer: Option<serde_json::Map<String, Value>>,
}

enum Command {
    Code(String, oneshot::Sender<Result<()>>),
    Cancel(oneshot::Sender<()>),
}

#[derive(Clone, Serialize, schemars::JsonSchema)]
#[serde(tag = "status", rename_all = "lowercase")]
pub enum SignInStatus {
    Pending,
    Complete,
    Failed { message: String },
    Expired,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum SignInMode {
    Auto,
    Code,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct SignInStarted {
    attempt: String,
    url: String,
    mode: SignInMode,
    instructions: String,
}

struct Attempt {
    integration: String,
    status: watch::Receiver<SignInStatus>,
    commands: mpsc::Sender<Command>,
}

pub struct SignIns {
    attempts: Mutex<Option<BTreeMap<String, Attempt>>>,
    records: PathBuf,
}

impl Default for SignIns {
    fn default() -> Self {
        Self {
            attempts: Mutex::new(Some(BTreeMap::new())),
            records: local_models::providers_path(),
        }
    }
}

impl SignIns {
    pub async fn start(&self, binary: &ResolvedBinary, req: SignIn) -> Result<SignInStarted> {
        if !local_models::is_provider_id(&req.integration)
            || req.method.is_empty()
            || req.method.len() > 128
        {
            return Err(anyhow!("Choose an OpenCode sign-in method."));
        }
        agents_shared::accounts::profiles::validate_identity(&req.name, req.icon.as_ref())?;
        if req.answer.as_ref().is_some_and(|answer| {
            answer.len() > 32
                || serde_json::to_string(answer).map_or(true, |text| text.len() > 8192)
        }) {
            return Err(anyhow!("Answer the sign-in's questions again."));
        }
        if local_models::providers()?
            .get(&req.integration)
            .is_some_and(|record| {
                matches!(
                    record.credential,
                    local_models::ProviderCredential::Key { .. }
                )
            })
        {
            return Err(anyhow!(
                "This provider has an API key. Remove it before signing in."
            ));
        }
        let server = Server::start(binary, None).await?;
        self.start_with_server(server, req).await
    }

    async fn start_with_server(&self, server: Server, req: SignIn) -> Result<SignInStarted> {
        let integrations = catalog(&server, "integration").await?;
        let available = integrations["data"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|integration| {
                integration["id"] == req.integration
                    && integration["methods"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|method| method["type"] == "oauth" && method["id"] == req.method)
            });
        if !available {
            return Err(anyhow!(
                "This sign-in method is unavailable. Re-check OpenCode."
            ));
        }
        let started: Value = server
            .request(
                Method::POST,
                &["api", "integration", &req.integration, "connect", "oauth"],
            )
            .json(&match &req.answer {
                Some(answer) => json!({"methodID":req.method,"label":req.name,"answer":answer}),
                None => json!({"methodID":req.method,"label":req.name}),
            })
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        self.attach(server, req, &started["data"])
    }

    fn attach(&self, server: Server, req: SignIn, started: &Value) -> Result<SignInStarted> {
        let remote_id = started["attemptID"]
            .as_str()
            .ok_or_else(|| anyhow!("OpenCode returned no sign-in attempt"))?
            .to_owned();
        let mode = match started["mode"].as_str() {
            Some("auto") => SignInMode::Auto,
            Some("code") => SignInMode::Code,
            _ => return Err(anyhow!("OpenCode returned no sign-in mode")),
        };
        let url = started["url"]
            .as_str()
            .ok_or_else(|| anyhow!("OpenCode returned no sign-in URL"))?;
        let parsed = reqwest::Url::parse(url)?;
        if !matches!(parsed.scheme(), "https" | "http") {
            return Err(anyhow!("OpenCode returned an unsupported sign-in URL"));
        }
        let expires = started["time"]["expires"]
            .as_i64()
            .ok_or_else(|| anyhow!("OpenCode returned no sign-in expiry"))?;
        let remaining = expires.saturating_sub(system::now_ms()).max(0) as u64;
        let deadline =
            tokio::time::Instant::now() + Duration::from_millis(remaining).min(ATTEMPT_TIMEOUT);
        let (status, receiver) = watch::channel(SignInStatus::Pending);
        let (commands, incoming) = mpsc::channel(4);
        let id = uuid::Uuid::new_v4().to_string();
        let mut guard = self
            .attempts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let attempts = guard
            .as_mut()
            .ok_or_else(|| anyhow!("OpenResearch is stopping. Restart it to sign in."))?;
        let active = attempts
            .values()
            .filter(|attempt| !attempt.commands.is_closed())
            .count();
        if active >= ATTEMPT_LIMIT {
            return Err(anyhow!(
                "Finish or cancel an OpenCode sign-in before starting another."
            ));
        }
        if attempts
            .values()
            .any(|attempt| attempt.integration == req.integration && !attempt.commands.is_closed())
        {
            return Err(anyhow!(
                "A sign-in for this provider is already open. Finish or cancel it first."
            ));
        }
        if attempts.len() >= 32 {
            attempts.retain(|_, attempt| !attempt.commands.is_closed());
        }
        attempts.insert(
            id.clone(),
            Attempt {
                integration: req.integration.clone(),
                status: receiver,
                commands,
            },
        );
        let held = system::holds::Hold::session(system::holds::PendingSession::new(
            system::holds::SessionKind::SignIn,
            "OpenCode".to_string(),
        ));
        let attempt = run_attempt(
            server,
            req,
            remote_id,
            deadline,
            self.records.clone(),
            status,
            incoming,
        );
        tokio::spawn(async move {
            let _held = held;
            attempt.await;
        });
        Ok(SignInStarted {
            attempt: id,
            url: url.to_owned(),
            mode,
            instructions: started["instructions"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        })
    }

    pub fn status(&self, id: &str) -> Option<SignInStatus> {
        self.attempts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()?
            .get(id)
            .map(|attempt| attempt.status.borrow().clone())
    }

    pub async fn code(&self, id: &str, code: String) -> Result<()> {
        if code.trim().is_empty() || code.len() > 4096 {
            return Err(anyhow!(
                "Paste the authorization code from the sign-in page."
            ));
        }
        let sender = self
            .attempts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .and_then(|attempts| attempts.get(id))
            .ok_or_else(|| anyhow!("Sign-in not found. Start sign-in again."))?
            .commands
            .clone();
        let (reply, result) = oneshot::channel();
        sender
            .send(Command::Code(code.trim().to_owned(), reply))
            .await
            .map_err(|_| anyhow!("This sign-in has ended. Start sign-in again."))?;
        result
            .await
            .map_err(|_| anyhow!("This sign-in has ended. Start sign-in again."))?
    }

    pub async fn cancel(&self, id: &str) {
        let attempt = self
            .attempts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_mut()
            .and_then(|attempts| attempts.remove(id));
        if let Some(attempt) = attempt {
            cancel(attempt).await;
        }
    }

    pub async fn cancel_integration(&self, integration: &str) {
        let ids: Vec<String> = self
            .attempts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .flat_map(|attempts| attempts.iter())
            .filter(|(_, attempt)| attempt.integration == integration)
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            self.cancel(&id).await;
        }
    }

    pub async fn shutdown(&self) {
        let attempts = self
            .attempts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
            .unwrap_or_default();
        futures::future::join_all(attempts.into_values().map(cancel)).await;
    }
}

async fn cancel(attempt: Attempt) {
    let (reply, result) = oneshot::channel();
    if attempt.commands.send(Command::Cancel(reply)).await.is_ok() {
        let _ = result.await;
    }
}

async fn run_attempt(
    mut server: Server,
    req: SignIn,
    remote_id: String,
    deadline: tokio::time::Instant,
    records: PathBuf,
    status: watch::Sender<SignInStatus>,
    mut commands: mpsc::Receiver<Command>,
) {
    let path = [
        "api",
        "integration",
        &req.integration,
        "connect",
        "oauth",
        &remote_id,
    ];
    let mut interval = tokio::time::interval(Duration::from_millis(500));
    let mut cancelled = None;
    let outcome: Result<SignInStatus> = tokio::time::timeout_at(deadline, async {
        loop {
            tokio::select! {
                command = commands.recv() => {
                    match command {
                        Some(Command::Code(code, reply)) => {
                            let mut complete = path.to_vec(); complete.push("complete");
                            let result = server.request(Method::POST, &complete).json(&json!({"code":code})).send().await.and_then(reqwest::Response::error_for_status);
                            match result {
                                Ok(_) => { let _ = reply.send(Ok(())); }
                                Err(_) => {
                                    let message = "OpenCode could not accept the code. Start sign-in again.";
                                    let _ = reply.send(Err(anyhow!(message)));
                                    return Ok(SignInStatus::Failed { message: message.into() });
                                }
                            }
                        }
                        Some(Command::Cancel(reply)) => { cancelled = Some(reply); return Ok(SignInStatus::Failed { message: "Sign-in cancelled.".into() }); }
                        None => return Ok(SignInStatus::Failed { message: "Sign-in cancelled.".into() }),
                    }
                }
                _ = interval.tick() => {
                    if server.child.try_wait()?.is_some() { return Err(anyhow!("OpenCode stopped. Start sign-in again.")); }
                    let response = server.get(&path).await?;
                    match response["data"]["status"].as_str() {
                        Some("pending") => {}
                        Some("complete") => {
                            local_models::record_oauth(&records, &req.integration, req.name.clone(), req.icon.clone())?;
                            return Ok(SignInStatus::Complete);
                        }
                        Some("failed") => return Ok(SignInStatus::Failed { message: response["data"]["message"].as_str().unwrap_or("OpenCode could not sign in. Start sign-in again.").into() }),
                        Some("expired") => return Ok(SignInStatus::Expired),
                        _ => return Err(anyhow!("OpenCode returned an unknown sign-in status. Re-check OpenCode.")),
                    }
                }
            }
        }
    }).await.unwrap_or_else(|_| Ok(SignInStatus::Expired));
    if !matches!(outcome, Ok(SignInStatus::Complete)) {
        let _ = server
            .request(Method::DELETE, &path)
            .timeout(Duration::from_secs(2))
            .send()
            .await;
    }
    server.stop().await;
    drop(server);
    status.send_replace(outcome.unwrap_or_else(|error| SignInStatus::Failed {
        message: error.to_string(),
    }));
    if let Some(reply) = cancelled {
        let _ = reply.send(());
    }
}
