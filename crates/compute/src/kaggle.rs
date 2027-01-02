use crate::backend::{Fence, RunSpec};
use crate::jobs::managed_env::ManagedEnv;
use crate::LaunchSpec;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use system::error::{anyhow, Result};
use system::secrets::{kaggle_token, set_kaggle_token};
use tokio::io::AsyncWriteExt;
use tokio::sync::Mutex;

const ENV: ManagedEnv = ManagedEnv {
    name: "gputty",
    label: "Kaggle",
    min_python: (3, 10),
    requirement: if cfg!(windows) {
        "gputty @ https://github.com/ahmedelbamby-aast/gputty/archive/094981962a85d41a6bf6eb1dca1f6334d1abf6df.zip"
    } else {
        "gputty==0.3.1"
    },
    ready_check: "from gputty.kaggle import create_session, shell_kernel, jmsg; import websockets",
    override_var: None,
};

#[derive(Clone, Serialize, Deserialize)]
struct Profile {
    id: String,
    username: String,
    enabled: Vec<String>,
}

#[derive(Serialize, JsonSchema)]
pub struct KaggleSettings {
    accounts: Vec<KaggleAccount>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
struct KaggleAccount {
    username: String,
    enabled: Vec<String>,
    quota: Option<KaggleQuota>,
    sessions: Vec<KaggleSession>,
    error: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
struct KaggleQuota {
    checked_at: i64,
    refresh_at: Option<String>,
    resources: Vec<KaggleResource>,
}

#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
struct KaggleResource {
    kind: String,
    used: f64,
    reserved: Option<f64>,
    total: f64,
    remaining: f64,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
struct KaggleSession {
    kind: String,
    session_id: String,
    run_id: Option<String>,
    status: String,
    started: i64,
}

#[derive(Deserialize, JsonSchema)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum KaggleChange {
    Add {
        token: String,
        enabled: Vec<String>,
    },
    Update {
        username: String,
        enabled: Vec<String>,
        token: Option<String>,
    },
    Remove {
        username: String,
    },
    Refresh,
    Start {
        username: String,
        kind: String,
    },
    Stop {
        username: String,
        kind: String,
        session: String,
    },
}

static EDIT: Mutex<()> = Mutex::const_new(());
static QUOTA: Mutex<std::collections::BTreeMap<String, KaggleQuota>> =
    Mutex::const_new(std::collections::BTreeMap::new());

fn root() -> PathBuf {
    system::paths::config_dir().join("kaggle")
}

fn profiles() -> Result<Vec<Profile>> {
    match std::fs::read(root().join("accounts.json")) {
        Ok(data) => Ok(serde_json::from_slice(&data)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e.into()),
    }
}

fn save(profiles: &[Profile]) -> Result<()> {
    system::paths::create_dir_all(&root())?;
    system::paths::atomic_write_with_mode(
        &root().join("accounts.json"),
        &serde_json::to_vec(profiles)?,
        Some(0o600),
    )
}

pub fn configured() -> Result<bool> {
    Ok(!profiles()?.is_empty())
}

fn hardware(kind: &str) -> Result<()> {
    if !matches!(kind, "cpu" | "gpu" | "tpu") {
        return Err(anyhow!("Choose cpu, gpu or tpu."));
    }
    Ok(())
}

fn enabled_types(mut types: Vec<String>) -> Result<Vec<String>> {
    if types.is_empty() {
        return Err(anyhow!("Choose at least one compute type."));
    }
    for kind in &types {
        hardware(kind)?;
    }
    types.sort();
    types.dedup();
    Ok(types)
}

fn profile(username: &str) -> Result<Profile> {
    profiles()?
        .into_iter()
        .find(|p| p.username == username)
        .ok_or_else(|| anyhow!("Connect {username} in Settings → Compute → Kaggle."))
}

fn allowed(account: &Profile, kind: &str) -> Result<()> {
    hardware(kind)?;
    if !account.enabled.iter().any(|v| v == kind) {
        return Err(anyhow!(
            "{kind} is disabled for {}. Choose an enabled type in Settings → Compute.",
            account.username
        ));
    }
    Ok(())
}

pub fn destination(flavor: Option<&str>) -> Result<(&str, &str)> {
    let (name, kind) = flavor.and_then(|f| f.split_once(':')).ok_or_else(|| {
        anyhow!("Choose --flavor USER:cpu, USER:gpu or USER:tpu from orx compute kaggle.")
    })?;
    allowed(&profile(name)?, kind)?;
    Ok((name, kind))
}

pub fn prepare(spec: &RunSpec) -> Result<LaunchSpec> {
    let (username, kind) = destination(spec.flavor.as_deref())?;
    if spec.image.is_some() {
        return Err(anyhow!("Kaggle provides the notebook image. Omit --image."));
    }
    let timeout = spec
        .timeout
        .as_deref()
        .map(crate::jobs::huggingface::parse_timeout)
        .transpose()?
        .unwrap_or(14400);
    Ok(LaunchSpec {
        kind: "kaggle_job".into(),
        target: Some(username.into()),
        options: json!({"flavor": spec.flavor, "kind": kind, "timeout": timeout}),
    })
}

async fn bridge(mut input: Value, token: String, fence: Option<&dyn Fence>) -> Result<Value> {
    let python = if ENV.python().exists() {
        ENV.python()
    } else {
        ENV.ensure().await?
    };
    input["token"] = json!(token);
    let mut child = system::process::tokio_command(python)
        .args(["-I", "-c", include_str!("kaggle.py")])
        .env("XDG_CONFIG_HOME", root().join("gputty"))
        .env_remove("KAGGLE_API_TOKEN")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    if let Some(fence) = fence {
        fence.record_child(&mut child).await?;
        if fence.cancelled() {
            return Err(anyhow!("Kaggle launch cancelled."));
        }
    }
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| anyhow!("Could not open the gputty input pipe."))?;
    stdin.write_all(&serde_json::to_vec(&input)?).await?;
    drop(stdin);
    let output = tokio::time::timeout(Duration::from_secs(110), child.wait_with_output())
        .await
        .map_err(|_| anyhow!("Kaggle timed out. Check the session before retrying."))??;
    let value: Value = serde_json::from_slice(&output.stdout).map_err(|_| {
        anyhow!("The isolated gputty process failed. Check the Python environment.")
    })?;
    if let Some(error) = value["error"].as_str() {
        return Err(anyhow!("{error}"));
    }
    if !output.status.success() {
        return Err(anyhow!("Kaggle request failed."));
    }
    Ok(value)
}

async fn token(id: &str) -> Result<String> {
    let id = id.to_owned();
    tokio::task::spawn_blocking(move || kaggle_token(&id))
        .await??
        .ok_or_else(|| anyhow!("The Kaggle token is missing. Reconnect this account."))
}

async fn store(id: &str, value: Option<String>) -> Result<()> {
    let id = id.to_owned();
    tokio::task::spawn_blocking(move || set_kaggle_token(&id, value.as_deref())).await?
}

async fn verify(value: &str) -> Result<String> {
    if value.is_empty() || value.len() > 2200 || !value.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(anyhow!("Enter a Kaggle API token."));
    }
    let response = bridge(json!({"action":"verify"}), value.to_owned(), None).await?;
    let username = response["username"]
        .as_str()
        .ok_or_else(|| anyhow!("Kaggle did not return a username."))?;
    Ok(username.to_owned())
}

async fn quota(p: &Profile) -> Result<KaggleQuota> {
    if let Some(saved) = QUOTA.lock().await.get(&p.id) {
        if (0..60000).contains(&(system::now_ms() - saved.checked_at)) {
            return Ok(saved.clone());
        }
    }
    let response = bridge(
        json!({"action":"quota","username":p.username}),
        token(&p.id).await?,
        None,
    )
    .await?;
    let quota: KaggleQuota = serde_json::from_value(response)?;
    QUOTA.lock().await.insert(p.id.clone(), quota.clone());
    Ok(quota)
}

async fn read_session(p: &Profile, kind: &str) -> Result<Option<Value>> {
    let slot = format!("{}-{kind}", p.id);
    tokio::task::spawn_blocking(move || {
        kaggle_token(&slot)?
            .map(|s| serde_json::from_str(&s).map_err(Into::into))
            .transpose()
    })
    .await?
}

async fn sessions(p: &Profile) -> Result<Vec<KaggleSession>> {
    let mut result = Vec::new();
    for kind in ["cpu", "gpu", "tpu"] {
        if let Some(value) = read_session(p, kind).await? {
            result.push(serde_json::from_value(value["public"].clone())?);
        }
    }
    Ok(result)
}

async fn session_status(p: &Profile) -> Result<Vec<KaggleSession>> {
    let mut values = sessions(p).await?;
    for value in &mut values {
        if value.run_id.is_some() {
            continue;
        }
        let Some(original) = read_session(p, &value.kind).await? else {
            continue;
        };
        let checked = bridge(
            json!({"action":"poll","session":original}),
            token(&p.id).await?,
            None,
        )
        .await?;
        let _guard = EDIT.lock().await;
        if read_session(p, &value.kind).await?.as_ref() == Some(&original) && original != checked {
            persist(p, &value.kind, &checked).await?;
            *value = serde_json::from_value(checked["public"].clone())?;
        }
    }
    Ok(values)
}

async fn account_status(p: Profile) -> Result<KaggleAccount> {
    let (status, active) = tokio::join!(quota(&p), session_status(&p));
    let error = status
        .as_ref()
        .err()
        .or_else(|| active.as_ref().err())
        .map(ToString::to_string);
    let sessions = match active {
        Ok(sessions) => sessions,
        Err(_) => sessions(&p)
            .await?
            .into_iter()
            .map(|mut s| {
                s.status = "unknown".into();
                s
            })
            .collect(),
    };
    Ok(KaggleAccount {
        username: p.username,
        enabled: p.enabled,
        sessions,
        error,
        quota: status.ok(),
    })
}

#[derive(Clone, Serialize, Deserialize, JsonSchema)]
pub struct TpuUsage {
    topology: String,
    devices: Vec<TpuDevice>,
}

#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
struct TpuDevice {
    index: u32,
    duty_cycle: Option<f64>,
    memory_used_bytes: Option<u64>,
    memory_total_bytes: Option<u64>,
}

pub struct SessionMonitor {
    profile: Profile,
    session: KaggleSession,
}

pub async fn monitors() -> Result<Vec<SessionMonitor>> {
    let mut monitors = Vec::new();
    for profile in profiles()? {
        for session in sessions(&profile).await? {
            monitors.push(SessionMonitor {
                profile: profile.clone(),
                session,
            });
        }
    }
    Ok(monitors)
}

impl SessionMonitor {
    pub fn name(&self) -> String {
        format!(
            "Kaggle · @{} · {} #{}",
            self.profile.username,
            self.session.kind.to_uppercase(),
            self.session.session_id
        )
    }

    pub fn run_id(&self) -> Option<&str> {
        self.session.run_id.as_deref()
    }

    pub async fn sample(
        &self,
    ) -> Result<(supervisor_shared::usage::MachineUsage, Option<TpuUsage>)> {
        use supervisor_shared::usage::{parse_probe, PROBE};
        let p = &self.profile;
        let kind = &self.session.kind;
        let mut saved = read_session(p, kind)
            .await?
            .ok_or_else(|| anyhow!("Kaggle session ended."))?;
        if saved["public"]["sessionId"] != self.session.session_id {
            return Err(anyhow!("Kaggle session changed."));
        }
        if saved["public"]["runId"].is_null() && saved["url"].is_null() {
            let next = bridge(
                json!({"action":"poll","session":saved}),
                token(&p.id).await?,
                None,
            )
            .await?;
            let _guard = EDIT.lock().await;
            let current = read_session(p, kind)
                .await?
                .ok_or_else(|| anyhow!("Kaggle session ended."))?;
            if current["public"]["sessionId"] != self.session.session_id {
                return Err(anyhow!("Kaggle session changed."));
            }
            if current != saved {
                saved = current;
            } else if next != saved {
                persist(p, kind, &next).await?;
                saved = next;
            }
        }
        if saved["public"]["status"] == "failed" {
            return Err(anyhow!("Kaggle session failed. Check Settings → Compute."));
        }
        if saved["url"].is_null() || saved["public"]["status"] == "starting" {
            return Err(anyhow!(
                "Waiting for Kaggle to allocate {} ({} min).",
                kind.to_uppercase(),
                (system::now_ms() - self.session.started).max(0) / 60000
            ));
        }
        let response = bridge(
            json!({"action":"usage","run":"metrics","kind":kind,"session":saved,"probe":PROBE}),
            String::new(),
            None,
        )
        .await?;
        let output = response["sample"]
            .as_str()
            .filter(|s| s.contains("@@nproc"))
            .ok_or_else(|| anyhow!("No hardware reading from Kaggle."))?;
        let mut sample = parse_probe(output);
        sample.cpu_brand = response["cpu"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let tpu = serde_json::from_value::<TpuUsage>(response["tpu"].clone())
            .ok()
            .filter(|usage| kind == "tpu" && !usage.devices.is_empty());
        if kind == "tpu" && tpu.is_none() {
            sample.gaps.push(
                "TPU v5e-8 requested. No compatible tpu-info reading from this notebook.".into(),
            );
        }
        if kind == "gpu" && sample.gpus.is_empty() {
            sample
                .gaps
                .push("Kaggle did not report any NVIDIA GPU metrics.".into());
        }
        Ok((sample, tpu))
    }
}

pub async fn settings() -> Result<KaggleSettings> {
    use futures::{stream, StreamExt, TryStreamExt};
    let accounts = stream::iter(profiles()?)
        .map(account_status)
        .buffered(4)
        .try_collect()
        .await?;
    Ok(KaggleSettings { accounts })
}

pub async fn change(req: KaggleChange) -> Result<KaggleSettings> {
    let guard = EDIT.lock().await;
    let mut all = profiles()?;
    match req {
        KaggleChange::Add { token, enabled } => {
            let enabled = enabled_types(enabled)?;
            let value = token.trim();
            let username = verify(value).await?;
            if all
                .iter()
                .any(|p| p.username.eq_ignore_ascii_case(&username))
            {
                return Err(anyhow!("This Kaggle account is already connected."));
            }
            let id = uuid::Uuid::new_v4().to_string();
            store(&id, Some(value.to_owned())).await?;
            all.push(Profile {
                id: id.clone(),
                username,
                enabled,
            });
            if let Err(e) = save(&all) {
                store(&id, None).await?;
                return Err(e);
            }
        }
        KaggleChange::Update {
            username,
            enabled,
            token,
        } => {
            let p = all
                .iter_mut()
                .find(|p| p.username == username)
                .ok_or_else(|| anyhow!("This account was removed."))?;
            p.enabled = enabled_types(enabled)?;
            if let Some(value) = token {
                let value = value.trim();
                if verify(value).await? != username {
                    return Err(anyhow!("Enter a token for {username}."));
                }
                store(&p.id, Some(value.to_owned())).await?;
                QUOTA.lock().await.remove(&p.id);
            }
            save(&all)?;
        }
        KaggleChange::Remove { username } => {
            let p = profile(&username)?;
            if !sessions(&p).await?.is_empty() {
                return Err(anyhow!(
                    "Stop this account's sessions before disconnecting."
                ));
            }
            store(&p.id, None).await?;
            QUOTA.lock().await.remove(&p.id);
            all.retain(|item| item.id != p.id);
            save(&all)?;
        }
        KaggleChange::Refresh => QUOTA.lock().await.clear(),
        KaggleChange::Start { username, kind } => {
            open(&profile(&username)?, &kind, None, None).await?;
        }
        KaggleChange::Stop {
            username,
            kind,
            session,
        } => {
            let p = profile(&username)?;
            hardware(&kind)?;
            let saved = read_session(&p, &kind)
                .await?
                .ok_or_else(|| anyhow!("This session is no longer available."))?;
            if saved["public"]["sessionId"] != session || !saved["public"]["runId"].is_null() {
                return Err(anyhow!(
                    "This session changed. Stop active experiments from Progress."
                ));
            }
            stop(&p, &kind, saved).await?;
        }
    }
    drop(guard);
    settings().await
}

async fn persist(p: &Profile, kind: &str, session: &Value) -> Result<()> {
    store(
        &format!("{}-{kind}", p.id),
        Some(serde_json::to_string(session)?),
    )
    .await
}

async fn open(
    p: &Profile,
    kind: &str,
    run: Option<&str>,
    fence: Option<&dyn Fence>,
) -> Result<Value> {
    allowed(p, kind)?;
    if let Some(mut existing) = read_session(p, kind).await? {
        if run.is_some() && existing["public"]["runId"].as_str() == run {
            return Ok(existing);
        }
        if run.is_none() || !existing["public"]["runId"].is_null() {
            return Err(anyhow!(
                "There is already a {kind} session for {}.",
                p.username
            ));
        }
        if !matches!(
            existing["public"]["status"].as_str(),
            Some("ready" | "starting")
        ) {
            return Err(anyhow!(
                "Check or stop the {kind} session for {} before running.",
                p.username
            ));
        }
        existing["public"]["runId"] = json!(run);
        persist(p, kind, &existing).await?;
        return Ok(existing);
    }
    if kind != "cpu" {
        let q = quota(p).await?;
        let r = q
            .resources
            .iter()
            .find(|q| q.kind == kind)
            .ok_or_else(|| anyhow!("Kaggle did not report the {kind} allowance."))?;
        if r.remaining <= 0.0 {
            return Err(anyhow!("No {kind} quota remains for {}.", p.username));
        }
    }
    let session = bridge(
        json!({"action":"start","username":p.username,"kind":kind,"run":run,"profile":p.id}),
        token(&p.id).await?,
        fence,
    )
    .await?;
    if let Err(error) = persist(p, kind, &session).await {
        stop(p, kind, session).await?;
        return Err(error);
    }
    QUOTA.lock().await.remove(&p.id);
    Ok(session)
}

async fn stop(p: &Profile, kind: &str, session: Value) -> Result<()> {
    bridge(
        json!({"action":"stop","username":p.username,"session":session}),
        token(&p.id).await?,
        None,
    )
    .await?;
    store(&format!("{}-{kind}", p.id), None).await?;
    QUOTA.lock().await.remove(&p.id);
    Ok(())
}

pub(crate) async fn launch(
    username: &str,
    kind: &str,
    run: &str,
    mut request: Value,
    fence: &dyn Fence,
) -> Result<String> {
    let p = profile(username)?;
    let mut session = {
        let _guard = EDIT.lock().await;
        let current = profile(username)?;
        if p.id != current.id || fence.cancelled() {
            return Err(anyhow!("Kaggle launch cancelled."));
        }
        open(&current, kind, Some(run), Some(fence)).await?
    };
    let result = async {
        let id = session["public"]["sessionId"]
            .as_str()
            .ok_or_else(|| anyhow!("Kaggle returned no session ID."))?
            .to_owned();
        let queue_limit = if kind == "tpu" { 30 } else { 10 };
        let started = session["public"]["started"].as_i64().unwrap_or_else(system::now_ms);
        let elapsed = Duration::from_millis((system::now_ms() - started).max(0) as u64);
        let remaining = Duration::from_secs(queue_limit * 60).saturating_sub(elapsed);
        let deadline = tokio::time::Instant::now() + remaining;
        loop {
            if fence.cancelled() {
                return Err(anyhow!("Kaggle launch cancelled."));
            }
            if session["public"]["status"] == "ready" {
                request["session"] = session.clone();
                request["action"] = json!("launch");
                request["run"] = json!(run);
                let result = bridge(request, token(&p.id).await?, None).await?;
                if result["stage"] != "RUNNING" {
                    return Err(anyhow!("Kaggle did not confirm the run started."));
                }
                session["public"]["status"] = json!("running");
                persist(&p, kind, &session).await?;
                return Ok(id);
            }
            if session["public"]["status"] == "failed" {
                return Err(anyhow!("Kaggle could not start the requested {kind} session. Check availability and permissions."));
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(anyhow!(
                    "Kaggle did not allocate {kind} within {queue_limit} minutes. Check availability before retrying."
                ));
            }
            for _ in 0..if kind == "tpu" { 10 } else { 4 } {
                tokio::time::sleep(Duration::from_secs(1)).await;
                if fence.cancelled() {
                    return Err(anyhow!("Kaggle launch cancelled."));
                }
            }
            session = bridge(
                json!({"action":"poll","session":session}),
                token(&p.id).await?,
                None,
            )
            .await?;
            persist(&p, kind, &session).await?;
        }
    }
    .await;
    if let Err(error) = &result {
        let _guard = EDIT.lock().await;
        if let Err(stop_error) = stop(&p, kind, session.clone()).await {
            session["public"]["runId"] = Value::Null;
            session["public"]["status"] = json!("unknown");
            persist(&p, kind, &session).await?;
            return Err(anyhow!(
                "{error} Could not stop Kaggle: {stop_error} Check Settings → Compute → Kaggle."
            ));
        }
    }
    result
}

pub(crate) async fn recover(
    username: &str,
    run: &crate::StoredRun,
) -> Result<Option<(String, String)>> {
    let _guard = EDIT.lock().await;
    let p = profile(username)?;
    for kind in ["cpu", "gpu", "tpu"] {
        let Some(session) = read_session(&p, kind).await? else {
            continue;
        };
        if session["public"]["runId"] != run.id {
            continue;
        }
        let status = &session["public"]["status"];
        if status == "running" || status == "failed" {
            let id = session["public"]["sessionId"]
                .as_str()
                .ok_or_else(|| anyhow!("Kaggle returned no session ID."))?;
            return Ok(Some((kind.to_owned(), id.to_owned())));
        }
        if run.cancel_requested || run.status != "submitting" || allowed(&p, kind).is_err() {
            stop(&p, kind, session).await?;
        }
        return Ok(None);
    }
    Err(anyhow!(
        "Check Kaggle for an interrupted session before retrying."
    ))
}

pub(crate) async fn job(
    username: &str,
    kind: &str,
    id: &str,
    run: &str,
    action: &str,
    cursor: u64,
) -> Result<Value> {
    hardware(kind)?;
    let p = profile(username)?;
    let Some(session) = read_session(&p, kind).await? else {
        return Ok(json!({"stage":"GONE","closed":true}));
    };
    if session["public"]["sessionId"] != id || session["public"]["runId"] != run {
        return Ok(json!({"stage":"GONE","closed":true}));
    }
    if action == "finish" {
        let _guard = EDIT.lock().await;
        if read_session(&p, kind).await?.as_ref() == Some(&session) {
            stop(&p, kind, session).await?;
        }
        return Ok(Value::Null);
    }
    bridge(
        json!({"action":action,"session":session,"run":run,"cursor":cursor}),
        token(&p.id).await?,
        None,
    )
    .await
}
