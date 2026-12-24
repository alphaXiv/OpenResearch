use std::cmp::Ordering;
use std::collections::HashMap;
use std::process::Stdio;
use std::sync::OnceLock;
use std::time::Duration;

use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::managed_env::ManagedEnv;
use crate::backend::{Per, Quote};
use system::error::{anyhow, Result};

const SOURCE_LAUNCHER: &str = r#"
import contextlib, json, os, shutil, sys
from huggingface_hub import HfApi

def attempt(step, call):
    try:
        return call()
    except Exception as error:
        status = getattr(getattr(error, "response", None), "status_code", None)
        failure = {"failed": step, "status": status, "message": str(error)}
        sys.__stdout__.write(json.dumps(failure))
        sys.exit(1)

spec = json.load(sys.stdin)
api = HfApi(endpoint=spec["endpoint"], token=spec["token"])
def stage():
    # sync_job_volume uploads a folder, so the archive has to be a file while it runs.
    folder = spec["folder"]
    shutil.rmtree(folder, ignore_errors=True)
    os.mkdir(folder, 0o700)
    try:
        with open(os.path.join(folder, "source.tar"), "wb") as archive:
            for chunk in _source(spec):
                archive.write(chunk)
        return api.sync_job_volume(
            folder,
            "/orx-source",
            namespace=spec["namespace"],
            remote_name="orx-" + spec["revision"],
            read_only=True,
        )
    finally:
        shutil.rmtree(folder, ignore_errors=True)

# sync_job_volume prints its sync plan to stdout, which must carry only the job JSON.
with contextlib.redirect_stdout(sys.stderr):
    volume = attempt("staging", stage)
    job = attempt("job", lambda: api.run_job(
        image=spec["image"],
        command=spec["command"],
        env=spec["environment"],
        secrets=spec["secrets"],
        flavor=spec["flavor"],
        timeout=spec["timeoutSeconds"],
        labels=spec["labels"],
        volumes=[volume],
        namespace=spec["namespace"],
    ))
print(json.dumps({"id": job.id}))
"#;

/// `huggingface_hub` gained `sync_job_volume` in 1.22, which requires Python 3.10.
const CLIENT_ENV: ManagedEnv = ManagedEnv {
    name: "huggingface",
    label: "Hugging Face Jobs",
    min_python: (3, 10),
    requirement: "huggingface_hub>=1.22.0",
    ready_check: "from huggingface_hub import HfApi; assert hasattr(HfApi, 'sync_job_volume')",
    override_var: None,
};

pub fn endpoint() -> String {
    std::env::var("HF_ENDPOINT").unwrap_or_else(|_| "https://huggingface.co".to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenSource {
    Env,
    OpenresearchEnv,
    HfCache,
}

pub fn resolve_token() -> Result<String> {
    resolve_token_with_source().map(|(tok, _)| tok)
}

pub fn resolve_token_with_source() -> Result<(String, TokenSource)> {
    if let Ok(tok) = std::env::var("HF_TOKEN") {
        let tok = tok.trim().to_string();
        if !tok.is_empty() {
            return Ok((tok, TokenSource::Env));
        }
    }
    if let Some(tok) = system::shell_env::synced_env_var("HF_TOKEN") {
        return Ok((tok, TokenSource::OpenresearchEnv));
    }
    let path = system::paths::home_dir()
        .unwrap_or_default()
        .join(".cache")
        .join("huggingface")
        .join("token");
    if let Ok(tok) = std::fs::read_to_string(&path) {
        let tok = tok.trim().to_string();
        if !tok.is_empty() {
            return Ok((tok, TokenSource::HfCache));
        }
    }
    Err(anyhow!(
        "No Hugging Face token found. Set HF_TOKEN (or run `hf auth login`). \
         Mint one at https://huggingface.co/settings/tokens — or connect it in \
         the org's compute settings so it syncs to agent boxes automatically."
    ))
}

fn http() -> &'static Client {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        system::net::remote_client()
            .connect_timeout(Duration::from_secs(15))
            .build()
            .expect("reqwest client")
    })
}

pub async fn hardware_price(endpoint: &str, flavor: &str) -> Result<Quote> {
    hardware_price_with(http(), endpoint, flavor).await
}

async fn hardware_price_with(http: &Client, endpoint: &str, flavor: &str) -> Result<Quote> {
    let url = format!("{}/api/jobs/hardware", endpoint.trim_end_matches('/'));
    let response = http.get(&url).send().await?;
    let status = response.status();
    if !status.is_success() {
        return Err(anyhow!("{url} answered {status}"));
    }
    let hardware: Vec<serde_json::Value> = response
        .json()
        .await
        .map_err(|error| anyhow!("{url} sent an unreadable hardware list: {error}"))?;
    let entry = hardware
        .iter()
        .find(|entry| entry["name"] == flavor)
        .ok_or_else(|| anyhow!("{url} lists no price for flavor {flavor}"))?;
    let amount = entry["unitCostMicroUSD"]
        .as_f64()
        .filter(|amount| amount.is_finite() && *amount >= 0.0)
        .ok_or_else(|| anyhow!("{url} gives flavor {flavor} no unitCostMicroUSD"))?;
    let per = match entry["unitLabel"].as_str() {
        Some("minute") => Per::Minute,
        Some("hour") => Per::Hour,
        label => {
            return Err(anyhow!(
                "{url} prices flavor {flavor} per {}, which orx can't read",
                label.unwrap_or("unknown unit")
            ))
        }
    };
    Ok(Quote {
        amount_micros: amount.round() as u64,
        per,
        currency: "USD".into(),
        source: reqwest::Url::parse(endpoint)
            .ok()
            .and_then(|url| url.host_str().map(str::to_string))
            .unwrap_or_else(|| endpoint.to_string()),
        quoted_at: system::now_ms(),
    })
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobStatus {
    pub stage: String,
    #[serde(default)]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobInfo {
    pub id: String,
    pub status: JobStatus,
    #[serde(default)]
    pub started_at: Option<String>,
    #[serde(default)]
    pub finished_at: Option<String>,
}

async fn check(res: reqwest::Response, what: &str) -> Result<reqwest::Response> {
    let status = res.status();
    if status.is_success() {
        return Ok(res);
    }
    if matches!(status.as_u16(), 401 | 403) {
        res.error_for_status_ref().map_err(|error| {
            anyhow!(error).context(format!(
                "Hugging Face rejected the token (HTTP {status}) during {what}. Check HF_TOKEN."
            ))
        })?;
    }
    let body = res.text().await.unwrap_or_default();
    Err(anyhow!(
        "Hugging Face {} failed ({}): {}",
        what,
        status.as_u16(),
        body
    ))
}

#[derive(Debug, Clone, Deserialize)]
pub struct WhoAmI {
    pub name: String,
    #[serde(default)]
    pub orgs: Vec<OrgSummary>,
    #[serde(default)]
    auth: serde_json::Value,
}

#[derive(Debug, Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OrgSummary {
    pub name: String,
    #[serde(default)]
    pub plan: Option<String>,
    #[serde(default)]
    pub can_pay: Option<bool>,
    #[serde(default, alias = "roleInOrg")]
    pub role: Option<String>,
}

#[derive(Debug, Clone)]
pub struct NotMember {
    pub account: String,
    pub namespace: String,
    pub choices: Vec<String>,
}

impl std::fmt::Display for NotMember {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "The token's account {} isn't {} or a member of it, so Hugging Face Jobs can't \
             launch there. Choose one of: {}.",
            self.account,
            self.namespace,
            self.choices.join(", ")
        )
    }
}

impl WhoAmI {
    pub fn check_member(&self, namespace: &str) -> std::result::Result<(), NotMember> {
        if self.name == namespace || self.orgs.iter().any(|org| org.name == namespace) {
            return Ok(());
        }
        Err(NotMember {
            account: self.name.clone(),
            namespace: namespace.to_string(),
            choices: std::iter::once(&self.name)
                .chain(self.orgs.iter().map(|org| &org.name))
                .cloned()
                .collect(),
        })
    }

    pub fn jobs_write(&self, namespace: &str) -> Option<bool> {
        let token = &self.auth["accessToken"];
        match token["role"].as_str() {
            Some("write") => Some(true),
            Some("read") => Some(false),
            Some("fineGrained") => {
                let grants = &token["fineGrained"];
                let scoped = grants["scoped"].as_array();
                if grants["global"].as_array().is_none() && scoped.is_none() {
                    return None;
                }
                let has = |perms: &serde_json::Value| {
                    perms
                        .as_array()
                        .is_some_and(|perms| perms.iter().any(|p| p == "job.write"))
                };
                let global_hit = has(&grants["global"]);
                let scoped_hit = scoped.into_iter().flatten().any(|grant| {
                    grant["entity"]["name"] == namespace && has(&grant["permissions"])
                });
                Some(global_hit || scoped_hit)
            }
            _ => None,
        }
    }
}

/// whoami-v2 is heavily rate-limited upstream, so call once per command, not per poll.
pub async fn who(token: &str) -> Result<WhoAmI> {
    let res = http()
        .get(format!("{}/api/whoami-v2", endpoint()))
        .bearer_auth(token)
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|e| anyhow!("Could not reach Hugging Face: {e}"))?;
    Ok(check(res, "whoami").await?.json().await?)
}

pub async fn whoami(token: &str) -> Result<String> {
    Ok(who(token).await?.name)
}

pub const NAMESPACE: &str = "ORX_HF_NAMESPACE";

pub fn saved_namespace() -> Option<(String, &'static str)> {
    let present = |v: String| Some(v.trim().to_string()).filter(|v| !v.is_empty());
    std::env::var(NAMESPACE)
        .ok()
        .and_then(present)
        .map(|v| (v, "env"))
        .or_else(|| {
            system::shell_env::synced_env_var(NAMESPACE)
                .and_then(present)
                .map(|v| (v, "syncedEnv"))
        })
}

pub fn pick_namespace(who: &WhoAmI, saved: Option<&str>) -> std::result::Result<String, NotMember> {
    match saved {
        None => Ok(who.name.clone()),
        Some(namespace) => who.check_member(namespace).map(|()| namespace.to_string()),
    }
}

pub async fn jobs_namespace(token: &str) -> Result<String> {
    let who = who(token).await?;
    let saved = saved_namespace();
    let namespace =
        pick_namespace(&who, saved.as_ref().map(|(n, _)| n.as_str())).map_err(|refused| {
            let change = match saved.as_ref().map(|(_, source)| *source) {
                Some("env") => format!("Remove {NAMESPACE} from orx's process environment"),
                _ => "Run `orx compute configure hf --namespace <name>` or `--clear namespace`"
                    .to_string(),
            };
            anyhow!(
                "{refused} {change}, or use a token of a member of {}.",
                refused.namespace
            )
        })?;
    if who.jobs_write(&namespace) == Some(false) {
        return Err(anyhow!(
            "Your Hugging Face token can't run jobs in {namespace}. Give it the job.write \
             permission for {namespace} at https://huggingface.co/settings/tokens, then run \
             `orx compute test hf`."
        ));
    }
    Ok(namespace)
}

pub(crate) fn unseen(who: &WhoAmI, namespace: &str, job_id: &str) -> Option<String> {
    who.check_member(namespace).err().map(|_| {
        format!(
            "Hugging Face can't show job {job_id} to the token's account {}, which isn't \
             {namespace} or a member of it, so orx can't tell whether the job still runs. Set \
             HF_TOKEN to a token of {namespace} or one of its members, then run `orx compute test hf`.",
            who.name
        )
    })
}

const STAGING_BUCKET: &str = "jobs-artifacts";

pub fn staging_forbidden(namespace: &str) -> String {
    format!(
        "Your Hugging Face token can't create or write the private bucket \
         {namespace}/{STAGING_BUCKET}, where orx stages each run's source. Give the token write \
         access to repositories and buckets in {namespace} at \
         https://huggingface.co/settings/tokens, or use a token with the write role, then run \
         `orx compute test hf`."
    )
}

pub async fn can_stage_source(token: &str, namespace: &str) -> Result<bool> {
    let url = format!("{}/api/buckets/{namespace}/{STAGING_BUCKET}", endpoint());
    let unreachable = |e: reqwest::Error| anyhow!("Could not reach Hugging Face: {e}");
    let create = http()
        .post(&url)
        .bearer_auth(token)
        .json(&json!({"visibility": "private"}))
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(unreachable)?;
    let status = create.status();
    if status.is_success() || status == reqwest::StatusCode::CONFLICT {
        return Ok(true);
    }
    if !matches!(status.as_u16(), 401 | 403) {
        return check(create, "the source bucket check").await.map(|_| true);
    }
    let info = http()
        .get(&url)
        .bearer_auth(token)
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(unreachable)?;
    match info.status().as_u16() {
        200..=299 => Ok(true),
        401 | 403 | 404 => Ok(false),
        _ => check(info, "the source bucket check").await.map(|_| true),
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct JobSubmission {
    pub command: Vec<String>,
    pub docker_image: String,
    pub flavor: String,
    #[serde(default)]
    pub environment: HashMap<String, String>,
    #[serde(default)]
    pub secrets: HashMap<String, String>,
    pub timeout_seconds: u64,
    pub labels: HashMap<String, String>,
}

pub async fn run_job_with_source(
    token: &str,
    namespace: &str,
    spec: &JobSubmission,
    source: &crate::Source,
    run: &str,
    fence: Option<&dyn crate::backend::Fence>,
) -> Result<JobInfo> {
    let python = CLIENT_ENV.ensure().await?;
    let body = json!({
        "endpoint": endpoint(),
        "token": token,
        "namespace": namespace,
        "source": source.command("tar"),
        "revision": source.revision,
        "folder": std::env::temp_dir().join(format!("orx-source-{run}")),
        "image": spec.docker_image,
        "command": spec.command,
        "environment": super::default_python_env(&spec.environment),
        "secrets": spec.secrets,
        "flavor": spec.flavor,
        "timeoutSeconds": spec.timeout_seconds,
        "labels": spec.labels,
    });
    let mut child = system::process::tokio_command(python)
        .arg("-c")
        .arg(format!("{}{SOURCE_LAUNCHER}", super::SOURCE_PY))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(fence) = fence {
        fence.record_child(&mut child).await?;
    }
    use tokio::io::AsyncWriteExt as _;
    child
        .stdin
        .take()
        .expect("piped stdin")
        .write_all(body.to_string().as_bytes())
        .await?;
    let output = child.wait_with_output().await?;
    if !output.status.success() {
        return Err(match serde_json::from_slice(&output.stdout) {
            Ok(failure) => launch_failure(namespace, failure),
            Err(_) => anyhow!(
                "The Hugging Face launcher failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        });
    }
    let value: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    let id = value["id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or_else(|| anyhow!("Hugging Face source launch returned no job id."))?;
    Ok(JobInfo {
        id: id.to_string(),
        status: JobStatus {
            stage: "SCHEDULING".to_string(),
            message: None,
        },
        started_at: None,
        finished_at: None,
    })
}

#[derive(Deserialize)]
struct LaunchFailure {
    failed: String,
    status: Option<u16>,
    message: String,
}

fn launch_failure(namespace: &str, failure: LaunchFailure) -> system::error::Error {
    let LaunchFailure {
        failed,
        status,
        message,
    } = failure;
    let text = match (failed.as_str(), status) {
        ("staging", Some(401 | 403)) => format!("{} ({message})", staging_forbidden(namespace)),
        ("staging", _) => format!(
            "Hugging Face could not stage the run's source in {namespace}/{STAGING_BUCKET}: {message}"
        ),
        ("job", Some(402)) => format!(
            "Hugging Face won't run jobs in {namespace} without billing ({message}). Add a \
             payment method or prepaid credit to {namespace} at \
             https://huggingface.co/settings/billing, or in the organization's billing settings, \
             then run the experiment again."
        ),
        ("job", Some(401 | 403)) => format!(
            "Your Hugging Face token can't run jobs in {namespace} ({message}). Give it the \
             job.write permission for {namespace} at https://huggingface.co/settings/tokens, then \
             run `orx compute test hf`."
        ),
        _ => format!("Hugging Face did not create the job in {namespace}: {message}"),
    };
    match status {
        Some(status) => super::Refused {
            status: Some(status),
            message: text,
        }
        .into(),
        None => anyhow!(text),
    }
}

/// `None` when HF answers 404, as it does both for a deleted job and for a namespace the token
/// can't see; [`unseen`] tells them apart.
pub async fn inspect_job(token: &str, namespace: &str, job_id: &str) -> Result<Option<JobInfo>> {
    let res = http()
        .get(format!("{}/api/jobs/{}/{}", endpoint(), namespace, job_id))
        .bearer_auth(token)
        .send()
        .await
        .map_err(|e| anyhow!("Could not reach Hugging Face: {e}"))?;
    if res.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let job: JobInfo = check(res, "job inspect").await?.json().await?;
    Ok(Some(job))
}

pub async fn job_usage(
    token: &str,
    namespace: &str,
    job_id: &str,
) -> Result<Option<orx_usage::MachineUsage>> {
    #[derive(Deserialize)]
    struct Sample {
        cpu_usage_pct: f64,
        cpu_millicores: Option<f64>,
        memory_used_bytes: u64,
        memory_total_bytes: u64,
        #[serde(default)]
        gpus: std::collections::BTreeMap<String, Gpu>,
    }
    #[derive(Deserialize)]
    struct Gpu {
        utilization: Option<f64>,
        memory_used_bytes: Option<u64>,
        memory_total_bytes: Option<u64>,
    }

    let res = http()
        .get(format!(
            "{}/api/jobs/{namespace}/{job_id}/metrics",
            endpoint()
        ))
        .bearer_auth(token)
        .send()
        .await
        .map_err(|e| anyhow!("Could not reach Hugging Face: {e}"))?;
    if matches!(res.status().as_u16(), 404 | 406) {
        return Ok(None);
    }
    let mut res = check(res, "job metrics").await?;
    let mut buf = String::new();
    let line = loop {
        let complete = buf
            .split_inclusive('\n')
            .filter(|line| line.ends_with('\n'))
            .find_map(|line| line.strip_prefix("data:"));
        if let Some(line) = complete {
            break line.trim().to_owned();
        }
        let chunk = tokio::time::timeout(Duration::from_secs(10), res.chunk())
            .await
            .map_err(|_| anyhow!("Hugging Face sent no job metrics within 10 seconds"))?
            .map_err(|e| anyhow!("Hugging Face's job metrics stream failed: {e}"))?;
        match chunk {
            Some(chunk) => buf.push_str(&String::from_utf8_lossy(&chunk)),
            None => return Ok(None),
        }
    };
    let sample: Sample = serde_json::from_str(&line)
        .map_err(|e| anyhow!("Unreadable Hugging Face job metrics ({e}): {line}"))?;
    let percent = |used: u64, total: u64| {
        if total == 0 {
            0.0
        } else {
            (used as f64 / total as f64 * 1000.0).round() / 10.0
        }
    };
    Ok(Some(orx_usage::MachineUsage {
        sampled_at: system::now_ms(),
        cpu_percent: sample.cpu_usage_pct.clamp(0.0, 100.0),
        cpu_cores: sample.cpu_millicores.map_or(1, |millicores| {
            (millicores / 1000.0).ceil().max(1.0) as usize
        }),
        mem_used_bytes: sample.memory_used_bytes.min(sample.memory_total_bytes),
        mem_total_bytes: sample.memory_total_bytes,
        mem_percent: percent(sample.memory_used_bytes, sample.memory_total_bytes),
        gpus: sample
            .gpus
            .into_values()
            .enumerate()
            .map(|(index, gpu)| orx_usage::GpuUsage {
                index: index as u32,
                name: String::new(),
                uuid: None,
                shared_memory: false,
                utilization: gpu.utilization,
                memory_used_bytes: gpu.memory_used_bytes,
                memory_total_bytes: gpu.memory_total_bytes,
                temperature_c: None,
                power_watts: None,
                power_limit_watts: None,
                processes: None,
            })
            .collect(),
        ..orx_usage::MachineUsage::default()
    }))
}

pub async fn cancel_job(token: &str, namespace: &str, job_id: &str) -> Result<bool> {
    let res = http()
        .post(format!(
            "{}/api/jobs/{}/{}/cancel",
            endpoint(),
            namespace,
            job_id
        ))
        .bearer_auth(token)
        .send()
        .await
        .map_err(|e| anyhow!("Could not reach Hugging Face: {e}"))?;
    if res.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(false);
    }
    check(res, "job cancel").await?;
    Ok(true)
}

/// HF serves a line longer than this as several events of exactly this many bytes, with no
/// marker on the pieces; a replay may split a line that the live stream sent whole.
const PARTIAL_EVENT: usize = 16 * 1024;

const RESUME_TAIL: usize = 100;

#[derive(Default, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LogResume {
    key: String,
    tied: u64,
}

struct Pass {
    tied: u64,
    caught_up: bool,
    continues: bool,
    line: Line,
}

#[derive(Clone, Copy, PartialEq)]
enum Line {
    Kept,
    Tied,
    Skipped,
    Untracked,
}

impl LogResume {
    fn admit<'a>(&mut self, pass: &mut Pass, key: Option<String>, event: &'a [u8]) -> &'a [u8] {
        if !pass.continues {
            pass.line = match key {
                None => Line::Untracked,
                Some(key) => match key.cmp(&self.key) {
                    Ordering::Less if pass.caught_up => Line::Untracked,
                    Ordering::Less => Line::Skipped,
                    Ordering::Equal if !pass.caught_up => Line::Tied,
                    Ordering::Equal => Line::Kept,
                    Ordering::Greater => {
                        self.key = key;
                        self.tied = 0;
                        Line::Kept
                    }
                },
            };
        }
        let fresh = match pass.line {
            Line::Skipped => &event[..0],
            Line::Tied => {
                let seen = pass.tied.min(event.len() as u64);
                pass.tied -= seen;
                &event[seen as usize..]
            }
            Line::Kept | Line::Untracked => event,
        };
        if !fresh.is_empty() && pass.line != Line::Untracked {
            pass.caught_up = true;
            self.tied += fresh.len() as u64;
        }
        fresh
    }
}

enum Ended {
    Closed,
    Idle,
    Gap,
}

pub async fn stream_logs(
    token: &str,
    namespace: &str,
    job_id: &str,
    resume: &mut LogResume,
    idle: Duration,
    sink: &mut (dyn FnMut(&[u8], &LogResume) + Send),
) -> Result<bool> {
    let mut tail = (!resume.key.is_empty()).then_some(RESUME_TAIL);
    loop {
        match stream_once(token, namespace, job_id, resume, tail, idle, sink).await? {
            Ended::Closed => return Ok(true),
            Ended::Idle => return Ok(false),
            Ended::Gap => tail = None,
        }
    }
}

async fn stream_once(
    token: &str,
    namespace: &str,
    job_id: &str,
    resume: &mut LogResume,
    tail: Option<usize>,
    idle: Duration,
    sink: &mut (dyn FnMut(&[u8], &LogResume) + Send),
) -> Result<Ended> {
    #[derive(Deserialize)]
    struct LogEvent {
        data: String,
        timestamp: Option<String>,
    }
    let mut request = http()
        .get(format!(
            "{}/api/jobs/{}/{}/logs",
            endpoint(),
            namespace,
            job_id
        ))
        .bearer_auth(token);
    if let Some(tail) = tail {
        request = request.query(&[("tail", tail)]);
    }
    let res = request
        .send()
        .await
        .map_err(|e| anyhow!("Could not reach Hugging Face: {e}"))?;
    let mut res = check(res, "log stream").await?;

    let mut pass = Pass {
        tied: resume.tied,
        caught_up: false,
        continues: false,
        line: Line::Kept,
    };
    let mut first = true;
    let mut deadline = tokio::time::Instant::now() + idle;
    let mut buf: Vec<u8> = Vec::new();
    loop {
        let chunk = match tokio::time::timeout_at(deadline, res.chunk()).await {
            Err(_) => return Ok(Ended::Idle),
            Ok(Err(e)) => return Err(anyhow!("Hugging Face log stream failed: {e}")),
            Ok(Ok(None)) => return Ok(Ended::Closed),
            Ok(Ok(Some(c))) => c,
        };
        buf.extend_from_slice(&chunk);
        let mut batch = Vec::new();
        while let Some(pos) = buf.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = buf.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&line);
            let Some(json) = line.trim_end().strip_prefix("data: ") else {
                continue;
            };
            let Ok(event) = serde_json::from_str::<LogEvent>(json) else {
                continue;
            };
            deadline = tokio::time::Instant::now() + idle;
            if event.data.starts_with("===== Job started") {
                continue;
            }
            let key = event
                .timestamp
                .as_deref()
                .and_then(super::kubernetes::sort_key);
            if std::mem::take(&mut first) && !resume.key.is_empty() {
                let reaches_back = key.as_ref().is_some_and(|key| *key < resume.key);
                if tail.is_some() && !reaches_back {
                    return Ok(Ended::Gap);
                }
                if key.as_ref().is_some_and(|key| *key > resume.key) {
                    eprintln!(
                        "orx up: Hugging Face job {job_id}: the log replay starts after the \
                         output already kept, so the lines between are missing"
                    );
                }
            }
            let mut bytes = event.data.into_bytes();
            let continued = bytes.len() == PARTIAL_EVENT;
            if !continued {
                bytes.push(b'\n');
            }
            batch.extend_from_slice(resume.admit(&mut pass, key, &bytes));
            pass.continues = continued;
        }
        if !batch.is_empty() {
            sink(&batch, resume);
        }
    }
}

pub fn parse_timeout(value: &str) -> Result<u64> {
    let v = value.trim();
    let (num, factor) = match v.chars().last() {
        Some('s') => (&v[..v.len() - 1], 1u64),
        Some('m') => (&v[..v.len() - 1], 60),
        Some('h') => (&v[..v.len() - 1], 3600),
        Some('d') => (&v[..v.len() - 1], 86_400),
        _ => (v, 1),
    };
    let n: u64 = num
        .parse()
        .map_err(|_| anyhow!("Bad --timeout '{value}': use e.g. 30m, 4h, 1d."))?;
    n.checked_mul(factor)
        .filter(|seconds| *seconds > 0)
        .ok_or_else(|| {
            anyhow!("Bad --timeout '{value}': use a positive duration that fits in seconds.")
        })
}

pub async fn find_run(token: &str, namespace: &str, run: &str) -> Result<Vec<JobInfo>> {
    let base = reqwest::Url::parse(&endpoint())?;
    let mut url = base.join(&format!("/api/jobs/{namespace}"))?;
    url.query_pairs_mut()
        .append_pair("labels", &format!("or_run={run}"));
    let mut visited = std::collections::HashSet::new();
    let mut found = Vec::new();
    loop {
        if url.origin() != base.origin() || !visited.insert(url.clone()) {
            return Err(anyhow!("Invalid HF pagination link"));
        }
        let response = check(
            http().get(url.clone()).bearer_auth(token).send().await?,
            "job lookup",
        )
        .await?;
        let next = response
            .headers()
            .get("link")
            .and_then(|header| header.to_str().ok())
            .and_then(|links| links.split(',').find(|link| link.contains("rel=\"next\"")))
            .map(|link| -> Result<reqwest::Url> {
                let target = link
                    .trim()
                    .strip_prefix('<')
                    .and_then(|link| link.split_once('>').map(|(target, _)| target))
                    .ok_or_else(|| anyhow!("Invalid HF pagination link"))?;
                Ok(url.join(target)?)
            })
            .transpose()?;
        let jobs: Vec<serde_json::Value> = response.json().await?;
        for job in jobs {
            if job["labels"]["or_run"].as_str() == Some(run) {
                found.push(serde_json::from_value(job)?);
            }
        }
        match next {
            Some(next) => url = next,
            None => return Ok(found),
        }
    }
}
