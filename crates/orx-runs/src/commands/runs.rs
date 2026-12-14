use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use base64::Engine as _;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::experiments::DiffReply;
use super::{ApiRun, Cx};
use crate::engine::handle::Handle;
use crate::engine::serve::Unavailable;
use crate::engine::{handle_of, ByteRange, LogPage, WatchedRun};
use crate::error::{Context as _, Result};
use crate::server::{self, Filter};
use crate::store::{is_terminal_status, Contact, HostStore, RunStoreExt as _, Store, StoredRun};
use orx_store::api_error::{bad_request, blocking_api, not_found, ApiError};
use orx_system::command::{
    Command, ErrorBody, IntoErrorBody, Method, StatusCode, TooSoon, ENGINE_BODY_LIMIT,
};

#[derive(Default, Serialize, Deserialize, JsonSchema)]
pub struct ProjectRunsQuery {
    pub experiment: Option<String>,
    #[serde(default)]
    pub stages: bool,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectRunList {
    pub runs: Vec<ApiRun>,
    #[schemars(with = "BTreeMap<String, String>")]
    pub experiment_titles: serde_json::Map<String, Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<BTreeMap<String, Vec<Value>>>")]
    pub stages: Option<serde_json::Map<String, Value>>,
}

pub struct ProjectRuns;

impl Command for ProjectRuns {
    const NAME: &'static str = "runs.listProject";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/projects/{id}/runs";
    type Cx = Cx;
    type Path = String;
    type Input = ProjectRunsQuery;
    type Output = ProjectRunList;
    type Error = ApiError;

    async fn handle(
        _: Cx,
        id: String,
        query: ProjectRunsQuery,
    ) -> Result<ProjectRunList, ApiError> {
        blocking_api(move || {
            let store = Store::open()?;
            let project = orx_projects::resolve::resolve_project(&store, &id)?;
            let titles: serde_json::Map<String, Value> = store
                .list_experiments_by_project(&project.id)?
                .into_iter()
                .map(|exp| (exp.id.clone(), json!(exp.display_name())))
                .collect();
            let mut runs = Vec::new();
            let mut stages = serde_json::Map::new();
            for run in store.list_runs_by_project(&project.id)? {
                if query
                    .experiment
                    .as_deref()
                    .is_some_and(|experiment| run.experiment_id != experiment)
                {
                    continue;
                }
                if query.stages {
                    if let Some(snapshot) = crate::engine::monitor::checkpoint(&store, &run.id)? {
                        stages.insert(run.id.clone(), json!(snapshot.phases));
                    }
                }
                runs.push(ApiRun::new(&store, &run)?);
            }
            Ok(ProjectRunList {
                runs,
                experiment_titles: titles,
                stages: query.stages.then_some(stages),
            })
        })
        .await
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct StoredRunList {
    pub runs: Vec<StoredRun>,
}

pub struct List;

impl Command for List {
    const NAME: &'static str = "runs.list";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/runs";
    type Cx = Cx;
    type Path = ();
    type Input = Filter;
    type Output = StoredRunList;
    type Error = ApiError;

    async fn handle(cx: Cx, (): (), filter: Filter) -> Result<StoredRunList, ApiError> {
        let api = cx.api.clone();
        blocking_api(move || {
            Ok(StoredRunList {
                runs: filter.rows(&api)?,
            })
        })
        .await
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct RunReply {
    pub run: ApiRun,
}

pub struct Get;

impl Command for Get {
    const NAME: &'static str = "runs.get";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/runs/{id}";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = RunReply;
    type Error = ApiError;

    async fn handle(_: Cx, id: String, (): ()) -> Result<RunReply, ApiError> {
        let store = Store::open()?;
        let run = orx_projects::resolve::resolve_run(&store, &id)?;
        if is_terminal_status(&run.status) {
            if let Err(error) = crate::compute::remove_hf_staging(&run.backend_json) {
                eprintln!(
                    "orx up: could not remove run {id}'s Hugging Face staging folder: {error:#}"
                );
            }
        }
        Ok(RunReply {
            run: ApiRun::new(&store, &run)?,
        })
    }
}

pub struct Tensorboard;

impl Command for Tensorboard {
    const NAME: &'static str = "runs.tensorboard";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/runs/{id}/tensorboard";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = crate::tensorboard::RunDir;
    type Error = ApiError;

    async fn handle(_: Cx, id: String, (): ()) -> Result<crate::tensorboard::RunDir, ApiError> {
        blocking_api(move || {
            let store = Store::open()?;
            let run = orx_projects::resolve::resolve_run(&store, &id)?;
            let launch = store
                .engine_run_state(&run.id)?
                .and_then(|state| state.launch)
                .map(serde_json::from_value::<orx_compute::api::LaunchSpec>)
                .transpose()
                .map_err(crate::error::Error::from)?;
            crate::tensorboard::run_dir(&run, launch.as_ref())?.ok_or_else(|| {
                bad_request(
                    "TensorBoard logs are kept only for local, Slurm, and SSH runs outside a container",
                )
            })
        })
        .await
    }
}

const INSTANCES_LIMIT: usize = 500;

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(rename = "RunInstance")]
pub struct Instance {
    #[serde(flatten)]
    pub run: ApiRun,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_name: Option<String>,
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct InstanceList {
    pub instances: Vec<Instance>,
}

pub struct Instances;

impl Command for Instances {
    const NAME: &'static str = "runs.instances";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/instances";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = InstanceList;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<InstanceList, ApiError> {
        let store = Store::open()?;
        let names: HashMap<String, String> = store
            .list_local_projects()?
            .into_iter()
            .map(|p| (p.id, p.name))
            .collect();
        let mut instances = Vec::new();
        for run in store.list_runs(INSTANCES_LIMIT)? {
            instances.push(Instance {
                run: ApiRun::new(&store, &run)?,
                project_name: names.get(&run.project_id).cloned(),
            });
        }
        Ok(InstanceList { instances })
    }
}

#[derive(Default, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "RunLogsQuery")]
pub struct LogsQuery {
    pub cursor: Option<u64>,
    pub generation: Option<String>,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LogChunk {
    pub generation: String,
    pub offset: u64,
    pub data_base64: String,
    pub next_cursor: u64,
    pub eof: bool,
}

pub struct Logs;

impl Command for Logs {
    const NAME: &'static str = "runs.logs";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/runs/{id}/logs";
    type Cx = Cx;
    type Path = String;
    type Input = LogsQuery;
    type Output = LogChunk;
    type Error = ApiError;

    async fn handle(_: Cx, id: String, q: LogsQuery) -> Result<LogChunk, ApiError> {
        let store = Store::open()?;
        let run = store.get_run(&id)?.ok_or_else(|| not_found("run"))?;
        let complete = is_terminal_status(&run.status)
            && !store.collection_pending(&id, crate::store::CollectionKind::Log)?;
        let snapshot = crate::jobs::ssh::service::logs::read(
            &run.id,
            q.cursor.unwrap_or(0),
            256 * 1024,
            q.generation.as_deref(),
        )?;
        let next = snapshot.offset + snapshot.bytes.len() as u64;
        Ok(LogChunk {
            generation: snapshot.generation,
            offset: snapshot.offset,
            data_base64: base64::engine::general_purpose::STANDARD.encode(&snapshot.bytes),
            next_cursor: next,
            eof: complete && next >= snapshot.size,
        })
    }
}

pub struct Diff;

impl Command for Diff {
    const NAME: &'static str = "runs.diff";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/runs/{id}/diff";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = DiffReply;
    type Error = ApiError;

    async fn handle(_: Cx, id: String, (): ()) -> Result<DiffReply, ApiError> {
        blocking_api(move || {
            let store = Store::open()?;
            let run = orx_projects::resolve::resolve_run(&store, &id)?;
            let sha = run
                .commit_sha
                .clone()
                .ok_or_else(|| bad_request("run has no commit to diff"))?;
            let exp = orx_projects::resolve::resolve_experiment(&store, &run.experiment_id)?;
            let project = orx_projects::resolve::resolve_project(&store, &exp.project_id)?;
            let base = match exp.parent_experiment_id {
                Some(parent_id) => {
                    orx_projects::resolve::resolve_experiment(&store, &parent_id)?.branch_name
                }
                None => project.baseline_branch.clone(),
            };
            let repo = std::path::Path::new(&project.repo_path);
            let payload = orx_projects::git::diff_range(repo, &base, &sha)?;
            Ok(DiffReply::of(payload))
        })
        .await
    }
}

#[derive(Default, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "RunLogQuery")]
pub struct LogQuery {
    pub start: u64,
    pub end: u64,
    pub ident: Option<String>,
}

pub enum LogError {
    Refused(ApiError),
    Unavailable(Unavailable),
}

impl From<ApiError> for LogError {
    fn from(error: ApiError) -> Self {
        Self::Refused(error)
    }
}

impl From<crate::error::Error> for LogError {
    fn from(error: crate::error::Error) -> Self {
        Self::Refused(error.into())
    }
}

impl IntoErrorBody for LogError {
    fn into_error_body(self) -> (StatusCode, ErrorBody) {
        match self {
            Self::Refused(error) => error.into_error_body(),
            Self::Unavailable(unavailable) => unavailable.into_error_body(),
        }
    }
}

pub struct Log;

impl Command for Log {
    const NAME: &'static str = "runs.log";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/runs/{id}/log";
    type Cx = Cx;
    type Path = String;
    type Input = LogQuery;
    type Output = Value;
    type Error = LogError;

    async fn handle(cx: Cx, id: String, query: LogQuery) -> Result<Value, LogError> {
        let api = &cx.api;
        let expected = query
            .ident
            .map(crate::engine::FileIdent::try_from)
            .transpose()
            .map_err(bad_request)?;
        let range = ByteRange {
            start: query.start,
            end: query.end,
        };
        let page = server::read_log(api, &id, range, expected)
            .await?
            .map_err(LogError::Unavailable)?;
        let mut value = serde_json::to_value(&page).map_err(crate::error::Error::from)?;
        if let LogPage::Data { ident, .. } = &page {
            let kept: Vec<_> = orx_compute::kept::kept_log(&api.data_dir, &id)?
                .iter()
                .filter(|range| range.ident == *ident)
                .map(|range| [range.offset, range.offset + range.len])
                .collect();
            value["kept"] = json!(kept);
        }
        Ok(value)
    }
}

pub struct Look;

impl Command for Look {
    const NAME: &'static str = "runs.look";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/runs/{id}/look";
    const STATUS: StatusCode = StatusCode::ACCEPTED;
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = Value;
    type Error = (StatusCode, ErrorBody);

    async fn handle(cx: Cx, id: String, (): ()) -> Result<Value, (StatusCode, ErrorBody)> {
        use crate::engine::watch::LookNow;
        let looked = async {
            let api = &cx.api;
            let data_dir = api.data_dir.clone();
            tokio::task::spawn_blocking(move || {
                let store = Store::open_at(data_dir)?;
                let run = store
                    .get_run(&id)?
                    .ok_or_else(|| not_found(&format!("Run {id}")))?;
                match crate::engine::watch::look_now(&store, &run) {
                    Ok(look) => Ok(Ok(look)),
                    Err(LookNow::TooSoon(at)) => Ok(Err((
                        StatusCode::CONFLICT,
                        ErrorBody::TooSoon(TooSoon {
                            error: format!(
                                "The next look can start at {}.",
                                crate::engine::monitor::clock_text(at)
                            ),
                            not_before: at,
                        }),
                    ))),
                    Err(LookNow::NotWatched(why)) => Err(ApiError(StatusCode::CONFLICT, why)),
                    Err(LookNow::Failed(error)) => Err(error.into()),
                }
            })
            .await
            .context("Couldn't ask for a look")?
        };
        match looked.await {
            Ok(answer) => answer,
            Err(error) => Err(ApiError::into_error_body(error)),
        }
    }
}

pub struct Abandon;

impl Command for Abandon {
    const NAME: &'static str = "runs.abandon";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/runs/{id}/abandon";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = ApiRun;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, (): ()) -> Result<ApiRun, ApiError> {
        let api = &cx.api;
        let ended = |run: &StoredRun| {
            ApiError(
                StatusCode::CONFLICT,
                format!(
                    "Run {id} already ended ({}), so there is nothing to abandon.",
                    run.status
                ),
            )
        };

        let run = api.run(&id)?;
        if is_terminal_status(&run.status) {
            return Err(ended(&run));
        }
        let contact = api
            .store()
            .engine_run_state(&id)?
            .map_or(Contact::Live, |state| state.contact);
        if contact == Contact::Live && api.engine.cancel_error(&id).is_none() {
            return Err(ApiError(
                StatusCode::CONFLICT,
                format!("OpenResearch can reach run {id} again. Cancel it instead: `orx exp cancel --run {id}`."),
            ));
        }

        if !api.engine.abandon(&id)? {
            return Err(ended(&api.run(&id)?));
        }
        let run = api.run(&id)?;
        Ok(ApiRun::new(&api.store(), &run)?)
    }
}

pub struct Cleanup;

impl Command for Cleanup {
    const NAME: &'static str = "runs.cleanup";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/runs/{id}/cleanup";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = Value;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, (): ()) -> Result<Value, ApiError> {
        let api = &cx.api;
        let run = api.run(&id)?;
        if !is_terminal_status(&run.status) {
            return Err(ApiError(
                StatusCode::CONFLICT,
                "Cleanup requires a finished run".into(),
            ));
        }
        let handle = handle_of(&run).ok_or_else(|| {
            ApiError(
                StatusCode::CONFLICT,
                "This run never started, so there is nothing to clean up".into(),
            )
        })?;
        if matches!(&handle, Handle::Legacy { descriptor }
            if !matches!(descriptor.kind.as_str(), "ssh_job" | "slurm_job"))
        {
            return Err(ApiError(
                StatusCode::CONFLICT,
                format!(
                    "Run {id} was started by orx 0.2.x, and this version of orx cannot clean up \
                     what 0.2.x left for it. Nothing was removed."
                ),
            ));
        }
        Ok(api.commands.cleanup(&WatchedRun { id, handle }).await?)
    }
}

#[derive(Serialize, JsonSchema)]
pub struct BackendList {
    backends: Vec<crate::compute::Capabilities>,
}

pub struct Backends;

impl Command for Backends {
    const NAME: &'static str = "compute.backends";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/compute/backends";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = BackendList;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<BackendList, ApiError> {
        Ok(BackendList {
            backends: crate::compute::capabilities(),
        })
    }
}

pub struct Compute;

impl Command for Compute {
    const NAME: &'static str = "compute.action";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/compute/{action}";
    const BODY_LIMIT: Option<usize> = Some(ENGINE_BODY_LIMIT);
    type Cx = Cx;
    type Path = String;
    type Input = Value;
    type Output = Value;
    type Error = ApiError;

    async fn handle(cx: Cx, action: String, mut args: Value) -> Result<Value, ApiError> {
        if !matches!(action.as_str(), "connect" | "test") {
            return Err(ApiError(
                StatusCode::NOT_FOUND,
                "Unknown compute action".into(),
            ));
        }
        #[derive(Deserialize)]
        struct Endpoint {
            port: u16,
            token: String,
        }
        let api = &cx.api;
        let endpoint: Option<Endpoint> = args
            .as_object_mut()
            .and_then(|args| args.remove("prompt"))
            .map(serde_json::from_value)
            .transpose()
            .map_err(crate::error::Error::from)?;
        let prompt: Option<crate::engine::transport::Prompt> = if let Some(endpoint) = endpoint {
            if action != "connect"
                || endpoint.port == 0
                || endpoint.token.len() < 32
                || endpoint.token.len() > 256
            {
                return Err(ApiError(
                    StatusCode::BAD_REQUEST,
                    "Incorrect prompt callback".into(),
                ));
            }
            let client = orx_system::net::loopback_client()
                .build()
                .map_err(crate::error::Error::from)?;
            Some(Arc::new(move |question| {
                let client = client.clone();
                let token = endpoint.token.clone();
                let port = endpoint.port;
                Box::pin(async move {
                    Ok(client
                        .post(format!("http://127.0.0.1:{port}/prompt"))
                        .bearer_auth(token)
                        .json(&question)
                        .send()
                        .await?
                        .error_for_status()?
                        .json::<Option<String>>()
                        .await?)
                })
            }))
        } else {
            None
        };
        server::compute_check(api.commands.as_ref(), &action, args, prompt)
            .await
            .map_err(bad_request)
    }
}

pub struct Hosts;

impl Command for Hosts {
    const NAME: &'static str = "compute.hosts";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/compute/hosts";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = Vec<server::EngineHost>;
    type Error = ApiError;

    async fn handle(cx: Cx, (): (), (): ()) -> Result<Vec<server::EngineHost>, ApiError> {
        let api = &cx.api;
        let store = api.store();
        let hosts: Result<Vec<_>> = store
            .host_roots()?
            .into_iter()
            .map(|(alias, root, state)| server::host_view(&store, &alias, &root, &state))
            .collect();
        Ok(hosts?)
    }
}

pub struct RetryHost;

impl Command for RetryHost {
    const NAME: &'static str = "compute.retryHost";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/compute/hosts/{alias}/retry";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = server::EngineHost;
    type Error = ApiError;

    async fn handle(cx: Cx, alias: String, (): ()) -> Result<server::EngineHost, ApiError> {
        use crate::engine::transport::{HostClass, Status};
        let api = &cx.api;
        let states = api.commands.host_states(&alias);
        if states.is_empty() {
            return Err(ApiError(StatusCode::NOT_FOUND, "Host not in use".into()));
        }
        let key = api.store().host_auth(&alias)?.class == Some(HostClass::Key);
        if states.iter().any(|(_, state)| {
            !matches!(state.status, Status::Live | Status::Connecting)
                && (state.status == Status::NeedsAuth || !key)
        }) {
            return Err(ApiError(
                StatusCode::CONFLICT,
                "Host requires Connect".into(),
            ));
        }
        api.commands.retry_host(&alias).await;
        let states = api.commands.host_states(&alias);
        let (root, state) = states
            .iter()
            .max_by_key(|(_, state)| state.status.severity())
            .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "Host not in use".into()))?;
        Ok(server::host_view(&api.store(), &alias, root, state)?)
    }
}

pub struct TrackioRuns;

impl Command for TrackioRuns {
    const NAME: &'static str = "trackio.projectRuns";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/trackio/projects/{id}/runs";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = orx_compute::trackio::ProjectRuns;
    type Error = ApiError;

    async fn handle(
        cx: Cx,
        id: String,
        (): (),
    ) -> Result<orx_compute::trackio::ProjectRuns, ApiError> {
        let project = {
            let store = Store::open()?;
            let project = orx_projects::resolve::resolve_project(&store, &id)?;
            crate::metrics::tracker(&store, project)?
        };
        let mut runs = orx_compute::trackio::project_runs(&cx.trackio, project)
            .await
            .map_err(|error| ApiError(StatusCode::BAD_GATEWAY, error))?;
        if cx.remote
            && runs
                .dashboard_url
                .as_deref()
                .is_some_and(orx_compute::trackio::is_local_only)
        {
            runs.dashboard_url = None;
        }
        Ok(runs)
    }
}

pub struct TrackioRunMetrics;

impl Command for TrackioRunMetrics {
    const NAME: &'static str = "trackio.runMetrics";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/trackio/projects/{id}/runs/{run}/metrics";
    type Cx = Cx;
    type Path = (String, String);
    type Input = ();
    type Output = orx_compute::trackio::RunMetrics;
    type Error = ApiError;

    async fn handle(
        cx: Cx,
        (id, run): (String, String),
        (): (),
    ) -> Result<orx_compute::trackio::RunMetrics, ApiError> {
        let project = {
            let store = Store::open()?;
            let project = orx_projects::resolve::resolve_project(&store, &id)?;
            crate::metrics::tracker(&store, project)?
        };
        Ok(orx_compute::trackio::run_metrics(&cx.trackio, &project, run, &[], 48).await)
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "TrackioMetricsRequest")]
pub struct MetricsRequest {
    pub runs: Vec<String>,
    pub metrics: Vec<String>,
    pub points: usize,
}

pub struct TrackioMetrics;

impl Command for TrackioMetrics {
    const NAME: &'static str = "trackio.metrics";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/trackio/metrics";
    type Cx = Cx;
    type Path = ();
    type Input = MetricsRequest;
    type Output = crate::metrics::Answer;
    type Error = ApiError;

    async fn handle(
        cx: Cx,
        (): (),
        request: MetricsRequest,
    ) -> Result<crate::metrics::Answer, ApiError> {
        let MetricsRequest {
            runs: ids,
            metrics,
            points,
        } = request;
        let trackers = blocking_api(move || {
            let store = Store::open()?;
            let mut trackers = Vec::new();
            for id in &ids {
                let run = orx_projects::resolve::resolve_run(&store, id)?;
                let project = orx_projects::resolve::resolve_project(&store, &run.project_id)?;
                trackers.push((run.id, crate::metrics::tracker(&store, project)?));
            }
            Ok(trackers)
        })
        .await?;
        let mut runs = Vec::new();
        for (run, tracker) in trackers {
            let report =
                orx_compute::trackio::run_metrics(&cx.trackio, &tracker, run, &metrics, points)
                    .await;
            runs.push(crate::metrics::RunReport {
                report,
                target: tracker.target,
            });
        }
        Ok(crate::metrics::Answer { runs })
    }
}

pub struct TrackioPreflight;

impl Command for TrackioPreflight {
    const NAME: &'static str = "trackio.preflight";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/settings/trackio/preflight";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = orx_compute::trackio::Preflight;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<orx_compute::trackio::Preflight, ApiError> {
        orx_compute::trackio::check().await.map_err(bad_request)
    }
}
