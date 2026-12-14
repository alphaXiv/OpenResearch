use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::synced_env_var;

pub const SERVER_URL: &str = "TRACKIO_SERVER_URL";
pub const SPACE_ID: &str = "TRACKIO_SPACE_ID";
pub const PROJECT: &str = "TRACKIO_PROJECT";
pub const WRITE_TOKEN: &str = "TRACKIO_WRITE_TOKEN";
const DIR: &str = "TRACKIO_DIR";
const LOCAL_REQUIREMENT: &str = "trackio>=0.43,<1";

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(rename = "TrackioTarget")]
pub enum Target {
    Space(String),
    Server(String),
    Local,
}

pub fn target(env: &HashMap<String, String>) -> Target {
    if let Some(id) = env.get(SPACE_ID) {
        return Target::Space(id.clone());
    }
    match env.get(SERVER_URL).and_then(|url| base_url(url)) {
        Some(url) => Target::Server(url),
        None => Target::Local,
    }
}

pub struct ProjectTracker {
    pub name: String,
    pub target: Target,
    hf_token: Option<String>,
}

pub fn project_for(
    store: &crate::store::Store,
    project: super::model::LocalProject,
) -> crate::error::Result<ProjectTracker> {
    let variables = store.project_env(&project.id)?;
    let hf_token = variables
        .iter()
        .find(|var| var.key == "HF_TOKEN")
        .map(|var| var.value.clone());
    let mut saved = crate::config::merge_saved_env(variables);
    Ok(ProjectTracker {
        name: saved.remove(PROJECT).unwrap_or(project.slug),
        target: target(&saved),
        hf_token,
    })
}

pub fn plain_value(key: &str, value: &str) -> Option<String> {
    match key {
        SERVER_URL => {
            base_url(value).or_else(|| (!value.contains(['?', '@'])).then(|| value.to_string()))
        }
        SPACE_ID | PROJECT => Some(value.to_string()),
        _ => None,
    }
}

fn base_url(raw: &str) -> Option<String> {
    let mut url = reqwest::Url::parse(raw.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return None;
    }
    url.set_query(None);
    url.set_fragment(None);
    url.set_username("").ok()?;
    url.set_password(None).ok()?;
    Some(url.as_str().trim_end_matches('/').to_string())
}

pub fn is_local_only(url: &str) -> bool {
    crate::local::local_models::is_loopback_url(url)
        || reqwest::Url::parse(url).is_ok_and(|url| {
            url.host_str()
                .and_then(|host| {
                    host.trim_matches(['[', ']'])
                        .parse::<std::net::IpAddr>()
                        .ok()
                })
                .is_some_and(|ip| ip.is_unspecified())
        })
}

pub fn local_dir() -> Option<PathBuf> {
    let saved_or_env = |key: &str| {
        synced_env_var(key)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| crate::config::env_path(key))
    };
    if let Some(dir) = saved_or_env(DIR) {
        return Some(dir);
    }
    let hf_home = saved_or_env("HF_HOME").or_else(|| {
        saved_or_env("XDG_CACHE_HOME")
            .or_else(|| crate::config::home_dir().map(|home| home.join(".cache")))
            .map(|cache| cache.join("huggingface"))
    })?;
    Some(hf_home.join("trackio"))
}

pub fn local_run_env(env: &HashMap<String, String>) -> Option<(String, String)> {
    if !matches!(target(env), Target::Local) {
        return None;
    }
    Some((DIR.to_string(), local_dir()?.to_string_lossy().into_owned()))
}

pub fn used_locally() -> bool {
    local_dir()
        .and_then(|dir| std::fs::read_dir(dir).ok())
        .is_some_and(|entries| {
            entries
                .flatten()
                .any(|entry| entry.path().extension().is_some_and(|ext| ext == "db"))
        })
}

fn canonical_project_name(project: &str) -> String {
    let safe: String = project
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
        .collect();
    if safe.is_empty() {
        "default".to_string()
    } else {
        safe
    }
}

fn has_local_project(project: &str) -> bool {
    local_dir().is_some_and(|dir| {
        dir.join(format!("{}.db", canonical_project_name(project)))
            .is_file()
    })
}

fn hf_api() -> String {
    format!("{}/api", crate::jobs::huggingface::endpoint())
}

/// No redirects: tokens must only ever reach the host they were sent to.
fn client(base: &str) -> Result<reqwest::Client, String> {
    let builder = if is_local_only(base) {
        crate::net::remote_client().no_proxy()
    } else {
        crate::net::remote_client()
    };
    builder
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|error| error.to_string())
}

async fn version(
    client: &reqwest::Client,
    base: &str,
    bearer: Option<&str>,
) -> Result<String, String> {
    let mut req = client.get(format!("{base}/version"));
    if let Some(token) = bearer {
        req = req.bearer_auth(token);
    }
    let res = req
        .send()
        .await
        .map_err(|error| format!("Could not reach {base}: {}", error.without_url()))?;
    if !res.status().is_success() {
        return Err(format!(
            "{base}/version answered {}; is this a Trackio server?",
            res.status()
        ));
    }
    res.json::<Value>()
        .await
        .ok()
        .and_then(|body| body["version"].as_str().map(str::to_string))
        .ok_or_else(|| format!("{base}/version did not identify a Trackio server"))
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(rename = "TrackioPreflight")]
pub struct Preflight {
    pub reachable: bool,
    pub version: Option<String>,
    pub write_access: Option<bool>,
    pub error: Option<String>,
    pub space_stage: Option<String>,
}

impl Preflight {
    fn failed(error: String) -> Self {
        Self {
            reachable: false,
            version: None,
            write_access: None,
            error: Some(error),
            space_stage: None,
        }
    }
}

pub async fn check() -> Result<Preflight, String> {
    let saved = crate::config::list_synced_env().into_iter().collect();
    match target(&saved) {
        Target::Space(id) => Ok(space_preflight(&id).await),
        Target::Server(base) => {
            Ok(preflight(&base, saved.get(WRITE_TOKEN).map(String::as_str)).await)
        }
        Target::Local => Err(format!("Save {SPACE_ID} or an http(s) {SERVER_URL} first.")),
    }
}

async fn preflight(base: &str, token: Option<&str>) -> Preflight {
    let client = match client(base) {
        Ok(client) => client,
        Err(error) => return Preflight::failed(error),
    };
    let version = match version(&client, base, None).await {
        Ok(version) => version,
        Err(error) => return Preflight::failed(error),
    };
    let reachable = |write_access, error| Preflight {
        reachable: true,
        version: Some(version.clone()),
        write_access,
        error,
        space_stage: None,
    };
    let Some(token) = token else {
        return reachable(None, None);
    };
    let check = async {
        let res = client
            .post(format!("{base}/api/get_run_mutation_status"))
            .header("X-Trackio-Write-Token", token)
            .json(&json!({}))
            .send()
            .await
            .map_err(|error| error.without_url().to_string())?;
        if !res.status().is_success() {
            return Err(format!("it answered {}", res.status()));
        }
        res.json::<Value>()
            .await
            .ok()
            .and_then(|body| body["data"]["allowed"].as_bool())
            .ok_or_else(|| "its answer had no `allowed` field".to_string())
    };
    match check.await {
        Ok(allowed) => reachable(Some(allowed), None),
        Err(error) => reachable(
            None,
            Some(format!("Could not check the write token: {error}")),
        ),
    }
}

#[derive(Clone)]
struct Space {
    repo: String,
    host: String,
    stage: Option<String>,
    private: bool,
}

async fn space_repo(id: &str, token: Option<&str>) -> Result<String, String> {
    let id = id.trim();
    let valid = |part: &str| {
        !part.is_empty()
            && !part.starts_with('.')
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    match id.split_once('/') {
        Some((owner, name)) if valid(owner) && valid(name) => Ok(id.to_string()),
        None if valid(id) => {
            let token = token.ok_or_else(|| {
                format!("{SPACE_ID} has no owner and no Hugging Face token is set; use owner/name")
            })?;
            let owner = crate::jobs::huggingface::whoami(token)
                .await
                .map_err(|error| error.to_string())?;
            Ok(format!("{owner}/{id}"))
        }
        _ => Err(format!("{SPACE_ID} must look like owner/name, not {id:?}")),
    }
}

fn space_host(raw: &str) -> Option<String> {
    let url = reqwest::Url::parse(raw).ok()?;
    let host = url.host_str()?;
    (url.scheme() == "https" && host.ends_with(".hf.space")).then(|| format!("https://{host}"))
}

async fn space(id: &str, token: Option<&str>) -> Result<Option<Space>, String> {
    let repo = space_repo(id, token).await?;
    let api = hf_api();
    let mut req = client(&api)?.get(format!("{api}/spaces/{repo}"));
    if let Some(token) = token {
        req = req.bearer_auth(token);
    }
    let res = req
        .send()
        .await
        .map_err(|error| format!("Could not reach Hugging Face: {}", error.without_url()))?;
    match res.status().as_u16() {
        404 => return Ok(None),
        401 if token.is_none() => return Ok(None),
        401 => return Err("Hugging Face rejected HF_TOKEN; save a current token.".to_string()),
        300..=399 => {
            return Err(format!(
                "Space {repo} moved on Hugging Face; update {SPACE_ID}."
            ))
        }
        _ if !res.status().is_success() => {
            return Err(format!(
                "Hugging Face answered {} for Space {repo}",
                res.status()
            ))
        }
        _ => {}
    }
    let body: Value = res
        .json()
        .await
        .map_err(|error| error.without_url().to_string())?;
    let host = body["host"]
        .as_str()
        .and_then(space_host)
        .ok_or_else(|| format!("Space {repo} has no hf.space address"))?;
    Ok(Some(Space {
        repo,
        host,
        stage: body["runtime"]["stage"].as_str().map(str::to_string),
        private: body["private"].as_bool().unwrap_or(false),
    }))
}

fn token_key(token: Option<&str>) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    token.hash(&mut hasher);
    hasher.finish()
}

const SPACE_REUSE: Duration = Duration::from_secs(60);
const MISSING_SPACE_REUSE: Duration = Duration::from_secs(10);

async fn cached_space(id: &str, token: Option<&str>) -> Result<Option<Space>, String> {
    type Spaces = Mutex<HashMap<(String, u64), (Result<Option<Space>, String>, Instant)>>;
    static SPACES: OnceLock<Spaces> = OnceLock::new();
    let key = (id.to_string(), token_key(token));
    let spaces = SPACES.get_or_init(Mutex::default);
    if let Some((space, at)) = spaces.lock().unwrap().get(&key) {
        let reuse = if matches!(space, Ok(None)) {
            MISSING_SPACE_REUSE
        } else {
            SPACE_REUSE
        };
        if at.elapsed() < reuse {
            return space.clone();
        }
    }
    let space = space(id, token).await;
    spaces
        .lock()
        .unwrap()
        .insert(key, (space.clone(), Instant::now()));
    space
}

const SPACE_SIGN_REUSE: Duration = Duration::from_secs(12 * 3600);

/// Hugging Face's read-only JWT for one Space: a private Space's browser URLs need it as `__sign`,
/// as the Space page on huggingface.co does, or they 404 even for a signed-in owner.
async fn space_sign(repo: &str, token: &str) -> Result<String, String> {
    type Signs = Mutex<HashMap<(String, u64), (String, Instant)>>;
    static SIGNS: OnceLock<Signs> = OnceLock::new();
    let key = (repo.to_string(), token_key(Some(token)));
    let signs = SIGNS.get_or_init(Mutex::default);
    if let Some((sign, at)) = signs.lock().unwrap().get(&key) {
        if at.elapsed() < SPACE_SIGN_REUSE {
            return Ok(sign.clone());
        }
    }
    let api = hf_api();
    let res = client(&api)?
        .get(format!("{api}/spaces/{repo}/jwt"))
        .bearer_auth(token)
        .send()
        .await
        .map_err(|error| format!("Could not reach Hugging Face: {}", error.without_url()))?;
    if !res.status().is_success() {
        return Err(format!(
            "Hugging Face answered {} when signing Space {repo}'s dashboard link",
            res.status()
        ));
    }
    let body: Value = res
        .json()
        .await
        .map_err(|error| error.without_url().to_string())?;
    let sign = body["token"]
        .as_str()
        .ok_or_else(|| format!("Hugging Face did not sign Space {repo}'s dashboard link"))?
        .to_string();
    signs
        .lock()
        .unwrap()
        .insert(key, (sign.clone(), Instant::now()));
    Ok(sign)
}

async fn space_preflight(id: &str) -> Preflight {
    let token = crate::jobs::huggingface::resolve_token().ok();
    let space = match space(id, token.as_deref()).await {
        Ok(Some(space)) => space,
        Ok(None) => {
            return Preflight::failed(format!(
                "Space {id} does not exist yet, or HF_TOKEN cannot see it. Trackio creates it on the first logged run."
            ))
        }
        Err(error) => return Preflight::failed(error),
    };
    let write_access = match token.as_deref() {
        Some(token) => space_write_access(&space.repo, token).await,
        None => None,
    };
    let bearer = token.as_deref().filter(|_| space.private);
    let (version, error) = match client(&space.host) {
        Ok(client) => match version(&client, &space.host, bearer).await {
            Ok(version) => (Some(version), None),
            Err(error) => (None, Some(error)),
        },
        Err(error) => (None, Some(error)),
    };
    Preflight {
        reachable: version.is_some(),
        version,
        write_access,
        error,
        space_stage: space.stage,
    }
}

async fn space_write_access(repo: &str, token: &str) -> Option<bool> {
    let api = hf_api();
    let res = client(&api)
        .ok()?
        .get(format!("{api}/spaces/{repo}/auth-check/write"))
        .bearer_auth(token)
        .send()
        .await
        .ok()?;
    match res.status().as_u16() {
        200..=299 => Some(true),
        401 | 403 => Some(false),
        _ => None,
    }
}

async fn call(base: &str, bearer: Option<&str>, name: &str, body: Value) -> Result<Value, String> {
    let mut req = client(base)?.post(format!("{base}/api/{name}")).json(&body);
    if let Some(token) = bearer {
        req = req.bearer_auth(token);
    }
    let res = req
        .send()
        .await
        .map_err(|error| format!("Could not reach {base}: {}", error.without_url()))?;
    let status = res.status();
    let body: Value = res.json().await.unwrap_or_default();
    if !status.is_success() {
        let detail = body["error"]
            .as_str()
            .map(|e| format!(": {e}"))
            .unwrap_or_default();
        return Err(format!("{base} answered {status} to {name}{detail}"));
    }
    match body.get("data") {
        Some(data) => Ok(data.clone()),
        None => Err(format!("{base} sent no data for {name}")),
    }
}

async fn run_names(base: &str, project: &str, bearer: Option<&str>) -> Result<Vec<String>, String> {
    let data = call(
        base,
        bearer,
        "get_runs_for_project",
        json!({ "project": project }),
    )
    .await?;
    let runs = data
        .as_array()
        .ok_or_else(|| format!("{base} did not list the project's runs"))?;
    Ok(runs
        .iter()
        .flat_map(|run| [run["id"].as_str(), run["name"].as_str()])
        .flatten()
        .map(str::to_string)
        .collect())
}

struct Dashboard {
    base: String,
    bearer: Option<String>,
    private_repo: Option<String>,
}

async fn dashboard(
    local: &Arc<LocalServer>,
    project: &ProjectTracker,
) -> Result<Option<Dashboard>, String> {
    match &project.target {
        Target::Space(id) => {
            let token = project
                .hf_token
                .clone()
                .or_else(|| crate::jobs::huggingface::resolve_token().ok());
            let Some(space) = cached_space(id, token.as_deref()).await? else {
                return Ok(None);
            };
            Ok(Some(Dashboard {
                base: space.host,
                bearer: token.filter(|_| space.private),
                private_repo: space.private.then_some(space.repo),
            }))
        }
        Target::Server(base) => Ok(Some(Dashboard {
            base: base.clone(),
            bearer: None,
            private_repo: None,
        })),
        Target::Local if has_local_project(&project.name) => Ok(Some(Dashboard {
            base: local.url().await?,
            bearer: None,
            private_repo: None,
        })),
        Target::Local => Ok(None),
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(rename = "TrackioRuns")]
pub struct ProjectRuns {
    pub dashboard_url: Option<String>,
    pub project: String,
    pub runs: Vec<String>,
    pub dashboard_sign: Option<String>,
}

pub async fn project_runs(
    local: &Arc<LocalServer>,
    project: ProjectTracker,
) -> Result<ProjectRuns, String> {
    let Some(dashboard) = dashboard(local, &project).await? else {
        return Ok(ProjectRuns {
            dashboard_url: None,
            project: project.name,
            runs: Vec::new(),
            dashboard_sign: None,
        });
    };
    let dashboard_sign = match (&dashboard.private_repo, dashboard.bearer.as_deref()) {
        (Some(repo), Some(token)) => Some(space_sign(repo, token).await?),
        _ => None,
    };
    let runs = run_names(&dashboard.base, &project.name, dashboard.bearer.as_deref()).await?;
    Ok(ProjectRuns {
        dashboard_url: Some(dashboard.base),
        project: project.name,
        runs,
        dashboard_sign,
    })
}

const STATS_POINTS: usize = 2000;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, schemars::JsonSchema)]
#[schemars(rename = "TrackioPoint")]
pub struct Point {
    pub step: i64,
    pub value: f64,
}

#[derive(Serialize, Deserialize, Debug, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(rename = "TrackioMetric")]
pub struct MetricSummary {
    pub name: String,
    pub points: usize,
    pub first: Point,
    pub last: Point,
    pub min: Point,
    pub max: Point,
    pub tail_mean: f64,
    pub series: Vec<Point>,
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(rename = "TrackioRunMetrics")]
pub struct RunMetrics {
    pub run: String,
    pub project: String,
    pub dashboard_url: Option<String>,
    pub logged_steps: Option<u64>,
    pub last_step: Option<i64>,
    pub group: Option<String>,
    pub config: Option<serde_json::Map<String, Value>>,
    pub alerts: Vec<Value>,
    pub metrics: Vec<MetricSummary>,
    pub other_metrics: Vec<String>,
    pub errors: Vec<String>,
}

fn summarize(name: &str, rows: &[Value], series_points: usize) -> Option<MetricSummary> {
    let values: Vec<Point> = rows
        .iter()
        .filter_map(|row| {
            let value = row["value"].as_f64().filter(|value| value.is_finite())?;
            let step = row["step"]
                .as_i64()
                .or_else(|| row["step"].as_f64().map(|step| step as i64))?;
            Some(Point { step, value })
        })
        .collect();
    let first = *values.first()?;
    let last = *values.last()?;
    let by_value = |a: &&Point, b: &&Point| a.value.total_cmp(&b.value);
    let min = *values.iter().min_by(by_value)?;
    let max = *values.iter().max_by(by_value)?;
    let tail = &values[values.len() - values.len().div_ceil(10)..];
    let tail_mean = tail.iter().map(|point| point.value).sum::<f64>() / tail.len() as f64;
    let series = if values.len() <= series_points.max(2) {
        values.clone()
    } else {
        let end = values.len() - 1;
        let picks = series_points.max(2) - 1;
        let mut indices: Vec<usize> = (0..=picks).map(|i| (i * end + picks / 2) / picks).collect();
        indices.dedup();
        indices.into_iter().map(|i| values[i]).collect()
    };
    Some(MetricSummary {
        name: name.to_string(),
        points: values.len(),
        first,
        last,
        min,
        max,
        tail_mean,
        series,
    })
}

pub async fn run_metrics(
    local: &Arc<LocalServer>,
    project: &ProjectTracker,
    run: String,
    filters: &[String],
    series_points: usize,
) -> RunMetrics {
    let mut out = RunMetrics {
        run,
        project: project.name.clone(),
        dashboard_url: None,
        logged_steps: None,
        last_step: None,
        group: None,
        config: None,
        alerts: Vec::new(),
        metrics: Vec::new(),
        other_metrics: Vec::new(),
        errors: Vec::new(),
    };
    let dashboard = match dashboard(local, project).await {
        Ok(Some(dashboard)) => dashboard,
        Ok(None) => return out,
        Err(error) => {
            out.errors.push(error);
            return out;
        }
    };
    let (base, bearer) = (dashboard.base.as_str(), dashboard.bearer.as_deref());
    out.dashboard_url = Some(base.to_string());
    let target = json!({ "project": out.project, "run": out.run });
    let summary = match call(base, bearer, "get_run_summary", target.clone()).await {
        Ok(summary) => summary,
        Err(error) => {
            out.errors.push(error);
            return out;
        }
    };
    let logged = summary["num_logs"].as_u64().unwrap_or(0);
    if logged == 0 {
        return out;
    }
    out.logged_steps = Some(logged);
    out.last_step = summary["last_step"].as_i64();
    if let Some(config) = summary["config"].as_object() {
        out.group = config
            .get("_Group")
            .and_then(Value::as_str)
            .map(str::to_string);
        out.config = Some(
            config
                .iter()
                .filter(|(key, _)| !key.starts_with('_'))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        );
    }
    match call(base, bearer, "get_alerts", target.clone()).await {
        Ok(alerts) => out.alerts = alerts.as_array().cloned().unwrap_or_default(),
        Err(error) => out.errors.push(format!("alerts: {error}")),
    }
    let names = summary["metrics"].as_array().cloned().unwrap_or_default();
    let wanted = names.iter().filter_map(Value::as_str).filter(|name| {
        filters.is_empty()
            || filters
                .iter()
                .any(|filter| name.to_lowercase().contains(&filter.to_lowercase()))
    });
    for name in wanted {
        let rows = call(
            base,
            bearer,
            "get_metric_values",
            json!({ "project": out.project, "run": out.run, "metric_name": name, "max_points": STATS_POINTS }),
        )
        .await;
        match rows {
            Ok(rows) => match summarize(
                name,
                rows.as_array().map(Vec::as_slice).unwrap_or_default(),
                series_points,
            ) {
                Some(summary) => out.metrics.push(summary),
                None => out.other_metrics.push(name.to_string()),
            },
            Err(error) => out.errors.push(format!("{name}: {error}")),
        }
    }
    out
}

#[derive(Default)]
pub struct LocalServer {
    state: Mutex<LocalState>,
}

type Started = Option<Result<String, String>>;

#[derive(Default)]
enum LocalState {
    #[default]
    Idle,
    Starting(tokio::sync::watch::Receiver<Started>),
    Running {
        child: Box<LocalChild>,
        url: String,
    },
    Failed {
        at: Instant,
        error: String,
    },
}

struct LocalChild(tokio::process::Child);

impl Drop for LocalChild {
    fn drop(&mut self) {
        crate::local::chat::kill_shell_group(self.0.id());
    }
}

const LOCAL_RETRY_AFTER: Duration = Duration::from_secs(60);
const LOCAL_START_TIMEOUT: Duration = Duration::from_secs(180);

impl LocalServer {
    pub async fn url(self: &Arc<Self>) -> Result<String, String> {
        let mut started = {
            let mut state = self.state.lock().unwrap();
            if let LocalState::Running { child, url } = &mut *state {
                if matches!(child.0.try_wait(), Ok(None)) {
                    return Ok(url.clone());
                }
            }
            match &*state {
                LocalState::Failed { at, error } if at.elapsed() < LOCAL_RETRY_AFTER => {
                    return Err(error.clone())
                }
                LocalState::Starting(started) => started.clone(),
                _ => {
                    let (done, started) = tokio::sync::watch::channel(None);
                    *state = LocalState::Starting(started.clone());
                    let server = Arc::clone(self);
                    tokio::spawn(async move {
                        let result = start_local().await;
                        let outcome = result
                            .as_ref()
                            .map(|(_, url)| url.clone())
                            .map_err(String::clone);
                        *server.state.lock().unwrap() = match result {
                            Ok((child, url)) => LocalState::Running {
                                child: Box::new(child),
                                url,
                            },
                            Err(error) => LocalState::Failed {
                                at: Instant::now(),
                                error,
                            },
                        };
                        let _ = done.send(Some(outcome));
                    });
                    started
                }
            }
        };
        let outcome = started
            .wait_for(Option::is_some)
            .await
            .ok()
            .and_then(|outcome| outcome.clone());
        outcome.unwrap_or_else(|| Err("Trackio's dashboard stopped while starting".to_string()))
    }
}

const SHOW_SCRIPT: &str = "import os, sys, threading, trackio; threading.Thread(target=lambda: (sys.stdin.read(), os._exit(0)), daemon=True).start(); trackio.show(open_browser=False, block_thread=True, footer=False, server_port=int(sys.argv[1]))";

/// Windows' Store stub for a missing `python`.
const WINDOWS_STUB_EXIT: i32 = 9009;

async fn start_local() -> Result<(LocalChild, String), String> {
    use crate::local::shell_env::find;
    let install = "Install uv, or run `pip install trackio`, to see local runs in Trackio.";
    let dir = local_dir().ok_or("No home directory for Trackio's local store")?;
    let port = crate::local::opencode::free_port()
        .map_err(|error| error.to_string())?
        .to_string();
    let mut cmd = if let Some(uvx) = find("uvx") {
        let mut cmd = crate::process::tokio_command(uvx);
        cmd.args([
            "--from",
            LOCAL_REQUIREMENT,
            "python",
            "-c",
            SHOW_SCRIPT,
            &port,
        ]);
        cmd
    } else if let Some(python) = find(if cfg!(windows) { "python" } else { "python3" }) {
        let mut cmd = crate::process::tokio_command(python);
        cmd.args(["-c", SHOW_SCRIPT, &port]);
        cmd
    } else {
        return Err(install.to_string());
    };
    let log_path = crate::store::data_dir().join("trackio.log");
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .map_err(|error| error.to_string())?;
    cmd.envs(crate::config::list_synced_env())
        .env(DIR, &dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::from(
            log.try_clone().map_err(|error| error.to_string())?,
        ))
        .stderr(Stdio::from(log));
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = LocalChild(
        cmd.spawn()
            .map_err(|error| format!("Could not start Trackio: {error}"))?,
    );
    let url = format!("http://127.0.0.1:{port}");
    let client = client(&url)?;
    let deadline = Instant::now() + LOCAL_START_TIMEOUT;
    loop {
        if let Ok(Some(status)) = child.0.try_wait() {
            if status.code() == Some(WINDOWS_STUB_EXIT) {
                return Err(install.to_string());
            }
            return Err(format!(
                "Trackio exited ({status}) before its dashboard started; see {}",
                log_path.display()
            ));
        }
        if version(&client, &url, None).await.is_ok() {
            return Ok((child, url));
        }
        if Instant::now() > deadline {
            return Err(format!(
                "Trackio's dashboard did not start within {}s; see {}",
                LOCAL_START_TIMEOUT.as_secs(),
                log_path.display()
            ));
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

pub(crate) fn launch_warnings(
    store: &crate::store::Store,
    project_id: &str,
    backend: &str,
) -> crate::error::Result<Vec<String>> {
    use crate::error::Context as _;
    if !crate::compute::backend(backend).is_ok_and(|b| b.capabilities().remote) {
        return Ok(Vec::new());
    }
    let saved = crate::config::saved_project_env(store, project_id)
        .with_context(|| format!("Couldn't read project {project_id}'s Trackio settings."))?;
    Ok(match target(&saved) {
        Target::Server(url) if is_local_only(&url) => vec![format!(
            "warning: {SERVER_URL} is {url}, which a {backend} run may not reach, so its Trackio metrics may not arrive. Save an address the remote machine can reach."
        )],
        Target::Local if used_locally() => vec![format!(
            "warning: no {SPACE_ID} or {SERVER_URL} is saved, so this {backend} run's Trackio metrics stay on that machine and orx will not show them."
        )],
        _ => Vec::new(),
    })
}
