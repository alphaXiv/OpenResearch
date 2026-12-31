use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::Duration;

use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::json;

use system::error::{anyhow, Result};

const DEFAULT_ADDRESS: &str = "http://127.0.0.1:8265";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RaySettings {
    #[serde(default)]
    pub address: Option<String>,
    #[serde(flatten)]
    pub unknown: serde_json::Map<String, serde_json::Value>,
}

fn settings_path() -> std::path::PathBuf {
    system::paths::config_dir().join("ray.json")
}

pub fn load_settings() -> Result<Option<RaySettings>> {
    let raw = match std::fs::read_to_string(settings_path()) {
        Ok(raw) => raw,
        Err(_) => return Ok(None),
    };
    match serde_json::from_str::<RaySettings>(&raw) {
        Ok(s) => Ok(Some(s)),
        Err(e) => Err(anyhow!(
            "Unreadable {} ({}). Fix or delete it and reconfigure.",
            settings_path().display(),
            e
        )),
    }
}

pub fn save_settings(settings: &RaySettings) -> Result<()> {
    let path = settings_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let body = format!("{}\n", serde_json::to_string_pretty(settings)?);
    std::fs::write(&path, body)?;
    Ok(())
}

pub fn resolve_address(explicit: Option<&str>) -> String {
    match explicit.map(str::trim).filter(|s| !s.is_empty()) {
        Some(a) => a.trim_end_matches('/').to_string(),
        None => resolve_address_with_source().0,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddressSource {
    Settings,
    AstroaiEnv,
    RayEnv,
    Default,
}

pub fn resolve_address_with_source() -> (String, AddressSource) {
    let clean = |a: String| a.trim().trim_end_matches('/').to_string();
    let nonempty = |a: Option<String>| a.filter(|s| !s.trim().is_empty());
    if let Some(a) = nonempty(load_settings().ok().flatten().and_then(|s| s.address)) {
        return (clean(a), AddressSource::Settings);
    }
    if let Some(a) = nonempty(std::env::var("ASTROAI_RAY_JOBS_ADDRESS").ok()) {
        return (clean(a), AddressSource::AstroaiEnv);
    }
    if let Some(a) = nonempty(std::env::var("RAY_DASHBOARD_URL").ok()) {
        return (clean(a), AddressSource::RayEnv);
    }
    (DEFAULT_ADDRESS.to_string(), AddressSource::Default)
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RayResources {
    pub cpus: f64,
    pub gpus: f64,
    pub memory_bytes: Option<u64>,
}

impl Default for RayResources {
    fn default() -> Self {
        // cpus=0: do not reserve entrypoint CPUs (avoids Pending on small heads).
        Self {
            cpus: 0.0,
            gpus: 0.0,
            memory_bytes: None,
        }
    }
}

pub fn parse_flavor(flavor: Option<&str>) -> Result<RayResources> {
    let Some(raw) = flavor.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(RayResources::default());
    };
    let mut out = RayResources::default();
    for part in raw.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let (key, val) = match part.split_once(':') {
            Some((k, v)) => (k.trim().to_ascii_lowercase(), Some(v.trim())),
            None => (part.to_ascii_lowercase(), None),
        };
        match key.as_str() {
            "cpu" | "cpus" => {
                out.cpus = match val {
                    None | Some("") => 1.0,
                    Some(v) => v.parse::<f64>().map_err(|_| {
                        anyhow!("Invalid Ray flavor CPU count in {raw:?} (got {v:?})")
                    })?,
                };
            }
            "gpu" | "gpus" => {
                out.gpus = match val {
                    None | Some("") => 1.0,
                    Some(v) => v.parse::<f64>().map_err(|_| {
                        anyhow!("Invalid Ray flavor GPU count in {raw:?} (got {v:?})")
                    })?,
                };
            }
            "mem" | "memory" => {
                let v = val.ok_or_else(|| {
                    anyhow!("Ray flavor memory needs a size, e.g. mem:8GiB (got {raw:?})")
                })?;
                out.memory_bytes = Some(parse_memory(v)?);
            }
            other => {
                return Err(anyhow!(
                    "Unknown Ray flavor token {other:?} in {raw:?}. \
                     Use cpu[:N], gpu[:N], and/or mem:<size> (e.g. gpu:1,cpu:4,mem:8GiB)."
                ));
            }
        }
    }
    if !(out.cpus.is_finite() && out.cpus >= 0.0 && out.gpus.is_finite() && out.gpus >= 0.0) {
        return Err(anyhow!("Ray flavor cpus/gpus must be non-negative numbers"));
    }
    Ok(out)
}

fn parse_memory(value: &str) -> Result<u64> {
    let value = value.trim();
    let digits: String = value
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let unit: String = value[digits.len()..].trim().to_ascii_lowercase();
    let amount: f64 = digits
        .parse()
        .map_err(|_| anyhow!("Invalid memory size {value:?}"))?;
    let factor: f64 = match unit.as_str() {
        "" | "b" => 1.0,
        "k" | "kb" => 1000.0,
        "ki" | "kib" => 1024.0,
        "m" | "mb" => 1000f64.powi(2),
        "mi" | "mib" => 1024f64.powi(2),
        "g" | "gb" => 1000f64.powi(3),
        "gi" | "gib" => 1024f64.powi(3),
        "t" | "tb" => 1000f64.powi(4),
        "ti" | "tib" => 1024f64.powi(4),
        _ => {
            return Err(anyhow!(
                "Unknown memory unit in {value:?} (try 8GiB or 512MiB)"
            ))
        }
    };
    let nbytes = (amount * factor) as u64;
    if nbytes == 0 {
        return Err(anyhow!("memory must be positive"));
    }
    Ok(nbytes)
}

fn http() -> &'static Client {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        system::net::remote_client()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(120))
            .build()
            .expect("reqwest client")
    })
}

async fn check(res: reqwest::Response, what: &str) -> Result<reqwest::Response> {
    let status = res.status();
    if status.is_success() {
        return Ok(res);
    }
    if matches!(status.as_u16(), 401 | 403) {
        res.error_for_status_ref().map_err(|error| {
            anyhow!(error).context(format!("Ray Jobs {what} rejected access (HTTP {status})"))
        })?;
    }
    let body = res.text().await.unwrap_or_default();
    Err(anyhow!(
        "Ray Jobs {} failed ({}): {}",
        what,
        status.as_u16(),
        body
    ))
}

pub async fn preflight(address: &str) -> Result<Option<String>> {
    let res = http()
        .get(format!("{address}/api/version"))
        .send()
        .await
        .map_err(|e| anyhow!("Could not reach Ray Jobs at {address}: {e}"))?;
    let res = check(res, "preflight").await?;
    let body: serde_json::Value = res.json().await.unwrap_or(json!({}));
    Ok(body
        .get("ray_version")
        .and_then(|v| v.as_str())
        .map(std::string::ToString::to_string))
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct JobSubmission {
    pub entrypoint: String,
    pub submission_id: String,
    pub resources: RayResources,
    #[serde(default)]
    pub env: HashMap<String, String>,
    pub metadata: HashMap<String, String>,
    pub working_dir: Option<String>,
}

#[derive(Debug, Clone)]
pub struct JobInfo {
    pub stage: String,
    pub message: Option<String>,
    pub exit_code: Option<i32>,
}

#[derive(Debug, Deserialize)]
struct RawJobStatus {
    #[serde(default)]
    start_time: Option<i64>,
    #[serde(default)]
    end_time: Option<i64>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    message: Option<String>,
    driver_exit_code: Option<i32>,
}

fn map_ray_status(raw: &str) -> String {
    match raw.to_ascii_uppercase().as_str() {
        "PENDING" => "SCHEDULING".into(),
        "RUNNING" => "RUNNING".into(),
        "SUCCEEDED" | "COMPLETED" => "COMPLETED".into(),
        "FAILED" | "ERROR" => "ERROR".into(),
        "STOPPED" | "STOPPING" | "CANCELLED" | "CANCELED" => "CANCELED".into(),
        other => other.to_string(),
    }
}

pub async fn run_job(address: &str, spec: &JobSubmission) -> Result<()> {
    let env = super::default_python_env(&spec.env);
    let mut runtime_env = json!({ "env_vars": env });
    if let Some(working_dir) = &spec.working_dir {
        runtime_env["working_dir"] = json!(working_dir);
    }
    let mut body = json!({
        "entrypoint": spec.entrypoint,
        "submission_id": spec.submission_id,
        "runtime_env": runtime_env,
        "metadata": spec.metadata,
        "entrypoint_num_cpus": spec.resources.cpus,
        "entrypoint_num_gpus": spec.resources.gpus,
    });
    if let Some(mem) = spec.resources.memory_bytes {
        body["entrypoint_memory"] = json!(mem);
    }
    let res = http()
        .post(format!("{address}/api/jobs/"))
        .json(&body)
        .send()
        .await
        .map_err(|e| anyhow!("Could not reach Ray Jobs at {address}: {e}"))?;
    let status = res.status();
    if status.is_success() {
        return Ok(());
    }
    let body = res.text().await.unwrap_or_default();
    // Ray answers a reused submission ID with an error, though that job runs.
    let known = inspect_job(address, &spec.submission_id).await?;
    if known.stage != "GONE" {
        return Ok(());
    }
    Err(super::Refused {
        status: Some(status.as_u16()),
        message: format!(
            "Ray Jobs at {address} refused the job (HTTP {}): {body}",
            status.as_u16()
        ),
    }
    .into())
}

pub async fn stage_working_dir(address: &str, source: &crate::CommitSource) -> Result<String> {
    let name = format!("_ray_pkg_{}.zip", source.commit_sha);
    let url = format!("{address}/api/packages/gcs/{name}");
    let existing = http()
        .get(&url)
        .send()
        .await
        .map_err(|e| anyhow!("Could not query Ray source package at {address}: {e}"))?;
    if existing.status() != reqwest::StatusCode::OK {
        if existing.status() != reqwest::StatusCode::NOT_FOUND {
            check(existing, "source package lookup").await?;
        }
        let chunks =
            futures::stream::try_unfold(source.start_git_archive("zip")?, |mut archive| async {
                let chunk = archive.next_chunk().await?;
                Ok::<_, system::error::Error>((!chunk.is_empty()).then_some((chunk, archive)))
            });
        let uploaded = http()
            .put(&url)
            .body(reqwest::Body::wrap_stream(chunks))
            .send()
            .await
            .map_err(|e| anyhow!("Could not upload Ray source package at {address}: {e}"))?;
        check(uploaded, "source package upload").await?;
    }
    Ok(format!("gcs://{name}"))
}

pub async fn inspect_job(address: &str, submission_id: &str) -> Result<JobInfo> {
    Ok(inspect_job_with_times(address, submission_id).await?.0)
}

pub(crate) async fn inspect_job_with_times(
    address: &str,
    submission_id: &str,
) -> Result<(JobInfo, Option<i64>, Option<i64>)> {
    let res = http()
        .get(format!("{address}/api/jobs/{submission_id}"))
        .send()
        .await
        .map_err(|e| anyhow!("Could not reach Ray Jobs at {address}: {e}"))?;
    if res.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok((
            JobInfo {
                stage: "GONE".to_string(),
                message: None,
                exit_code: None,
            },
            None,
            None,
        ));
    }
    let raw: RawJobStatus = check(res, "job inspect").await?.json().await?;
    let status = raw.status.unwrap_or_else(|| "PENDING".into());
    Ok((
        JobInfo {
            stage: map_ray_status(&status),
            message: raw.message,
            exit_code: raw.driver_exit_code,
        },
        raw.start_time,
        raw.end_time,
    ))
}

pub async fn node_usage(address: &str) -> Result<Vec<supervisor_shared::usage::MachineUsage>> {
    #[derive(Deserialize)]
    struct Reply {
        data: Data,
    }
    #[derive(Deserialize)]
    struct Data {
        summary: Vec<Node>,
    }
    #[derive(Deserialize)]
    struct Node {
        hostname: Option<String>,
        cpu: Option<f64>,
        cpus: Option<(usize, usize)>,
        mem: Option<(u64, u64, f64, u64)>,
        #[serde(default)]
        disk: HashMap<String, Disk>,
        #[serde(default)]
        gpus: Vec<Gpu>,
        #[serde(default)]
        raylet: Raylet,
    }
    #[derive(Deserialize)]
    struct Disk {
        total: u64,
        used: u64,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Gpu {
        index: u32,
        name: Option<String>,
        uuid: Option<String>,
        #[serde(alias = "utilization_gpu")]
        utilization_gpu: Option<f64>,
        #[serde(alias = "memory_used")]
        memory_used: Option<f64>,
        #[serde(alias = "memory_total")]
        memory_total: Option<f64>,
    }
    #[derive(Deserialize, Default)]
    struct Raylet {
        state: Option<String>,
    }
    const MIB: f64 = 1024.0 * 1024.0;

    let res = http()
        .get(format!("{address}/nodes"))
        .query(&[("view", "summary")])
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .map_err(|e| anyhow!("Could not reach the Ray dashboard at {address}: {e}"))?;
    let reply: Reply = check(res, "node summary").await?.json().await?;
    Ok(reply
        .data
        .summary
        .into_iter()
        .filter(|node| node.raylet.state.as_deref() != Some("DEAD"))
        .map(|node| {
            let (total, available, _, _) = node.mem.unwrap_or_default();
            let used = total.saturating_sub(available);
            let disk = node.disk.get("/");
            supervisor_shared::usage::MachineUsage {
                sampled_at: system::now_ms(),
                hostname: node.hostname,
                cpu_percent: node.cpu.unwrap_or(0.0).clamp(0.0, 100.0),
                cpu_cores: node.cpus.map_or(1, |(logical, _)| logical.max(1)),
                mem_used_bytes: used,
                mem_total_bytes: total,
                mem_percent: if total == 0 {
                    0.0
                } else {
                    (used as f64 / total as f64 * 1000.0).round() / 10.0
                },
                disk_used_bytes: disk.map(|disk| disk.used),
                disk_total_bytes: disk.map(|disk| disk.total),
                gpus: node
                    .gpus
                    .into_iter()
                    .map(|gpu| supervisor_shared::usage::GpuUsage {
                        index: gpu.index,
                        name: gpu.name.unwrap_or_default(),
                        uuid: gpu.uuid,
                        shared_memory: false,
                        utilization: gpu.utilization_gpu,
                        memory_used_bytes: gpu.memory_used.map(|mib| (mib * MIB) as u64),
                        memory_total_bytes: gpu.memory_total.map(|mib| (mib * MIB) as u64),
                        temperature_c: None,
                        power_watts: None,
                        power_limit_watts: None,
                        processes: None,
                    })
                    .collect(),
                ..supervisor_shared::usage::MachineUsage::default()
            }
        })
        .collect())
}

pub async fn stop_job(address: &str, submission_id: &str) -> Result<()> {
    let res = http()
        .post(format!("{address}/api/jobs/{submission_id}/stop"))
        .send()
        .await
        .map_err(|e| anyhow!("Could not reach Ray Jobs at {address}: {e}"))?;
    if res.status() != reqwest::StatusCode::NOT_FOUND {
        check(res, "job stop").await?;
    }
    Ok(())
}

pub async fn fetch_logs(address: &str, submission_id: &str) -> Result<String> {
    let res = http()
        .get(format!("{address}/api/jobs/{submission_id}/logs"))
        .send()
        .await
        .map_err(|e| anyhow!("Could not reach Ray Jobs at {address}: {e}"))?;
    let res = check(res, "job logs").await?;
    let ct = res
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ct.contains("json") {
        let body: serde_json::Value = res.json().await?;
        Ok(body
            .get("logs")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string())
    } else {
        Ok(res.text().await.unwrap_or_default())
    }
}
