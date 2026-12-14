use std::collections::HashSet;
use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use futures::{Stream, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::broadcast;

use super::command::{Agent, Command, Cx, ErrorBody, ErrorDetail};
use super::runs::{ExperimentPath, RunPath};
use super::ApiError;
use super::SessionPath;
use crate::engine::bus::RunEvent;
use crate::engine::{Engine, Phase};
use axum::http::Method;
use compute::api::{Backend, ByteRange, LogFile, LogPage, WatchedRun};
use compute::handle::handle_of;
use compute::handle::Handle;
use schemars::JsonSchema;
use store::{Contact, Store, StoredRun};
use system::error::{anyhow, Context, Result};

static SERVER: OnceLock<Arc<Api>> = OnceLock::new();

#[async_trait]
pub(crate) trait Commands: Send + Sync {
    async fn run(&self, args: crate::ExpRunArgs, admission: Box<dyn Send>) -> Result<String>;
    fn backend(&self, run: &StoredRun) -> Result<Arc<dyn Backend>>;
    async fn cancel(
        &self,
        run: &StoredRun,
        reason: &str,
        stop: Option<&store::StopContext>,
    ) -> Result<()>;
    async fn cleanup(&self, run: &WatchedRun) -> Result<orx_host_proto::CleanupAck>;
    async fn compute(
        &self,
        action: ComputeAction,
        args: ComputeArgs,
        prompt: Option<remote::transport::Prompt>,
    ) -> Result<Value>;
    fn follow_log(&self, run: &str) -> Result<Box<dyn Send>>;
    fn collect_signals_now(&self);
    fn host_states(&self, alias: &str) -> Vec<(String, remote::transport::HostState)>;
    async fn retry_host(&self, alias: &str);
    fn host_target(&self, host: &str, slurm: bool) -> Result<remote::ssh::SshTarget>;
}

pub(crate) type Admit = Box<dyn Fn(&str) -> Result<Box<dyn Send>> + Send + Sync>;

pub(crate) struct Api {
    instance: String,
    token: String,
    engine: Arc<Engine>,
    commands: Arc<dyn Commands>,
    admit: Admit,
    chat: Arc<crate::local::chat::ChatHost>,
    data_dir: PathBuf,
    store: Mutex<Store>,
    clients: AtomicUsize,
}

impl Api {
    pub fn new(
        instance: String,
        token: String,
        engine: Arc<Engine>,
        commands: Arc<dyn Commands>,
        admit: Admit,
        chat: Arc<crate::local::chat::ChatHost>,
        data_dir: PathBuf,
    ) -> Result<Self> {
        let store = Mutex::new(Store::open_at(data_dir.clone())?);
        Ok(Self {
            instance,
            token,
            engine,
            commands,
            admit,
            chat,
            data_dir,
            store,
            clients: AtomicUsize::new(0),
        })
    }

    fn store(&self) -> MutexGuard<'_, Store> {
        self.store
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    async fn launch(
        &self,
        experiment: &store::LocalExperiment,
        mut args: crate::ExpRunArgs,
    ) -> Result<(String, String, Vec<String>)> {
        let project = experiment.project_id.clone();
        let admission = (self.admit)(&project)?;
        let defaulted = args.backend.is_none();
        crate::local::apply_compute_default(
            &self.store(),
            &project,
            &mut args.backend,
            &mut args.flavor,
        )?;
        let backend = args.backend.get_or_insert_with(|| "local".into()).clone();
        if defaulted {
            let prefix = format!("{backend}.");
            args.caller_compute_settings = args.caller_compute_settings.take().map(|settings| {
                settings
                    .into_iter()
                    .filter_map(|(name, value)| {
                        Some((name.strip_prefix(&prefix)?.to_owned(), value))
                    })
                    .collect()
            });
            if let Some(Some(error)) = args
                .caller_compute_settings
                .as_mut()
                .and_then(|settings| settings.remove("unreadable"))
            {
                return Err(anyhow::anyhow!(error));
            }
        }
        compute::validate_run_args(&args.run_spec())?;
        let warnings = {
            let store = self.store();
            let mut warnings = crate::local::trackio::launch_warnings(&store, &project, &backend)?;
            warnings.extend(store.get_local_project(&project)?.and_then(|project| {
                crate::local::experiments::legacy_root_warning(&project, experiment)
            }));
            warnings
        };
        let warned = |error: system::error::Error| {
            if warnings.is_empty() {
                error
            } else {
                error.context(warnings.join("\n"))
            }
        };
        super::require_caller_settings(&args, &super::absolute_config_dir())
            .await
            .map_err(warned)?;
        let chat = args.chat_session_id.clone();
        let id = self.commands.run(args, admission).await.map_err(warned)?;
        if let Some(chat) = chat {
            if let Err(error) = crate::engine::watch::report::after_turn(&self.store(), &chat) {
                eprintln!("orx up: report: marking chat {chat}'s launch of run {id}: {error:#}");
            }
        }
        Ok((id, backend, warnings))
    }

    fn run(&self, id: &str) -> Result<StoredRun> {
        crate::local::resolve::resolve_run(&self.store(), id)
    }

    fn view(&self, run: &StoredRun) -> Result<Value> {
        Ok(serde_json::to_value(self.api_run(run)?)?)
    }

    fn api_run(&self, run: &StoredRun) -> Result<super::ApiRun> {
        super::ApiRun::new(&self.store(), run)
    }

    pub(crate) async fn force_stop_runs(&self, wait: Duration) {
        use futures::StreamExt;

        let mut asked = std::collections::HashSet::new();
        let mut stops = futures::stream::FuturesUnordered::new();
        let stopping = async {
            loop {
                let runs = match self.pending_work().await {
                    Ok(work) => work.runs,
                    Err(error) => {
                        eprintln!("orx up: could not check which runs to stop: {error:#}");
                        return;
                    }
                };
                let mut unsettled = false;
                for run in runs {
                    if run.after_quit != store::AfterQuit::NeedsApp {
                        continue;
                    }
                    let stored = match self.run(&run.run_id) {
                        Ok(stored) => stored,
                        Err(error) => {
                            eprintln!("orx up: could not stop run {}: {error:#}", run.run_id);
                            continue;
                        }
                    };
                    let launched = compute::handle::handle_of(&stored).is_some();
                    unsettled |= !launched || self.engine.delivering_cancel(&stored.id);
                    if !asked.insert((run.run_id, launched)) {
                        continue;
                    }
                    stops.push(async move {
                        if let Err(error) = self
                            .commands
                            .cancel(&stored, "Stopped when OpenResearch was force quit.", None)
                            .await
                        {
                            eprintln!("orx up: could not stop run {}: {error:#}", stored.id);
                        }
                    });
                }
                if stops.is_empty() && !unsettled {
                    return;
                }

                let poll = tokio::time::sleep(system::config::paced(Duration::from_millis(250)));
                tokio::select! {
                    Some(()) = stops.next() => {}
                    () = poll => {}
                }
            }
        };
        if tokio::time::timeout(wait, stopping).await.is_err() {
            eprintln!("orx up: quitting before every run answered its stop");
        }
    }

    pub(crate) async fn pending_work(&self) -> Result<store::PendingWork> {
        let working = self.chat.turns.busy_sessions().await;
        let stopped = self.chat.turns.stopped_by_restart().await;
        let mut work = self.store().pending_work(&working)?;
        for agent in &mut work.agents {
            agent.resumes_after_restart = !stopped.contains(&agent.session_id);
        }
        Ok(work)
    }

    pub(super) async fn busy(&self) -> Result<bool> {
        Ok(!self.pending_work().await?.is_empty() || self.sse_clients() != 0)
    }

    pub fn sse_clients(&self) -> usize {
        self.clients.load(Ordering::SeqCst)
    }
}

pub(crate) fn install(api: Arc<Api>) -> Result<()> {
    SERVER
        .set(api)
        .map_err(|_| anyhow!("The run engine is already installed"))
}

pub(crate) fn routes(api: Arc<Api>) -> Router {
    Router::new()
        .route("/api/run-events", get(events))
        .route("/api/v2/hello", get(hello))
        .route("/api/v2/{*rest}", axum::routing::any(older_cli))
        .route("/api/runs/{id}/monitor", get(monitor))
        .route("/api/runs/{id}/view/chart", patch(edit_chart))
        .route("/api/runs/{id}/media", get(run_image))
        .route("/api/runs/{id}/view/check", post(check_view))
        .route("/api/runs/{id}/view/show", get(show_view))
        .route("/api/experiments/{id}/view", get(view).put(set_view))
        .with_state(api)
}

#[derive(Deserialize)]
struct RunImageQuery {
    path: String,
    v: String,
}

async fn run_image(
    Path(id): Path<String>,
    Query(query): Query<RunImageQuery>,
) -> std::result::Result<Response, ApiError> {
    let preview = tokio::task::spawn_blocking(move || {
        let store = Store::open()?;
        let Some(run) = store.get_run(&id)? else {
            return Ok(None);
        };
        crate::engine::media::open_preview(&store, &run, &query.path, &query.v)
    })
    .await
    .context("Couldn't read the run image")??;
    let (mime, bytes) = preview.ok_or_else(|| super::not_found("Run image"))?;
    Ok((
        [
            ("content-type", mime),
            ("x-content-type-options", "nosniff"),
            ("cache-control", "private, no-store"),
        ],
        bytes,
    )
        .into_response())
}

pub(crate) async fn run_log(
    id: &str,
    range: ByteRange,
    expected: Option<compute::api::FileIdent>,
) -> Result<LogPage> {
    let Ok(api) = installed() else {
        let data_dir = system::data_dir::data_dir();
        return kept_page(&kept_log(&data_dir, id)?, &range, expected.as_ref())?
            .ok_or_else(|| anyhow!("This computer keeps none of run {id}'s log"));
    };
    match read_log(api, id, range, expected).await {
        Ok(Ok(page)) => Ok(page),
        Ok(Err(Unavailable { host, .. })) => Err(anyhow!(
            "The log is on {}, which is out of contact",
            host.as_deref().unwrap_or("the run's machine")
        )),
        Err(ApiError(_, message)) => Err(anyhow!("{message}")),
    }
}

pub(super) struct Look;

impl Command for Look {
    const NAME: &'static str = "runs.look";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/runs/{id}/look";
    type Path = RunPath;
    type Input = ();
    type Output = crate::engine::watch::LookStarted;
    type Error = RunError;

    fn status(_: &Self::Output) -> StatusCode {
        StatusCode::ACCEPTED
    }

    async fn handle(
        _: Cx,
        RunPath { id }: RunPath,
        (): (),
    ) -> std::result::Result<Self::Output, RunError> {
        use crate::engine::watch::LookNow;
        let api = installed()?.clone();
        tokio::task::spawn_blocking(move || {
            let store = Store::open_at(api.data_dir.clone())?;
            let run = store
                .get_run(&id)?
                .ok_or_else(|| super::not_found(&format!("Run {id}")))?;
            match crate::engine::watch::look_now(&store, &run) {
                Ok(look) => Ok(look),
                Err(LookNow::TooSoon(at)) => Err(RunError::TooSoon {
                    error: format!(
                        "The next look can start at {}.",
                        crate::engine::monitor::clock_text(at)
                    ),
                    not_before: at,
                }),
                Err(LookNow::NotWatched(why)) => Err(ApiError(StatusCode::CONFLICT, why).into()),
                Err(LookNow::Failed(error)) => Err(ApiError::from(error).into()),
            }
        })
        .await
        .context("Couldn't ask for a look")?
    }
}

pub(crate) fn notices_queued(chats: Vec<String>) {
    if let (Ok(api), false) = (installed(), chats.is_empty()) {
        api.engine.bus.publish(RunEvent::Notices { chats });
    }
}

pub(crate) fn flag_turn_changed(store: &Store, turn_id: &str) {
    match store.flag_wake_runs_for_turn(turn_id) {
        Ok(runs) => runs.into_iter().for_each(flag_changed),
        Err(error) => eprintln!("orx up: could not refresh flags for turn {turn_id}: {error:#}"),
    }
}

pub(crate) fn flag_changed(run_id: String) {
    if let Ok(api) = installed() {
        api.engine.bus.publish(RunEvent::FlagReview { run_id });
    }
}

pub(crate) fn cancel_error(run_id: &str) -> Option<String> {
    installed().ok()?.engine.cancel_error(run_id)
}

pub(super) fn installed() -> Result<&'static Arc<Api>> {
    SERVER
        .get()
        .ok_or_else(|| anyhow!("Run engine is not initialized"))
}

pub(crate) async fn busy() -> Result<bool> {
    installed()?.busy().await
}

pub(crate) async fn force_stop_runs() {
    match installed() {
        Ok(api) => api.force_stop_runs(Duration::from_secs(10)).await,
        Err(error) => eprintln!("orx up: could not stop runs before quitting: {error:#}"),
    }
}

pub(crate) async fn cancel_run(
    run: &StoredRun,
    reason: &str,
    stop: Option<&store::StopContext>,
) -> Result<()> {
    installed()?.commands.cancel(run, reason, stop).await
}

pub(crate) fn host_target(host: &str, slurm: bool) -> Result<remote::ssh::SshTarget> {
    installed()?.commands.host_target(host, slurm)
}

pub(crate) fn host_states(host: &str) -> Result<Vec<(String, remote::transport::HostState)>> {
    Ok(installed()?.commands.host_states(host))
}

pub(crate) async fn check_compute(
    action: ComputeAction,
    args: ComputeArgs,
    prompt: Option<remote::transport::Prompt>,
) -> Result<Value> {
    installed()?.commands.compute(action, args, prompt).await
}

pub(crate) fn follow_log(run: &str) -> Result<Box<dyn Send>> {
    installed()?.commands.follow_log(run)
}

pub(crate) fn run_events() -> Result<broadcast::Receiver<RunEvent>> {
    Ok(installed()?.engine.bus.subscribe())
}

pub(crate) fn event_client() -> Result<impl Send> {
    let api = installed()?.clone();
    api.clients.fetch_add(1, Ordering::SeqCst);
    let subscription = Subscription { api, _log: None };
    if super::IDLE_EXIT.load(Ordering::SeqCst) {
        return Err(anyhow!("Run engine is shutting down"));
    }
    Ok(subscription)
}

pub(super) async fn older_cli() -> ApiError {
    ApiError(
        StatusCode::CONFLICT,
        format!(
            "This orx is older than OpenResearch {}, and they must match. Update this orx: run `orx update`, then try again.",
            env!("CARGO_PKG_VERSION")
        ),
    )
}

type ApiResult<T> = std::result::Result<T, ApiError>;

pub(crate) struct Unavailable {
    host: Option<String>,
    since: i64,
    contact: &'static str,
}

pub(crate) enum RunError {
    Api(ApiError),
    Unavailable(Unavailable),
    TooSoon { error: String, not_before: i64 },
}

impl From<ApiError> for RunError {
    fn from(error: ApiError) -> Self {
        Self::Api(error)
    }
}

impl From<system::error::Error> for RunError {
    fn from(error: system::error::Error) -> Self {
        Self::Api(error.into())
    }
}

impl ErrorBody for RunError {
    fn status(&self) -> StatusCode {
        match self {
            Self::Api(error) => error.status(),
            Self::Unavailable(_) => StatusCode::SERVICE_UNAVAILABLE,
            Self::TooSoon { .. } => StatusCode::CONFLICT,
        }
    }

    fn detail(self) -> ErrorDetail {
        match self {
            Self::Api(error) => error.detail(),
            Self::Unavailable(unavailable) => ErrorDetail::Unavailable {
                error: "Page not on this computer".into(),
                host: unavailable.host,
                since: unavailable.since,
                contact: unavailable.contact,
            },
            Self::TooSoon { error, not_before } => ErrorDetail::TooSoon { error, not_before },
        }
    }
}

impl JsonSchema for RunError {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "RunError".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        generator.subschema_for::<ErrorDetail>()
    }
}

#[derive(Deserialize)]
struct HelloQuery {
    nonce: String,
}
async fn hello(
    State(api): State<Arc<Api>>,
    Query(query): Query<HelloQuery>,
) -> ApiResult<Json<Value>> {
    if query.nonce.len() > 256 || query.nonce.is_empty() {
        return Err(super::bad_request("Supply a discovery nonce"));
    }
    let proof = crate::commands::remote_host::hello_proof(&api.token, &api.instance, &query.nonce);
    Ok(Json(
        json!({"instance":api.instance, "proto":2, "version":env!("CARGO_PKG_VERSION"), "proof":proof}),
    ))
}

#[derive(Default, Deserialize, Serialize)]
pub(crate) struct Filter {
    pub project: Option<String>,
    pub experiment: Option<String>,
    pub run: Option<String>,
    #[serde(default)]
    pub wait: bool,
    #[serde(default)]
    pub follow: bool,
}
impl Filter {
    fn matches(&self, run: &StoredRun) -> bool {
        self.project.as_ref().is_none_or(|id| *id == run.project_id)
            && self
                .experiment
                .as_ref()
                .is_none_or(|id| *id == run.experiment_id)
            && self.run.as_ref().is_none_or(|id| *id == run.id)
    }
    fn rows(&self, api: &Api) -> Result<Vec<StoredRun>> {
        let store = Store::open_at(api.data_dir.clone())?;
        if let Some(id) = &self.experiment {
            crate::local::resolve::resolve_experiment(&store, id)?;
        }
        if let Some(id) = &self.project {
            crate::local::resolve::resolve_project(&store, id)?;
        }
        let rows = if let Some(id) = &self.run {
            store.get_run(id)?.into_iter().collect()
        } else if let Some(id) = &self.experiment {
            if self.wait {
                store.latest_run_for_experiment(id)?.into_iter().collect()
            } else {
                store.list_runs_by_experiment(id)?
            }
        } else if let Some(id) = &self.project {
            store.list_runs_by_project(id)?
        } else {
            store.list_runs(200)?
        };
        Ok(rows.into_iter().filter(|run| self.matches(run)).collect())
    }
}

pub(crate) struct CreateRun;

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LaunchedRun {
    pub(crate) run: super::ApiRun,
    pub(crate) backend: String,
    pub(crate) warnings: Vec<String>,
    pub(crate) demo_run_label: Option<String>,
}

impl Command for CreateRun {
    const NAME: &'static str = "runs.create";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/runs";
    const AGENT: Agent = Agent::CLI;
    type Path = ();
    type Input = crate::ExpRunArgs;
    type Output = LaunchedRun;
    type Error = ApiError;

    async fn handle(cx: Cx, (): (), mut args: crate::ExpRunArgs) -> ApiResult<LaunchedRun> {
        let caller = cx.caller()?;
        let api = installed()?;
        let experiment = crate::local::resolve::resolve_experiment(&api.store(), &args.exp_id)?;
        args.chat_session_id = caller.chat_session_id;
        let (id, backend, warnings) = api
            .launch(&experiment, args)
            .await
            .map_err(super::refused)?;
        let run = api.run(&id).and_then(|run| api.api_run(&run)).map_err(|error| {
            ApiError(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!(
                    "Run {id} launched, but orx could not read it back: {error:#}. See it with `orx exp status {}`.",
                    experiment.id
                ),
            )
        })?;
        Ok(LaunchedRun {
            run,
            backend,
            warnings,
            demo_run_label: crate::local::demo::run_label(&experiment).map(str::to_owned),
        })
    }
}

pub(crate) struct ListRuns;

#[derive(Default, Deserialize, Serialize, JsonSchema)]
#[schemars(rename = "Filter")]
pub(crate) struct RunsQuery {
    pub(crate) project: Option<String>,
    pub(crate) experiment: Option<String>,
    pub(crate) run: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) wait: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) follow: bool,
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub(crate) struct RunRows {
    pub(crate) runs: Vec<StoredRun>,
}

impl Command for ListRuns {
    const NAME: &'static str = "runs.list";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/runs";
    const AGENT: Agent = Agent::CLI;
    type Path = ();
    type Input = RunsQuery;
    type Output = RunRows;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), query: RunsQuery) -> ApiResult<RunRows> {
        let api = installed()?.clone();
        let filter = Filter {
            project: query.project,
            experiment: query.experiment,
            run: query.run,
            wait: query.wait,
            follow: query.follow,
        };
        super::blocking_api(move || {
            Ok(RunRows {
                runs: filter.rows(&api)?,
            })
        })
        .await
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub(crate) struct StatusQuery {
    #[serde(default)]
    pub(crate) scheduler: bool,
    pub(crate) run: Option<String>,
}

pub(crate) struct ExperimentStatus;

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StatusView {
    pub(crate) experiment: store::LocalExperiment,
    pub(crate) parent_branch: Option<String>,
    pub(crate) project_run_command: Option<String>,
    pub(crate) runs: Vec<super::ApiRun>,
    pub(crate) selected: Option<String>,
    pub(crate) monitor: Value,
    pub(crate) monitor_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) scheduler: Option<Value>,
}

impl Command for ExperimentStatus {
    const NAME: &'static str = "experiments.status";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/experiments/{id}/status";
    const AGENT: Agent = Agent::CLI;
    type Path = ExperimentPath;
    type Input = StatusQuery;
    type Output = StatusView;
    type Error = ApiError;

    async fn handle(
        _: Cx,
        ExperimentPath { id }: ExperimentPath,
        query: StatusQuery,
    ) -> ApiResult<StatusView> {
        let api = installed()?.clone();
        let scheduler = query.scheduler;
        let mut status = super::blocking_api(move || {
            let store = Store::open_at(api.data_dir.clone())?;
            let experiment = crate::local::resolve::resolve_experiment(&store, &id)?;
            let parent_branch = match &experiment.parent_experiment_id {
                Some(parent) => store
                    .get_local_experiment(parent)?
                    .map(|parent| parent.branch_name),
                None => None,
            };
            let project_command = store
                .get_local_project(&experiment.project_id)?
                .and_then(|project| project.run_command);
            let rows = store.list_runs_by_experiment(&experiment.id)?;
            let selected = match &query.run {
                Some(run) => Some(rows.iter().find(|row| row.id == *run).ok_or_else(|| {
                    ApiError(
                        StatusCode::NOT_FOUND,
                        format!("Run {run} does not belong to experiment {}", experiment.id),
                    )
                })?),
                None => rows
                    .iter()
                    .find(|row| {
                        matches!(row.status.as_str(), "submitting" | "starting" | "running")
                    })
                    .or_else(|| rows.first()),
            };
            let (monitor, monitor_error) = match selected {
                Some(run) => match crate::engine::monitor::monitor(&store, run) {
                    Ok((_, monitor)) => (crate::engine::monitor::bounded(monitor), None),
                    Err(cause) => (
                        crate::engine::monitor::offline(&store, run, system::now_ms())?,
                        Some(format!("{cause:#}")),
                    ),
                },
                None => (Value::Null, None),
            };
            let mut runs = rows
                .iter()
                .map(|row| super::ApiRun::new(&store, row))
                .collect::<Result<Vec<_>>>()?;
            if let (Some(run), Some(row)) = (runs.first_mut(), rows.first()) {
                run.run = crate::plane::Run::from_store(&store, row)?;
            }
            Ok(StatusView {
                experiment,
                parent_branch,
                project_run_command: project_command,
                runs,
                selected: selected.map(|run| run.id.clone()),
                monitor,
                monitor_error,
                scheduler: None,
            })
        })
        .await?;
        if scheduler {
            let backend = status
                .runs
                .first()
                .map_or(Value::Null, |run| run.backend.clone());
            status.scheduler = Some(slurm_scheduler(&backend).await);
        }
        Ok(status)
    }
}

async fn slurm_scheduler(backend: &Value) -> Value {
    let Some(backend) = serde_json::from_value::<compute::jobs::BackendDescriptor>(backend.clone())
        .ok()
        .filter(|backend| backend.kind == "slurm_job")
    else {
        return Value::Null;
    };
    let Ok((host, job_id)) = backend.slurm_ref() else {
        return json!({"unknown": "job not submitted"});
    };
    match tokio::time::timeout(
        Duration::from_secs(15),
        compute::jobs::slurm::diagnostics(host, job_id),
    )
    .await
    {
        Ok(Ok(details)) => json!({ "details": details }),
        Ok(Err(error)) => json!({ "unknown": error.to_string() }),
        Err(_) => json!({"unknown": "query timed out"}),
    }
}

pub(crate) struct Wake;

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Woken {
    pub(crate) run_id: String,
    pub(crate) outcome: WakeOutcome,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) enum WakeOutcome {
    Cancelled,
    Scheduled,
    Queued,
    Delivered,
}

impl Command for Wake {
    const NAME: &'static str = "experiments.wake";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/experiments/{id}/wake";
    const AGENT: Agent = Agent::CLI;
    type Path = ExperimentPath;
    type Input = ();
    type Output = Woken;
    type Error = ApiError;

    async fn handle(cx: Cx, ExperimentPath { id }: ExperimentPath, (): ()) -> ApiResult<Woken> {
        let caller = cx.caller()?;
        let api = installed()?.clone();
        let session_id = caller.chat_session_id.ok_or_else(|| {
            ApiError(
                StatusCode::BAD_REQUEST,
                "`orx exp wake` is only available inside a local `orx up` agent session.".into(),
            )
        })?;
        super::blocking_api(move || {
            let session_id = session_id.as_str();
            let store = Store::open_at(api.data_dir.clone())?;
            if store.get_chat_session(session_id)?.is_none() {
                return Err(ApiError(
                    StatusCode::GONE,
                    format!("The current chat session {session_id} no longer exists."),
                ));
            }
            crate::local::resolve::resolve_experiment(&store, &id)?;
            let run = store.latest_run_for_experiment(&id)?.ok_or_else(|| {
                ApiError(
                    StatusCode::CONFLICT,
                    format!("Experiment {id} has no runs to wake for."),
                )
            })?;
            let outcome = if run.status == "cancelled" {
                WakeOutcome::Cancelled
            } else {
                let now = system::now_ms();
                store.subscribe_run(&run.id, session_id, now)?;
                if !store::is_terminal_status(&run.status) {
                    WakeOutcome::Scheduled
                } else {
                    let body = crate::engine::notify::terminal_notice_body(&store, &run)?;
                    let terminal = store::TERMINAL;
                    if store
                        .insert_run_notice(&run.id, session_id, terminal, terminal, &body, now)?
                    {
                        notices_queued(vec![session_id.to_owned()]);
                        WakeOutcome::Queued
                    } else {
                        WakeOutcome::Delivered
                    }
                }
            };
            Ok(Woken {
                run_id: run.id,
                outcome,
            })
        })
        .await
    }
}

pub(crate) struct Estimate;

#[derive(Serialize, Deserialize, JsonSchema)]
pub(crate) struct Estimated {
    pub(crate) text: String,
}

impl Command for Estimate {
    const NAME: &'static str = "experiments.estimate";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/experiments/{id}/estimate";
    const AGENT: Agent = Agent::CLI;
    type Path = ExperimentPath;
    type Input = crate::ExpRunArgs;
    type Output = Estimated;
    type Error = ApiError;

    async fn handle(
        _: Cx,
        ExperimentPath { id }: ExperimentPath,
        mut args: crate::ExpRunArgs,
    ) -> ApiResult<Estimated> {
        args.exp_id = id;
        super::blocking_api(move || {
            let text = crate::commands::exp_estimate::estimate(args).map_err(super::refused)?;
            Ok(Estimated { text })
        })
        .await
    }
}

pub(crate) struct Milestone;

#[derive(Serialize, Deserialize, JsonSchema)]
pub(crate) struct MilestoneRequest {
    pub(crate) note: String,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub(crate) enum MilestoneNoted {
    Skipped { noted: bool, why: String },
    Noted { noted: bool },
}

impl Command for Milestone {
    const NAME: &'static str = "chat.milestone";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/milestone";
    const AGENT: Agent = Agent::CLI;
    type Path = SessionPath;
    type Input = MilestoneRequest;
    type Output = MilestoneNoted;
    type Error = ApiError;

    async fn handle(
        _: Cx,
        SessionPath { id }: SessionPath,
        request: MilestoneRequest,
    ) -> ApiResult<MilestoneNoted> {
        use crate::engine::watch::report;
        let api = installed()?;
        let note = request
            .note
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if note.is_empty() || note.chars().count() > report::MAX_NOTE {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                format!(
                    "Say what changed in at most {} characters: `orx milestone \"<what changed>\"`.",
                    report::MAX_NOTE
                ),
            ));
        }
        let store = api.store();
        // Not 404, which `orx milestone` reads as an `orx up` older than this route.
        let chat = store.get_chat_session(&id)?.ok_or_else(|| {
            ApiError(
                StatusCode::GONE,
                format!("Chat {id} no longer exists, so it has no status report."),
            )
        })?;
        Ok(match report::milestone(&store, &chat, &note)? {
            report::Milestone::Noted => MilestoneNoted::Noted { noted: true },
            report::Milestone::Skipped(why) => MilestoneNoted::Skipped { noted: false, why },
        })
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReviseRequest {
    pub(crate) experiment_id: String,
}

pub(crate) struct Revise;

#[derive(Serialize, Deserialize, JsonSchema)]
pub(crate) struct Revised {
    pub(crate) run: super::ApiRun,
    pub(crate) revising: bool,
}

impl Command for Revise {
    const NAME: &'static str = "runs.revise";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/runs/{id}/revise";
    const AGENT: Agent = Agent::CLI;
    type Path = RunPath;
    type Input = ReviseRequest;
    type Output = Revised;
    type Error = ApiError;

    async fn handle(cx: Cx, RunPath { id }: RunPath, request: ReviseRequest) -> ApiResult<Revised> {
        let caller = cx.caller()?;
        let api = installed()?;
        let run = api.run(&id)?;
        let experiment = &request.experiment_id;
        let Some(chat) = caller.chat_session_id.as_deref() else {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                format!("`orx exp revise` marks run {id} for the agent repairing its experiment; run it from that agent's chat."),
            ));
        };
        if run.experiment_id != *experiment {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                format!(
                    "Run {id} belongs to experiment {}, not {experiment}.",
                    run.experiment_id
                ),
            ));
        }
        match Phase::parse(&run.status) {
            Some(Phase::Cancelled) => {}
            Some(phase) if !phase.is_terminal() => {
                return Err(ApiError(
                    StatusCode::CONFLICT,
                    format!("Run {id} is still {}; stop it first with `orx exp cancel --run {id} --reason '…'`, then mark it.", run.status),
                ))
            }
            _ => {
                return Err(ApiError(
                    StatusCode::CONFLICT,
                    format!("Run {id} ended {}, not stopped, so there is nothing to revise; launch the next run with `orx exp run {experiment}`.", run.status),
                ))
            }
        }
        let store = api.store();
        if let Some(newest) = store
            .latest_run_for_experiment(experiment)?
            .filter(|newest| newest.id != id)
        {
            return Err(ApiError(
                StatusCode::CONFLICT,
                format!(
                    "Run {id} is not experiment {experiment}'s newest run; {} is.",
                    newest.id
                ),
            ));
        }
        let Some(turn) = store.active_chat_turn(chat)? else {
            return Err(ApiError(
                StatusCode::CONFLICT,
                format!("Chat {chat} has no turn going, so nothing would be revising run {id}."),
            ));
        };
        store.record_revision(&id, &turn)?;
        crate::engine::monitor::advance(&store, &run, system::now_ms())?;
        drop(store);
        let state = api.store().engine_run_state(&id)?;
        api.engine
            .bus
            .publish(crate::engine::bus::RunEvent::Changed {
                run_id: id.clone(),
                phase: Phase::Cancelled,
                contact: state.map_or(store::Contact::Live, |state| state.contact),
                cancelling: false,
            });
        let run = api.run(&id)?;
        let revising = api.store().run_revising(&run)?;
        Ok(Revised {
            run: api.api_run(&run)?,
            revising,
        })
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FlagRequest {
    pub(crate) flag_id: String,
    pub(crate) choice: String,
    pub(crate) reason: Option<String>,
    pub(crate) request_id: Option<String>,
}

async fn choose(
    api: &Arc<Api>,
    id: &str,
    chat: Option<&str>,
    request: FlagRequest,
) -> std::result::Result<(Value, StoredRun), ApiError> {
    use crate::engine::flags;
    let run = api.run(id)?;
    let flag_id = request.flag_id.trim();
    let choice = request.choice.as_str();
    if !matches!(choice, "keep" | "stop" | "ask") {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            format!("A flag's choice is keep, stop or ask (got \"{choice}\")."),
        ));
    }
    let (stop_words, stop) = crate::commands::exp::exp_cancel_stop(chat, request.reason.as_deref())
        .map_err(super::bad_request)?;
    let stop_words = match (chat, request.reason.as_deref().map(str::trim)) {
        (Some(_), _) => stop_words,
        (None, Some(reason)) => format!("Stopped by the user at flag {flag_id}: {reason}"),
        (None, None) => format!("Stopped by the user at flag {flag_id}."),
    };
    let reread = |store: &Store, run: &StoredRun| -> std::result::Result<Value, ApiError> {
        flags::read(store, run)?
            .into_iter()
            .find(|flag| flag["id"] == flag_id)
            .ok_or_else(|| ApiError::from(anyhow!("Run {id}'s flag {flag_id} is gone")))
    };
    let now = system::now_ms();
    let planned = {
        let store = api.store();
        plan_choice(&store, &run, flag_id, choice, chat, &request)?
    };
    let Some((choices, touched)) = planned else {
        return Ok((reread(&api.store(), &run)?, run));
    };
    let stopping = (choice == "stop").then_some((stop_words.as_str(), &stop));
    let chosen = api.store().record_flag_choices(&choices, stopping, now)?;
    match chosen {
        store::Chosen::Settled => {
            let run = api.run(id)?;
            let flag = reread(&api.store(), &run)?;
            return Err(ApiError(StatusCode::CONFLICT, settled(&run, &flag)));
        }
        store::Chosen::Repeated => {}
        store::Chosen::Recorded if choice == "stop" => {
            if let Err(error) = api.commands.cancel(&run, &stop_words, Some(&stop)).await {
                eprintln!("orx up: stopping run {id} at flag {flag_id}: {error:#}");
            }
        }
        store::Chosen::Recorded => {}
    }
    let store = api.store();
    let woken: Vec<String> = choices
        .iter()
        .flat_map(|choice| choice.wakes.iter().map(|(chat, _)| chat.clone()))
        .collect();
    for chat in &woken {
        api.chat.turns.stopped.lock().unwrap().remove(chat);
    }
    notices_queued(woken);
    for touched in &touched {
        let Some(touched) = &store.get_run(&touched.id)? else {
            continue;
        };
        crate::engine::monitor::advance(&store, touched, now)?;
        let state = store.engine_run_state(&touched.id)?;
        let phase = Phase::parse(&touched.status).unwrap_or(Phase::Running);
        api.engine
            .bus
            .publish(crate::engine::bus::RunEvent::Changed {
                run_id: touched.id.clone(),
                phase,
                contact: state.map_or(store::Contact::Live, |state| state.contact),
                cancelling: choice == "stop" && touched.id == id,
            });
    }
    let run = store
        .get_run(id)?
        .ok_or_else(|| ApiError::from(anyhow!("Run {id} is gone")))?;
    Ok((reread(&store, &run)?, run))
}

fn settled(run: &StoredRun, flag: &Value) -> String {
    let (id, exp) = (&run.id, &run.experiment_id);
    let flag_id = flag["id"].as_str().unwrap_or_default();
    let status = format!("run `orx exp status {exp} --run {id}`");
    if flag["choice"]["moot"] == true {
        format!(
            "Run {id} is already stopping, so flag {flag_id} has nothing left to choose; {status}."
        )
    } else {
        format!("Run {id}: flag {flag_id} is already settled; {status}.")
    }
}

#[allow(clippy::type_complexity)]
fn plan_choice(
    store: &Store,
    run: &StoredRun,
    flag_id: &str,
    choice: &str,
    chat: Option<&str>,
    request: &FlagRequest,
) -> std::result::Result<Option<(Vec<store::FlagChoice>, Vec<StoredRun>)>, ApiError> {
    use crate::engine::flags;
    let id = run.id.as_str();
    let exp = &run.experiment_id;
    let all = flags::read(store, run)?;
    let Some(flag) = all.iter().find(|flag| flag["id"] == flag_id) else {
        return Err(ApiError(
            StatusCode::NOT_FOUND,
            format!("Run {id} has no flag {flag_id}; run `orx exp status {exp} --run {id}` to see its flags."),
        ));
    };
    let repeated = request.request_id.as_deref().is_some_and(|request| {
        store.run_flag_events(id).is_ok_and(|events| {
            events.iter().any(|event| {
                event.kind == "choice"
                    && event.body["flagId"] == flag_id
                    && event.body["requestId"] == request
            })
        })
    });
    if repeated {
        return Ok(None);
    }
    if flags::settled(flag) {
        return Err(ApiError(StatusCode::CONFLICT, settled(run, flag)));
    }
    if choice == "stop" && store::is_terminal_status(&run.status) {
        return Err(ApiError(
            StatusCode::CONFLICT,
            format!(
                "Run {id} already ended ({}), so there is nothing to stop. Settle flag {flag_id} with `orx exp flag {id} --flag {flag_id} --keep --reason '…'` when its result stands, or fix experiment {exp} and run it again.",
                run.status
            ),
        ));
    }
    let body = |flag: &str| {
        json!({
            "flagId": flag,
            "c": choice,
            "by": if chat.is_some() { "agent" } else { "user" },
            "reason": request.reason.as_deref().map(str::trim),
            "requestId": request.request_id,
        })
    };
    let mut choices = vec![store::FlagChoice {
        run_id: id.to_owned(),
        body: body(flag_id),
        wakes: Vec::new(),
    }];
    let mut touched = vec![run.clone()];
    if choice == "ask" && chat.is_none() {
        let mut asked = vec![(run.clone(), flag.clone())];
        if let Some(look) = flag["lookId"].as_str().and_then(|look| look.parse().ok()) {
            for row in store
                .watch_look_runs(look)?
                .into_iter()
                .filter(|row| row.run_id != id)
            {
                let Some(other) = store.get_run(&row.run_id)? else {
                    continue;
                };
                let theirs = flags::read(store, &other)?;
                if let Some(open) = theirs
                    .iter()
                    .find(|f| f["lookId"] == flag["lookId"] && !flags::settled(f))
                {
                    choices.push(store::FlagChoice {
                        run_id: other.id.clone(),
                        body: body(open["id"].as_str().unwrap_or_default()),
                        wakes: Vec::new(),
                    });
                    asked.push((other.clone(), open.clone()));
                    touched.push(other);
                }
            }
        }
        for (choice, (asked_run, asked_flag)) in choices.iter_mut().zip(&asked) {
            let home = store
                .run_followers(&asked_run.id)?
                .into_iter()
                .find(|chat| {
                    store
                        .get_chat_session(chat)
                        .is_ok_and(|found| found.is_some())
                });
            let Some(home) = home else {
                return Err(ApiError(
                    StatusCode::CONFLICT,
                    format!("Run {} has no chat whose agent could look at its flag; open its experiment and ask there.", asked_run.id),
                ));
            };
            choice
                .wakes
                .push((home, flags::wake(asked_run, asked_flag, true)));
        }
    }
    Ok(Some((choices, touched)))
}

pub(crate) struct ChooseFlag;

#[derive(Serialize, Deserialize, JsonSchema)]
pub(crate) struct FlagChosen {
    pub(crate) flag: Value,
    pub(crate) run: super::ApiRun,
}

impl Command for ChooseFlag {
    const NAME: &'static str = "runs.flag";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/runs/{id}/flag";
    const AGENT: Agent = Agent::CLI;
    type Path = RunPath;
    type Input = FlagRequest;
    type Output = FlagChosen;
    type Error = ApiError;

    async fn handle(
        cx: Cx,
        RunPath { id }: RunPath,
        request: FlagRequest,
    ) -> ApiResult<FlagChosen> {
        let caller = cx.caller()?;
        let api = installed()?;
        let (flag, run) = choose(api, &id, caller.chat_session_id.as_deref(), request).await?;
        Ok(FlagChosen {
            flag,
            run: api.api_run(&run)?,
        })
    }
}

fn abandon_run(api: &Api, id: &str) -> ApiResult<()> {
    let ended = |run: &StoredRun| {
        ApiError(
            StatusCode::CONFLICT,
            format!(
                "Run {id} already ended ({}), so there is nothing to abandon.",
                run.status
            ),
        )
    };

    let run = api.run(id)?;
    if store::is_terminal_status(&run.status) {
        return Err(ended(&run));
    }
    let contact = api
        .store()
        .engine_run_state(id)?
        .map_or(Contact::Live, |state| state.contact);
    if contact == Contact::Live && api.engine.cancel_error(id).is_none() {
        return Err(ApiError(
            StatusCode::CONFLICT,
            format!("OpenResearch can reach run {id} again. Cancel it instead: `orx exp cancel --run {id}`."),
        ));
    }

    if !api.engine.abandon(id)? {
        return Err(ended(&api.run(id)?));
    }
    Ok(())
}

pub(crate) struct Abandon;

impl Command for Abandon {
    const NAME: &'static str = "runs.abandon";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/runs/{id}/abandon";
    const AGENT: Agent = Agent::CLI;
    type Path = RunPath;
    type Input = ();
    type Output = super::ApiRun;
    type Error = ApiError;

    async fn handle(_: Cx, RunPath { id }: RunPath, (): ()) -> ApiResult<super::ApiRun> {
        let api = installed()?;
        abandon_run(api, &id)?;
        Ok(api.api_run(&api.run(&id)?)?)
    }
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HostView {
    alias: String,
    root: String,
    status: HostStatus,
    #[schemars(schema_with = "system::schema::nullable::<HostClassName>")]
    class: Option<HostClassName>,
    since_ms: i64,
    #[schemars(schema_with = "system::schema::nullable::<i64>")]
    next_retry_ms: Option<i64>,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    cause: Option<String>,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum HostStatus {
    Idle,
    Connecting,
    Live,
    Backoff,
    NeedsAuth,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum HostClassName {
    Key,
    Interactive,
}

pub(crate) fn host_view(
    store: &Store,
    alias: &str,
    root: &str,
    state: &remote::transport::HostState,
) -> Result<HostView> {
    use remote::transport::{HostClass, Status};
    let class = store.host_auth(alias)?.class;
    Ok(HostView {
        alias: alias.to_owned(),
        root: root.to_owned(),
        status: match state.status {
            Status::Idle => HostStatus::Idle,
            Status::Connecting => HostStatus::Connecting,
            Status::Live => HostStatus::Live,
            Status::Backoff => HostStatus::Backoff,
            Status::NeedsAuth => HostStatus::NeedsAuth,
        },
        class: class.map(|class| match class {
            HostClass::Key => HostClassName::Key,
            HostClass::Interactive => HostClassName::Interactive,
        }),
        since_ms: state.since_ms,
        next_retry_ms: state.next_retry_ms,
        cause: state.cause.clone(),
    })
}

pub(crate) struct PendingWork;

impl Command for PendingWork {
    const NAME: &'static str = "pendingWork.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/pending-work";
    type Path = ();
    type Input = ();
    type Output = store::PendingWork;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> ApiResult<store::PendingWork> {
        Ok(installed()?.pending_work().await?)
    }
}

pub(super) struct Hosts;

impl Command for Hosts {
    const NAME: &'static str = "compute.hosts";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/compute/hosts";
    type Path = ();
    type Input = ();
    type Output = Vec<HostView>;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> ApiResult<Vec<HostView>> {
        let api = installed()?;
        let store = api.store();
        Ok(store
            .host_roots()?
            .into_iter()
            .map(|(alias, root, state)| host_view(&store, &alias, &root, &state))
            .collect::<Result<_>>()?)
    }
}

pub(super) struct RetryHost;

impl Command for RetryHost {
    const NAME: &'static str = "compute.retryHost";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/compute/hosts/{alias}/retry";
    type Path = HostAliasPath;
    type Input = ();
    type Output = HostView;
    type Error = ApiError;

    async fn handle(_: Cx, HostAliasPath { alias }: HostAliasPath, (): ()) -> ApiResult<HostView> {
        use remote::transport::{HostClass, Status};
        let api = installed()?;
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
        Ok(host_view(&api.store(), &alias, root, state)?)
    }
}

pub(super) struct Cleanup;

impl Command for Cleanup {
    const NAME: &'static str = "runs.cleanup";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/runs/{id}/cleanup";
    type Path = RunPath;
    type Input = ();
    type Output = CleanedUp;
    type Error = ApiError;

    async fn handle(_: Cx, RunPath { id }: RunPath, (): ()) -> ApiResult<CleanedUp> {
        let api = installed()?;
        let run = api.run(&id)?;
        if !store::is_terminal_status(&run.status) {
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
        Ok(CleanedUp(
            api.commands.cleanup(&WatchedRun { id, handle }).await?,
        ))
    }
}

#[derive(Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct CleanedUp(orx_host_proto::CleanupAck);

impl JsonSchema for CleanedUp {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "CleanupAck".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({ "enum": ["accepted", "nothing_lingering"] })
    }
}

#[derive(Deserialize, JsonSchema)]
pub(super) struct HostAliasPath {
    alias: String,
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub(crate) struct ComputeActionPath {
    pub(crate) action: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ComputeAction {
    Connect,
    Test,
}

#[derive(Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ComputeArgs {
    pub backend: Option<String>,
    pub host: Option<String>,
    pub container: Option<String>,
    #[serde(default)]
    pub no_container: bool,
    pub address: Option<String>,
    pub caller_python_overrides: Option<std::collections::BTreeMap<String, String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) prompt: Option<PromptEndpoint>,
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub(crate) struct PromptEndpoint {
    pub(crate) port: u16,
    pub(crate) token: String,
}

pub(crate) struct Compute;

impl Command for Compute {
    const NAME: &'static str = "compute.check";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/compute/{action}";
    const AGENT: Agent = Agent::CLI;
    type Path = ComputeActionPath;
    type Input = ComputeArgs;
    type Output = ComputeCheck;
    type Error = ApiError;

    async fn handle(
        _: Cx,
        ComputeActionPath { action }: ComputeActionPath,
        mut args: ComputeArgs,
    ) -> ApiResult<ComputeCheck> {
        let action = match action.as_str() {
            "connect" => ComputeAction::Connect,
            "test" => ComputeAction::Test,
            _ => {
                return Err(ApiError(
                    StatusCode::NOT_FOUND,
                    "Unknown compute action".into(),
                ))
            }
        };
        let api = installed()?;
        let prompt: Option<remote::transport::Prompt> = if let Some(endpoint) = args.prompt.take() {
            if action != ComputeAction::Connect
                || endpoint.port == 0
                || endpoint.token.len() < 32
                || endpoint.token.len() > 256
            {
                return Err(ApiError(
                    StatusCode::BAD_REQUEST,
                    "Incorrect prompt callback".into(),
                ));
            }
            let client = system::net::loopback_client()
                .build()
                .map_err(system::error::Error::from)?;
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
        api.commands
            .compute(action, args, prompt)
            .await
            .map(ComputeCheck)
            .map_err(super::bad_request)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct ComputeCheck(pub(crate) Value);

impl JsonSchema for ComputeCheck {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "ComputeCheck".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "object",
            "properties": {
                "ready": { "type": "boolean" },
                "error": { "type": "string" },
            },
            "required": ["ready"],
            "additionalProperties": true,
        })
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub(crate) struct LogQuery {
    pub(crate) start: u64,
    pub(crate) end: u64,
    pub(crate) ident: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct KeptRange {
    pub offset: u64,
    pub len: u64,
    pub file: PathBuf,
    pub ident: compute::api::FileIdent,
    pub eof: bool,
}

pub(crate) fn kept_ranges(data_dir: &std::path::Path, run: &str) -> Result<Vec<KeptRange>> {
    let path = data_dir.join("run-logs").join(format!("{run}.ranges.json"));
    match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .with_context(|| format!("Read the saved log ranges in {}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => {
            Err(error).with_context(|| format!("Read saved log ranges in {}", path.display()))
        }
    }
}

pub(crate) fn keep_ranges(
    data_dir: &std::path::Path,
    run: &str,
    ranges: Vec<KeptRange>,
) -> Result<()> {
    let manifest = data_dir.join("run-logs").join(format!("{run}.ranges.json"));
    let old = kept_ranges(data_dir, run)?;
    system::atomic_write_with_mode(&manifest, &serde_json::to_vec(&ranges)?, Some(0o600))?;
    for range in old {
        if !ranges.iter().any(|kept| kept.file == range.file) {
            std::fs::remove_file(range.file)?;
        }
    }
    Ok(())
}

pub(crate) fn kept_log(data_dir: &std::path::Path, run: &str) -> Result<Vec<KeptRange>> {
    let directory = data_dir.join("run-logs");
    let mut kept = kept_ranges(data_dir, run)?;
    let mut partials = Vec::new();
    for suffix in ["log", "tail.log"] {
        let marker = directory.join(format!("{run}.{suffix}.part.json"));
        let bytes = match std::fs::read(&marker) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("Read partial log range in {}", marker.display()))
            }
        };
        let (ident, offset, synced): (compute::api::FileIdent, u64, u64) =
            serde_json::from_slice(&bytes)
                .with_context(|| format!("Read the partial log range in {}", marker.display()))?;
        let part = directory.join(format!("{run}.{suffix}.part"));
        let written = match std::fs::metadata(&part) {
            Ok(metadata) => metadata.len(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        let len = synced.min(written);
        if len != 0 {
            let modified = std::fs::metadata(&marker)?.modified()?;
            partials.push((
                modified,
                suffix,
                KeptRange {
                    offset,
                    len,
                    file: part,
                    ident,
                    eof: false,
                },
            ));
        }
    }
    let newest = partials
        .iter()
        .max_by_key(|partial| partial.0)
        .map(|p| p.2.ident.clone());
    if let Some(generation) = newest {
        kept.retain(|range| range.ident == generation);
        for (_, suffix, partial) in partials.into_iter().filter(|p| p.2.ident == generation) {
            let whole = directory.join(format!("{run}.{suffix}"));
            let superseded = |range: &KeptRange| {
                range.file == whole && range.offset == partial.offset && range.len >= partial.len
            };
            if kept.iter().any(superseded) {
                continue;
            }
            kept.retain(|range| range.file != whole);
            kept.push(partial);
        }
        kept.sort_by_key(|range| range.offset);
    }
    Ok(kept)
}

pub(crate) fn kept_page(
    kept: &[KeptRange],
    range: &ByteRange,
    expected: Option<&compute::api::FileIdent>,
) -> Result<Option<LogPage>> {
    use std::io::{Read, Seek, SeekFrom};
    let known_len = kept
        .iter()
        .filter(|range| range.eof)
        .map(|range| range.offset + range.len)
        .max();
    let mut cursor = range.start;
    let mut bytes = Vec::new();
    let mut identity = None;
    let mut eof = false;
    while let Some(kept) = kept
        .iter()
        .filter(|kept| {
            kept.offset <= cursor
                && (cursor < kept.offset.saturating_add(kept.len)
                    || kept.eof && cursor == kept.offset.saturating_add(kept.len))
        })
        .max_by_key(|kept| kept.offset)
    {
        if identity.as_ref().is_some_and(|ident| *ident != kept.ident) {
            break;
        }
        if expected.is_some_and(|ident| *ident != kept.ident) {
            return Ok(Some(LogPage::Reset {
                info: Some(orx_host_proto::LogInfo {
                    ident: kept.ident.clone(),
                    len: known_len.unwrap_or(kept.offset + kept.len),
                }),
            }));
        }
        identity = Some(kept.ident.clone());
        let end = range.end.min(kept.offset + kept.len);
        let mut file = std::fs::File::open(&kept.file)
            .with_context(|| format!("Open kept log {}", kept.file.display()))?;
        file.seek(SeekFrom::Start(cursor - kept.offset))?;
        let previous = bytes.len();
        bytes.resize(previous + (end - cursor) as usize, 0);
        file.read_exact(&mut bytes[previous..])
            .with_context(|| format!("Read kept log {} at byte {cursor}", kept.file.display()))?;
        cursor = end;
        eof = kept.eof && cursor == kept.offset + kept.len;
        if cursor == range.end || eof {
            break;
        }
    }
    Ok(identity.map(|ident| LogPage::Data {
        len: known_len,
        ident,
        start: range.start,
        bytes,
        eof,
    }))
}

fn view_answer(answer: std::result::Result<Value, crate::engine::view::Refusal>) -> Response {
    use crate::engine::view::Refusal;
    match answer {
        Ok(body) => {
            let etag = body["etag"].as_str().unwrap_or_default().to_owned();
            ([(axum::http::header::ETAG, etag)], Json(body)).into_response()
        }
        Err(refusal) => {
            let (status, message) = match refusal {
                Refusal::Missing(message) => (StatusCode::NOT_FOUND, message),
                Refusal::Invalid(message) => (StatusCode::BAD_REQUEST, message),
                Refusal::Changed(message) => (StatusCode::CONFLICT, message),
                Refusal::Failed(message) => {
                    eprintln!("orx up: view: {message}");
                    (StatusCode::INTERNAL_SERVER_ERROR, message)
                }
            };
            ApiError(status, message).into_response()
        }
    }
}

async fn blocking_view(
    work: impl FnOnce() -> std::result::Result<Value, crate::engine::view::Refusal> + Send + 'static,
) -> Response {
    match tokio::task::spawn_blocking(work).await {
        Ok(answer) => view_answer(answer),
        Err(cause) => view_answer(Err(crate::engine::view::Refusal::Failed(cause.to_string()))),
    }
}

async fn view(State(api): State<Arc<Api>>, Path(id): Path<String>) -> Response {
    blocking_view(move || {
        crate::engine::view::described(&Store::open_at(api.data_dir.clone())?, &id)
    })
    .await
}

#[derive(Default, Deserialize)]
struct ViewBody {
    markup: Option<String>,
    file: Option<String>,
    patterns: Option<Value>,
    #[serde(rename = "patternFile")]
    pattern_file: Option<String>,
    config: Option<Value>,
    #[serde(rename = "configFile")]
    config_file: Option<String>,
}

async fn set_view(
    State(api): State<Arc<Api>>,
    Path(id): Path<String>,
    Json(body): Json<ViewBody>,
) -> Response {
    blocking_view(move || save_view(&api, &id, None, body)).await
}

fn save_view(
    api: &Api,
    id: &str,
    expected: Option<&str>,
    body: ViewBody,
) -> std::result::Result<Value, crate::engine::view::Refusal> {
    let store = api.store();
    let current = crate::engine::view::etag(store.experiment_monitor_settings(id)?.as_ref());
    let source = crate::engine::view::Source {
        file: body.file.as_deref(),
        patterns: body.pattern_file.as_deref(),
        config: body.config_file.as_deref(),
    };
    let saved = crate::engine::view::set(
        &store,
        id,
        expected.unwrap_or(&current),
        body.markup.as_deref(),
        body.patterns.as_ref(),
        body.config.as_ref(),
        &source,
    )?;
    if body.patterns.is_some() {
        api.commands.collect_signals_now();
    }
    match store.list_runs_by_experiment(id) {
        Ok(runs) => {
            let now = system::now_ms();
            for run in runs {
                if let Err(error) = crate::engine::monitor::advance(&store, &run, now) {
                    eprintln!("orx up: run {} after its view changed: {error:#}", run.id);
                }
            }
        }
        Err(error) => eprintln!("orx up: experiment {id} after its view changed: {error:#}"),
    }
    Ok(saved)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChartEditBody {
    markup: String,
    is_default: bool,
    block: usize,
    edit: crate::engine::view::ChartEdit,
}

async fn edit_chart(
    State(api): State<Arc<Api>>,
    Path(id): Path<String>,
    Json(body): Json<ChartEditBody>,
) -> Response {
    use crate::engine::{monitor, view};
    use view::Refusal;

    blocking_view(move || {
        let changed = || {
            Refusal::Changed(
                "The experiment's view changed. Choose the chart setting again.".into(),
            )
        };
        let (experiment, expected) = {
            let store = api.store();
            let run = store
                .get_run(&id)?
                .ok_or_else(|| Refusal::Missing(format!("Run {id} not found.")))?;
            let raw = store.experiment_monitor_settings(&run.experiment_id)?;
            let matches = match view::stored(raw.as_ref()) {
                Some(markup) => !body.is_default && markup == body.markup,
                None if body.is_default => {
                    let (_, monitor) = monitor::monitor(&store, &run)?;
                    monitor["viewFrom"]["isDefault"] == true
                        && monitor["viewFrom"]["markup"] == body.markup
                }
                None => false,
            };
            if !matches {
                return Err(changed());
            }
            (run.experiment_id, view::etag(raw.as_ref()))
        };
        let markup = view::edit_chart(&body.markup, body.block, body.edit)?;
        save_view(
            &api,
            &experiment,
            Some(&expected),
            ViewBody {
                markup: Some(markup),
                ..ViewBody::default()
            },
        )
        .map_err(|error| match error {
            Refusal::Changed(_) => changed(),
            other => other,
        })
    })
    .await
}

#[derive(Default, Deserialize)]
struct CheckBody {
    markup: Option<String>,
    file: Option<String>,
    patterns: Option<Value>,
    #[serde(rename = "patternFile")]
    pattern_file: Option<String>,
}

const CHECK_BYTES: u64 = 64 * 1024 * 1024;

async fn check_view(
    State(api): State<Arc<Api>>,
    Path(id): Path<String>,
    body: Option<Json<CheckBody>>,
) -> Response {
    let Json(body) = body.unwrap_or_default();
    inspect_view(api, id, body, false).await
}

async fn show_view(
    State(api): State<Arc<Api>>,
    caller: super::caller::Caller,
    Path(id): Path<String>,
) -> Response {
    use crate::engine::view::Refusal;
    let reading = api.clone();
    let shown = move || {
        let chat = caller.chat_session_id.as_deref().ok_or_else(|| {
            Refusal::Invalid(
                "Pass a run id: `orx exp view show RUN`. Find run ids with `orx runs <projectId>`."
                    .into(),
            )
        })?;
        let runs: Vec<String> = reading
            .store()
            .chat_shown_runs()?
            .into_iter()
            .filter(|shown| shown.session_id == chat)
            .map(|shown| shown.run.id)
            .collect();
        match runs.as_slice() {
            [shown] => Ok(shown.clone()),
            [] => Err(Refusal::Missing(
                "No run is shown in this chat. Pass its id with `orx exp view show RUN`.".into(),
            )),
            _ => Err(Refusal::Invalid(format!(
                "This chat shows several runs: {}. Choose one with `orx exp view show RUN`.",
                runs.join(", ")
            ))),
        }
    };
    let id = if id == crate::local::resolve::SHOWN_RUN {
        match tokio::task::spawn_blocking(shown).await {
            Ok(Ok(id)) => id,
            Ok(Err(refusal)) => return view_answer(Err(refusal)),
            Err(error) => {
                return ApiError::from(anyhow!("Request worker failed: {error}")).into_response()
            }
        }
    } else {
        id
    };
    inspect_view(api, id, CheckBody::default(), true).await
}

async fn inspect_view(api: Arc<Api>, id: String, body: CheckBody, show: bool) -> Response {
    use crate::engine::view::Refusal;
    let body = Arc::new(body);
    let (given, run) = (body.clone(), id.clone());
    let reading = api.clone();
    let patterns = tokio::task::spawn_blocking(move || {
        let store = reading.store();
        let row = store
            .get_run(&run)?
            .ok_or_else(|| Refusal::Missing(format!("Run {run} not found.")))?;
        let source = crate::engine::view::Source {
            file: given.file.as_deref(),
            patterns: given.pattern_file.as_deref(),
            config: None,
        };
        let fix = format!(
            "Run `orx exp view check {run} --pattern {}`.",
            given.pattern_file.as_deref().unwrap_or("PATH")
        );
        let list = match &given.patterns {
            Some(list) => list.clone(),
            None => {
                let raw = store.experiment_monitor_settings(&row.experiment_id)?;
                json!(
                    crate::engine::view::stored_patterns(&row.experiment_id, raw.as_ref())?
                        .patterns
                )
            }
        };
        let patterns = crate::engine::view::patterns(&list, &source, &fix)?.1;
        let generation = if show && patterns.is_some() {
            crate::engine::monitor::checkpoint(&store, &run)?
                .map(|snapshot| snapshot.generation.clone())
        } else {
            None
        };
        Ok::<_, Refusal>((patterns, generation))
    })
    .await
    .unwrap_or_else(|cause| Err(Refusal::Failed(cause.to_string())));
    let (patterns, generation) = match patterns {
        Ok(patterns) => patterns,
        Err(refusal) => return view_answer(Err(refusal)),
    };
    let mut pattern_error = None;
    let folded = match patterns {
        Some(patterns) => match crate::engine::view::fold_for_check(
            &id,
            patterns,
            CHECK_BYTES,
            |range, expected| {
                let (api, id) = (&api, &id);
                async move {
                    match read_log(api, id, range, expected).await {
                        Ok(Ok(page)) => Ok(page),
                        Ok(Err(Unavailable { host, .. })) => Err(anyhow!(
                            "the host {} holding it cannot be reached",
                            host.unwrap_or_default()
                        )),
                        Err(ApiError(_, message)) => Err(anyhow!("{message}")),
                    }
                }
            },
        )
        .await
        {
            Ok(folded) => Some(folded),
            Err(error) => {
                let message =
                    format!("Run {id}'s log could not be read to check its patterns: {error:#}");
                if !show {
                    return view_answer(Err(Refusal::Failed(message)));
                }
                pattern_error = Some(message);
                None
            }
        },
        None => None,
    };
    blocking_view(move || {
        let store = api.store();
        if show {
            let run = store.get_run(&id)?
                .ok_or_else(|| Refusal::Missing(format!("Run {id} not found.")))?;
            let raw = store.experiment_monitor_settings(&run.experiment_id)?;
            let (projection, monitor) = crate::engine::monitor::monitor(&store, &run)?;

            let kept = if projection.snapshot().is_none() {
                crate::engine::monitor::checkpoint(&store, &id)?
            } else { None };
            let snapshot = projection.snapshot().or(kept.as_deref());
            let configured = crate::engine::view::stored_plan(&run.experiment_id, raw.as_ref())?;
            let plan = snapshot.and_then(|snapshot| snapshot.plan.as_deref()).unwrap_or(&configured);
            let pattern_hash = crate::engine::view::stored_patterns(&run.experiment_id, raw.as_ref())?.hash();
            let folded = folded.as_ref().filter(|folded| {
                let log_changed = generation.as_deref() != snapshot.map(|snapshot| snapshot.generation.as_str());
                if log_changed {
                    pattern_error = Some(format!("The log changed while reading it. Run `orx exp view show {id}` again."));
                } else if folded.config_hash != pattern_hash {
                    pattern_error = Some(format!("Patterns changed while reading the log. Run `orx exp view show {id}` again."));
                } else { return true; }
                false
            });
            if store.experiment_monitor_settings(&run.experiment_id)? != raw {
                return Err(Refusal::Changed(format!("The view changed while reading it. Run `orx exp view show {id}` again.")));
            }
            let text = crate::engine::view::shown(
                &run, &monitor, projection.summary(), plan, folded, pattern_error.as_deref(),
            );
            return Ok(json!({"text": text}));
        }
        let source = crate::engine::view::Source {
            file: body.file.as_deref(),
            patterns: body.pattern_file.as_deref(),
            config: None,
        };
        crate::engine::view::check(
            &store,
            &id,
            body.markup.as_deref(),
            folded.as_ref(),
            &source,
        )
    })
    .await
}

#[derive(Deserialize)]
struct MonitorQuery {
    series: Option<String>,
    after: Option<f64>,
    limit: Option<usize>,
}

async fn monitor(
    State(api): State<Arc<Api>>,
    Path(id): Path<String>,
    Query(query): Query<MonitorQuery>,
    headers: axum::http::HeaderMap,
) -> Response {
    let read = tokio::task::spawn_blocking(move || -> Result<Option<_>> {
        let store = Store::open_at(api.data_dir.clone())?;
        let Some(run) = store.get_run(&id)? else {
            return Ok(None);
        };
        crate::engine::monitor::monitor(&store, &run).map(Some)
    })
    .await;
    let (projection, monitor) = match read {
        Ok(Ok(Some(read))) => read,
        Ok(Ok(None)) => {
            return ApiError(StatusCode::NOT_FOUND, "This run no longer exists.".into())
                .into_response()
        }
        Ok(Err(cause)) => {
            eprintln!("orx up: monitor: {cause:#}");
            return ApiError(StatusCode::SERVICE_UNAVAILABLE, cause.to_string()).into_response();
        }
        Err(cause) => return ApiError::from(system::error::Error::from(cause)).into_response(),
    };
    let etag = projection.etag();
    if let Some(name) = query.series {
        let page = crate::engine::monitor::series_page(
            &monitor,
            &name,
            query.after,
            query.limit.unwrap_or(2048),
        );
        return match page {
            Some(page) => ([(axum::http::header::ETAG, etag)], Json(page)).into_response(),
            None => ApiError(
                StatusCode::NOT_FOUND,
                format!("This run has no series named \"{name}\"."),
            )
            .into_response(),
        };
    }
    if headers
        .get(axum::http::header::IF_NONE_MATCH)
        .is_some_and(|tag| tag.as_bytes() == etag.as_bytes())
    {
        return (StatusCode::NOT_MODIFIED, [(axum::http::header::ETAG, etag)]).into_response();
    }
    let body = crate::engine::monitor::bounded(monitor);
    ([(axum::http::header::ETAG, etag)], Json(body)).into_response()
}

pub(crate) struct RunLog;

impl Command for RunLog {
    const NAME: &'static str = "runs.log";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/runs/{id}/log";
    const AGENT: Agent = Agent::CLI;
    type Path = RunPath;
    type Input = LogQuery;
    type Output = RunLogPage;
    type Error = RunError;

    async fn handle(
        _: Cx,
        RunPath { id }: RunPath,
        query: LogQuery,
    ) -> std::result::Result<RunLogPage, RunError> {
        let api = installed()?;
        let expected = query
            .ident
            .map(compute::api::FileIdent::try_from)
            .transpose()
            .map_err(super::bad_request)?;
        let range = ByteRange {
            start: query.start,
            end: query.end,
        };
        let page = read_log(api, &id, range, expected)
            .await?
            .map_err(RunError::Unavailable)?;
        let kept = match &page {
            LogPage::Data { ident, .. } => Some(
                kept_log(&api.data_dir, &id)?
                    .iter()
                    .filter(|range| range.ident == *ident)
                    .map(|range| [range.offset, range.offset + range.len])
                    .collect(),
            ),
            LogPage::Reset { .. } => None,
        };
        Ok(RunLogPage { page, kept })
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct RunLogPage {
    #[serde(flatten)]
    pub(crate) page: LogPage,
    #[serde(skip_serializing_if = "Option::is_none")]
    kept: Option<Vec<[u64; 2]>>,
}

impl JsonSchema for RunLogPage {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "RunLogPage".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let offset = schemars::json_schema!({ "type": "integer", "minimum": 0 });
        let range = schemars::json_schema!({
            "type": "array",
            "prefixItems": [offset, offset],
            "minItems": 2,
            "maxItems": 2,
        });
        schemars::json_schema!({
            "oneOf": [
                {
                    "type": "object",
                    "properties": {
                        "kind": { "const": "data" },
                        "len": { "type": ["integer", "null"], "minimum": 0 },
                        "ident": { "type": "string" },
                        "start": { "type": "integer", "minimum": 0 },
                        "data": { "type": "string" },
                        "eof": { "type": "boolean" },
                        "kept": { "type": "array", "items": range },
                    },
                    "required": ["kind", "len", "ident", "start", "data", "eof", "kept"],
                },
                {
                    "type": "object",
                    "properties": {
                        "kind": { "const": "reset" },
                        "info": {
                            "oneOf": [
                                {
                                    "type": "object",
                                    "properties": {
                                        "ident": { "type": "string" },
                                        "len": { "type": "integer", "minimum": 0 },
                                    },
                                    "required": ["ident", "len"],
                                },
                                { "type": "null" },
                            ],
                        },
                    },
                    "required": ["kind", "info"],
                },
            ],
        })
    }
}

pub(crate) struct ReadLog;

impl Command for ReadLog {
    const NAME: &'static str = "runs.readLog";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/runs/{id}/log/read";
    const AGENT: Agent = Agent::CLI;
    type Path = RunPath;
    type Input = ();
    type Output = super::OkReply;
    type Error = ApiError;

    async fn handle(cx: Cx, RunPath { id }: RunPath, (): ()) -> ApiResult<super::OkReply> {
        let caller = cx.caller()?;
        let api = installed()?.clone();
        super::blocking_api(move || {
            let store = Store::open_at(api.data_dir.clone())?;
            let run = crate::local::resolve::resolve_run(&store, &id)?;
            if let Some(chat) = &caller.chat_session_id {
                if store::is_terminal_status(&run.status)
                    && !store.collection_pending(&run.id, store::CollectionKind::Log)?
                {
                    store.result_read_by_agent(&run.id, chat, system::now_ms())?;
                }
            }
            Ok(super::OK)
        })
        .await
    }
}

async fn read_log(
    api: &Api,
    id: &str,
    range: ByteRange,
    expected: Option<compute::api::FileIdent>,
) -> ApiResult<std::result::Result<LogPage, Unavailable>> {
    if range.end < range.start || range.end - range.start > orx_host_proto::MAX_PAGE_LEN {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "Choose a log range of at most 1 MiB".into(),
        ));
    }
    let run = api.run(id)?;
    let terminal = store::is_terminal_status(&run.status)
        && !api
            .store()
            .collection_pending(id, store::CollectionKind::Log)?;
    let kept = kept_log(&api.data_dir, id)?;
    match kept_page(&kept, &range, expected.as_ref())? {
        Some(LogPage::Data {
            len,
            ident,
            start,
            bytes,
            eof,
        }) => {
            let filled = start + bytes.len() as u64 == range.end;
            if !bytes.is_empty() || filled || eof && terminal {
                return Ok(Ok(LogPage::Data {
                    len,
                    ident,
                    start,
                    bytes,
                    eof: eof && (terminal || filled),
                }));
            }
        }
        Some(reset) => return Ok(Ok(reset)),
        None => {}
    }

    let legacy_log = api.data_dir.join("run-logs").join(format!("{id}.log"));
    if !compute::handle::is_engine_row(&run)
        && (legacy_log.is_file() || legacy_log.with_extension("cursor.json").is_file())
    {
        let snapshot = remote::ssh::service::logs::read_from(
            &api.data_dir,
            id,
            range.start,
            range.end - range.start,
            None,
        )?;
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(snapshot.generation.as_bytes());
        let ident = compute::api::FileIdent {
            dev: 0,
            ino: u64::from_be_bytes(digest[..8].try_into().unwrap()),
        };
        if snapshot.offset != range.start || expected.as_ref().is_some_and(|e| *e != ident) {
            return Ok(Ok(LogPage::Reset {
                info: Some(orx_host_proto::LogInfo {
                    ident,
                    len: snapshot.size,
                }),
            }));
        }
        let eof = snapshot.offset + snapshot.bytes.len() as u64 >= snapshot.size;
        return Ok(Ok(LogPage::Data {
            len: Some(snapshot.size),
            ident,
            start: range.start,
            bytes: snapshot.bytes,
            eof,
        }));
    }

    let Some(handle) = handle_of(&run) else {
        let message = if terminal {
            "This run never started, so it has no log"
        } else {
            "This run hasn't started yet, so it has no log"
        };
        return Err(ApiError(StatusCode::NOT_FOUND, message.into()));
    };
    let fetch = async {
        let backend = api.commands.backend(&run)?;
        let watched = WatchedRun {
            id: id.to_owned(),
            handle,
        };
        let page = backend
            .read_log(&watched, LogFile::Log, range, expected.as_ref())
            .await;
        if terminal {
            backend.unwatch(&watched).await;
        }
        page
    }
    .await;
    let error = match fetch {
        Ok(page) => return Ok(Ok(page)),
        Err(error) => error,
    };
    let transport = error.chain().any(|cause| {
        cause.downcast_ref::<std::io::Error>().is_some_and(|error| {
            matches!(
                error.kind(),
                std::io::ErrorKind::ConnectionRefused
                    | std::io::ErrorKind::ConnectionAborted
                    | std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::NotConnected
                    | std::io::ErrorKind::BrokenPipe
                    | std::io::ErrorKind::TimedOut
            )
        }) || cause
            .downcast_ref::<reqwest::Error>()
            .is_some_and(|error| error.is_connect() || error.is_timeout())
    });
    let state = error
        .downcast_ref::<remote::transport::Unavailable>()
        .map(|error| &error.state);
    if state.is_none() && !transport {
        return Err(super::bad_request(error));
    }
    let contact = if state.is_some_and(|state| state.status == remote::transport::Status::NeedsAuth)
    {
        "needs_auth"
    } else {
        "unreachable"
    };
    let since = state
        .map(|state| state.since_ms)
        .filter(|since| *since > 0)
        .unwrap_or_else(system::now_ms);
    let host = super::run_host(&api.store(), &run).ok().flatten();
    Ok(Err(Unavailable {
        host,
        since,
        contact,
    }))
}

struct Subscription {
    api: Arc<Api>,
    _log: Option<Box<dyn Send>>,
}
impl Drop for Subscription {
    fn drop(&mut self) {
        self.api.clients.fetch_sub(1, Ordering::SeqCst);
    }
}

async fn events(
    State(api): State<Arc<Api>>,
    Query(filter): Query<Filter>,
) -> ApiResult<Sse<impl Stream<Item = std::result::Result<Event, Infallible>>>> {
    // Subscribe before taking the snapshot so a concurrent commit cannot be lost.
    let receiver = api.engine.bus.subscribe();
    let rows = filter.rows(&api)?;
    let snapshot = if filter.wait {
        let values: Result<Vec<_>> = rows.iter().map(|run| api.view(run)).collect();
        Some(Ok(Event::default()
            .event("snapshot")
            .data(json!({"snapshot":values?}).to_string())))
    } else {
        None
    };
    let completed: HashSet<_> = rows
        .iter()
        .filter(|run| store::is_terminal_status(&run.status))
        .map(|run| run.id.clone())
        .collect();
    let initial = if filter.wait && filter.project.is_some() && filter.experiment.is_none() {
        rows.iter()
            .all(|run| store::is_terminal_status(&run.status))
            .then(|| json!({"drained":true}))
    } else if filter.wait {
        rows.first()
            .filter(|run| store::is_terminal_status(&run.status))
            .map(|run| api.view(run))
            .transpose()?
    } else if filter.run.is_some() {
        rows.first().map(|run| api.view(run)).transpose()?
    } else {
        None
    };
    let log = if filter.follow {
        Some(
            api.commands.follow_log(
                filter
                    .run
                    .as_deref()
                    .ok_or_else(|| anyhow!("Following logs requires a run id"))?,
            )?,
        )
    } else {
        None
    };
    api.clients.fetch_add(1, Ordering::SeqCst);
    let subscription = Subscription { api, _log: log };
    if super::IDLE_EXIT.load(Ordering::SeqCst) {
        return Err(anyhow!("Run engine is shutting down").into());
    }
    let stream = futures::stream::unfold(
        (subscription, receiver, filter, initial, false, completed),
        |(subscription, mut receiver, filter, initial, done, completed)| async move {
            if done {
                return None;
            }
            if let Some(initial) = initial {
                let done = filter.wait;
                return Some((
                    Ok(Event::default().event("run").data(initial.to_string())),
                    (subscription, receiver, filter, None, done, completed),
                ));
            }
            loop {
                let api = &subscription.api;
                let result = match receiver.recv().await {
                    Ok(event @ (RunEvent::Changed { .. } | RunEvent::Grew { .. })) => {
                        let run_id = match &event {
                            RunEvent::Changed { run_id, .. } | RunEvent::Grew { run_id, .. } => {
                                run_id
                            }
                            _ => unreachable!(),
                        };
                        api.run(run_id).and_then(|run| {
                            if !filter.matches(&run) || filter.wait && completed.contains(run_id) {
                                return Ok(None);
                            }
                            if filter.wait && filter.experiment.is_some() {
                                let rows = filter.rows(api)?;
                                if rows.first().is_none_or(|latest| latest.id != run.id) {
                                    return Ok(None);
                                }
                            }
                            let mut value = api.view(&run)?;
                            match &event {
                                RunEvent::Changed {
                                    phase,
                                    contact,
                                    cancelling,
                                    ..
                                } => {
                                    value["status"] = json!(phase.as_str());
                                    value["contact"] = serde_json::to_value(contact)?;
                                    value["cancelling"] = json!(cancelling);
                                    value["event"] = json!("changed");
                                }
                                RunEvent::Grew { file, len, .. } => {
                                    if filter.wait {
                                        return Ok(None);
                                    }
                                    value["file"] = serde_json::to_value(file)?;
                                    value["len"] = json!(len);
                                }
                                _ => unreachable!(),
                            }
                            Ok(Some(value))
                        })
                    }
                    Ok(
                        RunEvent::Notices { .. }
                        | RunEvent::Host { .. }
                        | RunEvent::Monitor { .. }
                        | RunEvent::FlagReview { .. }
                        | RunEvent::LogCollection { .. },
                    ) => continue,
                    Err(broadcast::error::RecvError::Closed) => return None,
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        if filter.wait {
                            filter.rows(api).and_then(|rows| {
                                rows.iter()
                                    .find(|run| {
                                        store::is_terminal_status(&run.status)
                                            && !completed.contains(&run.id)
                                    })
                                    .map(|run| api.view(run))
                                    .transpose()
                            })
                        } else {
                            Ok(Some(json!({"resync":true})))
                        }
                    }
                };
                match result {
                    Ok(Some(value)) => {
                        let done = filter.wait
                            && store::is_terminal_status(
                                value["status"].as_str().unwrap_or_default(),
                            );
                        return Some((
                            Ok(Event::default().event("run").data(value.to_string())),
                            (subscription, receiver, filter, None, done, completed),
                        ));
                    }
                    Ok(None) => continue,
                    Err(error) => {
                        return Some((
                            Ok(Event::default().event("error").data(error.to_string())),
                            (subscription, receiver, filter, None, true, completed),
                        ))
                    }
                }
            }
        },
    );
    let stream = futures::stream::iter(snapshot).chain(stream);
    Ok(Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15))))
}

#[derive(Default)]
pub(crate) struct Idle {
    since: Option<Duration>,
}
impl Idle {
    pub fn should_exit(&mut self, now: Duration, busy: bool) -> bool {
        if busy {
            self.since = None;
            return false;
        }
        now.saturating_sub(*self.since.get_or_insert(now)) >= Duration::from_secs(600)
    }

    pub async fn check(&mut self, api: &Api, now: Duration) -> Result<bool> {
        Ok(self.should_exit(
            now,
            api.busy().await? || super::ACTIVE.load(Ordering::SeqCst) != 0,
        ))
    }
}
