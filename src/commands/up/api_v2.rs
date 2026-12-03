use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use axum::extract::{Path, Query, Request, State};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use futures::{Stream, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::broadcast;

use crate::engine::bus::RunEvent;
use crate::engine::{handle_of, Backend, ByteRange, Engine, LogFile, LogPage, Phase, WatchedRun};
use crate::error::{anyhow, Context, Result};
use crate::store::{Contact, Store, StoredRun};

static SERVER: OnceLock<(Arc<Api>, Router)> = OnceLock::new();

#[async_trait]
pub(crate) trait Commands: Send + Sync {
    async fn run(&self, args: crate::ExpRunArgs, admission: Box<dyn Send>) -> Result<String>;
    fn backend(&self, run: &StoredRun) -> Result<Arc<dyn Backend>>;
    async fn cancel(
        &self,
        run: &StoredRun,
        reason: &str,
        stop: Option<&crate::store::StopContext>,
    ) -> Result<()>;
    async fn cleanup(&self, run: &WatchedRun) -> Result<Value>;
    async fn compute(
        &self,
        action: &str,
        args: Value,
        prompt: Option<crate::engine::transport::Prompt>,
    ) -> Result<Value>;
    fn follow_log(&self, run: &str) -> Result<Box<dyn Send>>;
    fn collect_signals_now(&self);
    fn host_states(&self, alias: &str) -> Vec<(String, crate::engine::transport::HostState)>;
    async fn retry_host(&self, alias: &str);
    fn host_target(&self, host: &str, slurm: bool) -> Result<crate::jobs::ssh::SshTarget>;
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

    async fn launch(&self, mut args: crate::ExpRunArgs) -> Result<(String, String, Vec<String>)> {
        let experiment = self
            .store()
            .get_local_experiment(&args.exp_id)?
            .ok_or_else(|| anyhow!("Local experiment {} not found.", args.exp_id))?;
        let project = experiment.project_id.clone();
        let admission = (self.admit)(&project)?;
        crate::local::apply_compute_default(
            &self.store(),
            &project,
            &mut args.backend,
            &mut args.flavor,
        )?;
        let backend = args.backend.get_or_insert_with(|| "local".into()).clone();
        crate::compute::validate_run_args(&args)?;
        let warnings = {
            let store = self.store();
            let mut warnings = crate::local::trackio::launch_warnings(&store, &project, &backend)?;
            warnings.extend(store.get_local_project(&project)?.and_then(|project| {
                crate::local::experiments::legacy_root_warning(&project, &experiment)
            }));
            warnings
        };
        super::require_caller_settings(&args, &super::absolute_config_dir()).await?;
        let chat = args.chat_session_id.clone();
        let id = self.commands.run(args, admission).await?;
        if let Some(chat) = chat {
            if let Err(error) = crate::engine::watch::report::after_turn(&self.store(), &chat) {
                eprintln!("orx up: report: marking chat {chat}'s launch of run {id}: {error:#}");
            }
        }
        Ok((id, backend, warnings))
    }

    fn run(&self, id: &str) -> Result<StoredRun> {
        self.store()
            .get_run(id)?
            .ok_or_else(|| anyhow!("Run {id} not found"))
    }

    fn view(&self, run: &StoredRun) -> Result<Value> {
        let state = self.store().engine_run_state(&run.id)?;
        let cancelling = !Phase::parse(&run.status).is_some_and(Phase::is_terminal)
            && (run.cancel_requested
                || state
                    .as_ref()
                    .is_some_and(|state| state.cancel_accepted_at.is_some()));
        let mut value = serde_json::to_value(run)?;
        let started_at = state.as_ref().and_then(|state| state.started_at);
        value["startedAt"] = json!(started_at);
        let launch = state.as_ref().and_then(|state| state.launch.as_ref());
        if let Some(backend) = crate::store::public_backend(&run.backend_json, launch) {
            value["backendJson"] = json!(backend.to_string());
        }
        value["cancelUnconfirmed"] = json!(state
            .as_ref()
            .and_then(|state| state.cancel_unconfirmed.as_ref()));
        value["waitingReason"] = json!(state
            .as_ref()
            .and_then(|state| state.waiting_reason.as_ref()));
        value["contact"] =
            serde_json::to_value(state.map_or(Contact::Live, |state| state.contact))?;
        if let Some((failed, error)) = self.store().log_collection(&run.id)? {
            value["logCollection"] = json!(if failed { "failed" } else { "pending" });
            value["logCollectionError"] = json!(error);
        }
        value["host"] = json!(super::run_host(&self.store(), run)?);
        value["cancelling"] = json!(cancelling);
        value["cancelError"] = json!(self.engine.cancel_error(&run.id));
        value["durationSecs"] = json!(crate::local::run_duration_ms(run, started_at) / 1000);
        value["updatedDisplay"] = json!(crate::local::fmt_ago(run.updated_at));
        value["monitor"] = json!(super::run_monitor_summary(&self.store(), run));
        value["outcome"] = json!(super::run_outcome(&self.store(), run));
        Ok(value)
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
                    if run.after_quit != crate::store::AfterQuit::NeedsApp {
                        continue;
                    }
                    let stored = match self.run(&run.run_id) {
                        Ok(stored) => stored,
                        Err(error) => {
                            eprintln!("orx up: could not stop run {}: {error:#}", run.run_id);
                            continue;
                        }
                    };
                    let launched = crate::engine::handle_of(&stored).is_some();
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

                let poll = tokio::time::sleep(crate::config::paced(Duration::from_millis(250)));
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

    pub(crate) async fn pending_work(&self) -> Result<crate::store::PendingWork> {
        let working = self.chat.busy_sessions().await;
        let stopped = self.chat.stopped_by_restart().await;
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
        .set((
            api.clone(),
            routes(api.clone()).merge(dashboard_routes(api)),
        ))
        .map_err(|_| anyhow!("API v2 is already installed"))
}

pub(crate) fn router() -> Router {
    Router::new().route("/api/{*path}", axum::routing::any(dispatch))
}

async fn dispatch(mut request: Request) -> Response {
    use tower::ServiceExt;
    match SERVER.get() {
        Some((_, app)) => {
            // The inner router must not inherit the outer wildcard's path captures.
            request.extensions_mut().clear();
            app.clone().oneshot(request).await.unwrap()
        }
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            "Run engine is not initialized",
        )
            .into_response(),
    }
}

fn dashboard_routes(api: Arc<Api>) -> Router {
    Router::new()
        .route("/api/runs/{id}/log", get(log))
        .route("/api/runs/{id}/log/read", post(read_log_summary))
        .route("/api/runs/{id}/monitor", get(monitor))
        .route("/api/runs/{id}/view/chart", patch(edit_chart))
        .route("/api/runs/{id}/media", get(run_image))
        .route("/api/runs/{id}/look", post(look_now))
        .route("/api/runs/{id}/flag", post(choose_flag))
        .route("/api/runs/{id}/abandon", post(abandon))
        .route("/api/runs/{id}/revise", post(revise))
        .route("/api/runs/{id}/cleanup", post(cleanup))
        .route("/api/runs/{id}/view/check", post(check_view))
        .route("/api/runs/{id}/view/show", get(show_view))
        .route(
            "/api/experiments/{id}/view",
            get(view).head(view_etag).put(set_view),
        )
        .route("/api/experiments/{id}/status", get(experiment_status))
        .route("/api/experiments/{id}/cancel", post(cancel_experiment))
        .route("/api/experiments/{id}/wake", post(wake))
        .route("/api/experiments/{id}/estimate", post(estimate))
        .route("/api/pending-work", get(dashboard_pending_work))
        .route("/api/compute/hosts", get(hosts))
        .route("/api/compute/hosts/{alias}/retry", post(retry_host))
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
) -> std::result::Result<Response, super::ApiError> {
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
    expected: Option<crate::engine::FileIdent>,
) -> Result<LogPage> {
    let Ok(api) = installed() else {
        let data_dir = crate::store::data_dir();
        return kept_page(&kept_log(&data_dir, id)?, &range, expected.as_ref())?
            .ok_or_else(|| anyhow!("This computer keeps none of run {id}'s log"));
    };
    read_log(api, id, range, expected)
        .await
        .map_err(|failure| match failure {
            Failure::Message(_, message) => anyhow!("{message}"),
            Failure::Unavailable { host, .. } => anyhow!(
                "The log is on {}, which is out of contact",
                host.as_deref().unwrap_or("the run's machine")
            ),
        })
}

async fn look_now(
    State(api): State<Arc<Api>>,
    Path(id): Path<String>,
) -> Result<Response, super::ApiError> {
    use crate::engine::watch::LookNow;
    tokio::task::spawn_blocking(move || {
        let store = Store::open_at(api.data_dir.clone())?;
        let run = store
            .get_run(&id)?
            .ok_or_else(|| super::not_found(&format!("Run {id}")))?;
        match crate::engine::watch::look_now(&store, &run) {
            Ok(look) => Ok((StatusCode::ACCEPTED, Json(look)).into_response()),
            Err(LookNow::TooSoon(at)) => Ok((
                StatusCode::CONFLICT,
                Json(json!({"error": format!("The next look can start at {}.", crate::engine::monitor::clock_text(at)), "notBefore": at})),
            ).into_response()),
            Err(LookNow::NotWatched(why)) => Err(super::ApiError(StatusCode::CONFLICT, why)),
            Err(LookNow::Failed(error)) => Err(error.into()),
        }
    })
    .await
    .context("Couldn't ask for a look")?
}

pub(crate) fn notices_queued(chats: Vec<String>) {
    if let (Ok(api), false) = (installed(), chats.is_empty()) {
        api.engine.bus.publish(RunEvent::Notices { chats });
    }
}

pub(crate) fn flag_turn_changed(store: &Store, turn_id: &str) {
    match store.flag_notice_runs_for_turn(turn_id) {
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

fn installed() -> Result<&'static Arc<Api>> {
    SERVER
        .get()
        .map(|(api, _)| api)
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

pub(crate) async fn launch(args: crate::ExpRunArgs) -> Result<StoredRun> {
    let api = installed()?;
    let (id, _, _) = api.launch(args).await?;
    api.run(&id)
}

pub(crate) async fn cancel_run(
    run: &StoredRun,
    reason: &str,
    stop: Option<&crate::store::StopContext>,
) -> Result<()> {
    installed()?.commands.cancel(run, reason, stop).await
}

pub(crate) fn host_target(host: &str, slurm: bool) -> Result<crate::jobs::ssh::SshTarget> {
    installed()?.commands.host_target(host, slurm)
}

pub(crate) async fn check_compute(
    action: &str,
    args: Value,
    prompt: Option<crate::engine::transport::Prompt>,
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

fn routes(api: Arc<Api>) -> Router {
    Router::new()
        .route("/api/v2/runs", get(runs).post(run))
        .route("/api/v2/runs/{id}/log", get(log))
        .route("/api/v2/chats/{id}/milestone", post(milestone))
        .route("/api/v2/events", get(events))
        .route("/api/v2/compute/{action}", post(compute))
        .route_layer(middleware::from_fn(authenticate))
        .route("/api/v2/hello", get(hello))
        .with_state(api)
}

pub(crate) fn is_server_token(headers: &axum::http::HeaderMap) -> bool {
    use sha2::{Digest, Sha256};
    let Ok(api) = installed() else {
        return false;
    };
    let provided = headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "));
    !api.token.is_empty()
        && provided.is_some_and(|provided| {
            let left = Sha256::digest(provided.as_bytes());
            let right = Sha256::digest(api.token.as_bytes());
            left.iter()
                .zip(right)
                .fold(0u8, |diff, (a, b)| diff | (a ^ b))
                == 0
        })
}

async fn authenticate(request: Request, next: Next) -> Response {
    if !is_server_token(request.headers()) {
        return (StatusCode::UNAUTHORIZED, "Server bearer token required").into_response();
    }
    if !request
        .headers()
        .contains_key(super::caller::VERSION_HEADER)
    {
        return (
            StatusCode::CONFLICT,
            Json(json!({"error": format!(
                "This orx is older than OpenResearch {}, and they must match. Update this orx: run `orx update`, then try again.",
                env!("CARGO_PKG_VERSION")
            )})),
        )
            .into_response();
    }
    next.run(request).await
}

type ApiResult<T> = std::result::Result<T, Failure>;
enum Failure {
    Message(StatusCode, String),
    Unavailable {
        host: Option<String>,
        since: i64,
        contact: &'static str,
    },
}
impl From<crate::error::Error> for Failure {
    fn from(error: crate::error::Error) -> Self {
        Self::Message(StatusCode::BAD_REQUEST, error.to_string())
    }
}
impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        match self {
            Self::Message(status, message) => (status, message).into_response(),
            Self::Unavailable { host, since, contact } => (StatusCode::SERVICE_UNAVAILABLE, Json(json!({
                "error": "Page not on this computer", "host": host, "since": since, "contact": contact,
            }))).into_response(),
        }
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
        return Err(Failure::Message(
            StatusCode::BAD_REQUEST,
            "Supply a discovery nonce".into(),
        ));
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
        let store = api.store();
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
            store.list_runs(usize::MAX)?
        };
        Ok(rows.into_iter().filter(|run| self.matches(run)).collect())
    }
}

async fn runs(State(api): State<Arc<Api>>, Query(filter): Query<Filter>) -> ApiResult<Json<Value>> {
    let titles: HashMap<_, _> = if let Some(project) = &filter.project {
        api.store()
            .list_experiments_by_project(project)?
            .into_iter()
            .map(|exp| (exp.id.clone(), exp.display_name().to_string()))
            .collect()
    } else {
        HashMap::new()
    };
    let runs: Result<Vec<_>> = filter.rows(&api)?.iter().map(|run| api.view(run)).collect();
    Ok(Json(json!({"runs":runs?, "titles":titles})))
}
async fn run(
    State(api): State<Arc<Api>>,
    Json(args): Json<crate::ExpRunArgs>,
) -> ApiResult<Json<Value>> {
    let experiment = args.exp_id.clone();
    let (id, backend, warnings) = api.launch(args).await?;
    let mut view = api.view(&api.run(&id)?)?;
    view["warnings"] = json!(warnings);
    view["backend"] = json!(backend);
    view["demoRunLabel"] = json!(api
        .store()
        .get_local_experiment(&experiment)?
        .as_ref()
        .and_then(crate::local::demo::run_label));
    Ok(Json(view))
}
pub(crate) fn run_view(id: &str) -> Result<Value> {
    let api = installed()?;
    api.view(&api.run(id)?)
}

#[derive(Default, Deserialize)]
struct CancelExperimentRequest {
    reason: Option<String>,
}

async fn cancel_experiment(
    State(api): State<Arc<Api>>,
    caller: super::caller::Caller,
    Path(id): Path<String>,
    request: Option<Json<CancelExperimentRequest>>,
) -> ApiResult<Json<Value>> {
    let Json(request) = request.unwrap_or_default();
    let in_flight: Vec<StoredRun> = {
        let store = api.store();
        crate::local::resolve::resolve_experiment(&store, &id)
            .map_err(|error| Failure::Message(StatusCode::NOT_FOUND, error.to_string()))?;
        store
            .list_runs_by_experiment(&id)?
            .into_iter()
            .filter(|run| !Phase::parse(&run.status).is_some_and(Phase::is_terminal))
            .collect()
    };
    if in_flight.is_empty() {
        return Err(Failure::Message(
            StatusCode::CONFLICT,
            format!("No run in flight for experiment {id}."),
        ));
    }
    let (reason, stop) = crate::commands::exp::exp_cancel_stop(
        caller.chat_session_id.as_deref(),
        request.reason.as_deref(),
    )
    .map_err(|why| Failure::Message(StatusCode::BAD_REQUEST, why))?;
    let mut runs = Vec::new();
    for run in &in_flight {
        api.commands.cancel(run, &reason, Some(&stop)).await?;
        runs.push(api.view(&api.run(&run.id)?)?);
    }
    Ok(Json(json!({ "runs": runs })))
}

#[derive(Deserialize)]
struct StatusQuery {
    #[serde(default)]
    scheduler: bool,
}

async fn experiment_status(
    State(api): State<Arc<Api>>,
    Path(id): Path<String>,
    Query(query): Query<StatusQuery>,
) -> ApiResult<Json<Value>> {
    let (experiment, parent_branch, project_command, rows) = {
        let store = api.store();
        let experiment = crate::local::resolve::resolve_experiment(&store, &id)
            .map_err(|error| Failure::Message(StatusCode::NOT_FOUND, error.to_string()))?;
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
        (experiment, parent_branch, project_command, rows)
    };
    let mut runs = Vec::new();
    for row in &rows {
        let mut view = api.view(row)?;
        view["logError"] = json!(crate::plane::Run::from_store(&api.store(), row)?.log_error);
        runs.push(view);
    }
    let scheduler = match runs.first() {
        Some(latest) if query.scheduler => slurm_scheduler(&latest["backendJson"]).await,
        _ => Value::Null,
    };
    Ok(Json(json!({
        "experiment": experiment,
        "displayName": experiment.display_name(),
        "parentBranch": parent_branch,
        "projectRunCommand": project_command,
        "runs": runs,
        "scheduler": scheduler,
    })))
}

async fn slurm_scheduler(backend: &Value) -> Value {
    let Some(backend) = backend
        .as_str()
        .and_then(|backend| crate::jobs::BackendDescriptor::parse(backend).ok())
        .filter(|backend| backend.kind == "slurm_job")
    else {
        return Value::Null;
    };
    let Ok((host, job_id)) = backend.slurm_ref() else {
        return json!({"unknown": "job not submitted"});
    };
    match tokio::time::timeout(
        Duration::from_secs(15),
        crate::jobs::slurm::diagnostics(host, job_id),
    )
    .await
    {
        Ok(Ok(details)) => json!({ "details": details }),
        Ok(Err(error)) => json!({ "unknown": error.to_string() }),
        Err(_) => json!({"unknown": "query timed out"}),
    }
}

async fn wake(
    State(api): State<Arc<Api>>,
    caller: super::caller::Caller,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let refused = |status, why: String| Failure::Message(status, why);
    let session_id = caller.chat_session_id.as_deref().ok_or_else(|| {
        refused(
            StatusCode::BAD_REQUEST,
            "`orx exp wake` is only available inside a local `orx up` agent session.".into(),
        )
    })?;
    let store = api.store();
    if store.get_chat_session(session_id)?.is_none() {
        return Err(refused(
            StatusCode::GONE,
            format!("The current chat session {session_id} no longer exists."),
        ));
    }
    crate::local::resolve::resolve_experiment(&store, &id)
        .map_err(|error| refused(StatusCode::NOT_FOUND, error.to_string()))?;
    let run = store.latest_run_for_experiment(&id)?.ok_or_else(|| {
        refused(
            StatusCode::CONFLICT,
            format!("Experiment {id} has no runs to wake for."),
        )
    })?;
    let outcome = if run.status == "cancelled" {
        "cancelled"
    } else {
        let now = crate::store::now_ms();
        store.subscribe_run(&run.id, session_id, now)?;
        if !crate::local::is_terminal(&run.status) {
            "scheduled"
        } else {
            let body = store.terminal_notice_body(&run)?;
            let terminal = crate::store::TERMINAL;
            if store.insert_run_notice(&run.id, session_id, terminal, terminal, &body, now)? {
                notices_queued(vec![session_id.to_owned()]);
                "queued"
            } else {
                "delivered"
            }
        }
    };
    Ok(Json(json!({ "runId": run.id, "outcome": outcome })))
}

async fn estimate(
    State(api): State<Arc<Api>>,
    Path(id): Path<String>,
    Json(mut args): Json<crate::ExpRunArgs>,
) -> ApiResult<Json<Value>> {
    args.exp_id = id;
    let mut estimate = crate::commands::exp_estimate::plan(&api.store(), &mut args)?;
    let quote = crate::commands::exp_estimate::quote(&args).await;
    if let (Some(estimate), Value::Object(quote)) = (estimate.as_object_mut(), quote) {
        estimate.extend(quote);
    }
    Ok(Json(estimate))
}
#[derive(Deserialize)]
struct MilestoneRequest {
    note: String,
}

async fn milestone(
    State(api): State<Arc<Api>>,
    Path(id): Path<String>,
    Json(request): Json<MilestoneRequest>,
) -> ApiResult<Json<Value>> {
    use crate::engine::watch::report;
    let refused = |status, why: String| Failure::Message(status, why);
    let busy = |error: crate::error::Error| {
        if crate::store::is_db_locked(&error) {
            refused(StatusCode::SERVICE_UNAVAILABLE, super::DB_BUSY.into())
        } else {
            error.into()
        }
    };
    let note = request
        .note
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if note.is_empty() || note.chars().count() > report::MAX_NOTE {
        return Err(refused(
            StatusCode::BAD_REQUEST,
            format!(
                "Say what changed in at most {} characters: `orx milestone \"<what changed>\"`.",
                report::MAX_NOTE
            ),
        ));
    }
    let store = api.store();
    // Not 404, which `orx milestone` reads as an `orx up` older than this route.
    let chat = store.get_chat_session(&id).map_err(busy)?.ok_or_else(|| {
        refused(
            StatusCode::GONE,
            format!("Chat {id} no longer exists, so it has no status report."),
        )
    })?;
    Ok(Json(
        match report::milestone(&store, &chat, &note).map_err(busy)? {
            report::Milestone::Noted => json!({"noted": true}),
            report::Milestone::Skipped(why) => json!({"noted": false, "why": why}),
        },
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviseRequest {
    experiment_id: String,
}

async fn revise(
    State(api): State<Arc<Api>>,
    caller: super::caller::Caller,
    Path(id): Path<String>,
    Json(request): Json<ReviseRequest>,
) -> ApiResult<Json<Value>> {
    let refused = |status, why: String| Failure::Message(status, why);
    let run = api.run(&id)?;
    let experiment = &request.experiment_id;
    let Some(chat) = caller.chat_session_id.as_deref() else {
        return Err(refused(
            StatusCode::BAD_REQUEST,
            format!("`orx exp revise` marks run {id} for the agent repairing its experiment; run it from that agent's chat."),
        ));
    };
    if run.experiment_id != *experiment {
        return Err(refused(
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
            return Err(refused(
                StatusCode::CONFLICT,
                format!("Run {id} is still {}; stop it first with `orx exp cancel --run {id} --reason '…'`, then mark it.", run.status),
            ))
        }
        _ => {
            return Err(refused(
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
        return Err(refused(
            StatusCode::CONFLICT,
            format!(
                "Run {id} is not experiment {experiment}'s newest run; {} is.",
                newest.id
            ),
        ));
    }
    let Some(turn) = store.active_chat_turn(chat)? else {
        return Err(refused(
            StatusCode::CONFLICT,
            format!("Chat {chat} has no turn going, so nothing would be revising run {id}."),
        ));
    };
    store.record_revision(&id, &turn)?;
    crate::engine::monitor::advance(&store, &run, crate::store::now_ms())?;
    drop(store);
    let state = api.store().engine_run_state(&id)?;
    api.engine
        .bus
        .publish(crate::engine::bus::RunEvent::Changed {
            run_id: id.clone(),
            phase: Phase::Cancelled,
            contact: state.map_or(crate::store::Contact::Live, |state| state.contact),
            cancelling: false,
        });
    let run = api.run(&id)?;
    let revising = api.store().run_revising(&run)?;
    Ok(Json(json!({"run": api.view(&run)?, "revising": revising})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FlagRequest {
    flag_id: String,
    choice: String,
    request_id: Option<String>,
    reason: Option<String>,
    chat_session_id: Option<String>,
}

async fn choose(
    api: &Arc<Api>,
    id: &str,
    request: FlagRequest,
) -> std::result::Result<(Value, StoredRun), (StatusCode, String)> {
    use crate::engine::flags;
    let failed =
        |error: crate::error::Error| (StatusCode::INTERNAL_SERVER_ERROR, format!("{error:#}"));
    let run = api
        .store()
        .get_run(id)
        .map_err(failed)?
        .ok_or_else(|| (StatusCode::NOT_FOUND, format!("Run {id} not found.")))?;
    let flag_id = request.flag_id.trim();
    let choice = request.choice.as_str();
    if !matches!(choice, "keep" | "stop" | "ask") {
        return Err((
            StatusCode::BAD_REQUEST,
            format!("A flag's choice is keep, stop or ask (got \"{choice}\")."),
        ));
    }
    let chat = request.chat_session_id.as_deref();
    let (stop_words, stop) = crate::commands::exp::exp_cancel_stop(chat, request.reason.as_deref())
        .map_err(|why| (StatusCode::BAD_REQUEST, why))?;
    let stop_words = match (chat, request.reason.as_deref().map(str::trim)) {
        (Some(_), _) => stop_words,
        (None, Some(reason)) => format!("Stopped by the user at flag {flag_id}: {reason}"),
        (None, None) => format!("Stopped by the user at flag {flag_id}."),
    };
    let reread =
        |store: &Store, run: &StoredRun| -> std::result::Result<Value, (StatusCode, String)> {
            flags::read(store, run)
                .map_err(failed)?
                .into_iter()
                .find(|flag| flag["id"] == flag_id)
                .ok_or_else(|| failed(anyhow!("Run {id}'s flag {flag_id} is gone")))
        };
    let now = crate::store::now_ms();
    let planned = {
        let store = api.store();
        plan_choice(&store, &run, flag_id, choice, chat, &request)?
    };
    let Some((choices, touched)) = planned else {
        return Ok((reread(&api.store(), &run)?, run));
    };
    let stopping = (choice == "stop").then_some((stop_words.as_str(), &stop));
    let chosen = api
        .store()
        .record_flag_choices(&choices, stopping, now)
        .map_err(failed)?;
    match chosen {
        crate::store::Chosen::Settled => {
            let run = api.run(id).map_err(failed)?;
            let flag = reread(&api.store(), &run)?;
            return Err((StatusCode::CONFLICT, settled(&run, &flag)));
        }
        crate::store::Chosen::Repeated => {}
        crate::store::Chosen::Recorded if choice == "stop" => {
            if let Err(error) = api.commands.cancel(&run, &stop_words, Some(&stop)).await {
                eprintln!("orx up: stopping run {id} at flag {flag_id}: {error:#}");
            }
        }
        crate::store::Chosen::Recorded => {}
    }
    let store = api.store();
    let woken: Vec<String> = choices
        .iter()
        .flat_map(|choice| choice.wakes.iter().map(|(chat, _)| chat.clone()))
        .collect();
    for chat in &woken {
        api.chat.stopped.lock().unwrap().remove(chat);
    }
    notices_queued(woken);
    for touched in &touched {
        let Some(touched) = &store.get_run(&touched.id).map_err(failed)? else {
            continue;
        };
        crate::engine::monitor::advance(&store, touched, now).map_err(failed)?;
        let state = store.engine_run_state(&touched.id).map_err(failed)?;
        let phase = Phase::parse(&touched.status).unwrap_or(Phase::Running);
        api.engine
            .bus
            .publish(crate::engine::bus::RunEvent::Changed {
                run_id: touched.id.clone(),
                phase,
                contact: state.map_or(crate::store::Contact::Live, |state| state.contact),
                cancelling: choice == "stop" && touched.id == id,
            });
    }
    let run = store
        .get_run(id)
        .map_err(failed)?
        .ok_or_else(|| failed(anyhow!("Run {id} is gone")))?;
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
) -> std::result::Result<
    Option<(Vec<crate::store::FlagChoice>, Vec<StoredRun>)>,
    (StatusCode, String),
> {
    use crate::engine::flags;
    let failed =
        |error: crate::error::Error| (StatusCode::INTERNAL_SERVER_ERROR, format!("{error:#}"));
    let id = run.id.as_str();
    let exp = &run.experiment_id;
    let all = flags::read(store, run).map_err(failed)?;
    let Some(flag) = all.iter().find(|flag| flag["id"] == flag_id) else {
        return Err((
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
        return Err((StatusCode::CONFLICT, settled(run, flag)));
    }
    if choice == "stop" && Phase::parse(&run.status).is_some_and(Phase::is_terminal) {
        return Err((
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
    let mut choices = vec![crate::store::FlagChoice {
        run_id: id.to_owned(),
        body: body(flag_id),
        wakes: Vec::new(),
    }];
    let mut touched = vec![run.clone()];
    if choice == "ask" && chat.is_none() {
        let mut asked = vec![(run.clone(), flag.clone())];
        if let Some(look) = flag["lookId"].as_str().and_then(|look| look.parse().ok()) {
            for row in store
                .watch_look_runs(look)
                .map_err(failed)?
                .into_iter()
                .filter(|row| row.run_id != id)
            {
                let Some(other) = store.get_run(&row.run_id).map_err(failed)? else {
                    continue;
                };
                let theirs = flags::read(store, &other).map_err(failed)?;
                if let Some(open) = theirs
                    .iter()
                    .find(|f| f["lookId"] == flag["lookId"] && !flags::settled(f))
                {
                    choices.push(crate::store::FlagChoice {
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
            let home = asked_run
                .chat_session_id
                .clone()
                .into_iter()
                .chain(store.run_subscribers(&asked_run.id).map_err(failed)?)
                .find(|chat| {
                    store
                        .get_chat_session(chat)
                        .is_ok_and(|found| found.is_some())
                });
            let Some(home) = home else {
                return Err((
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

async fn choose_flag(
    State(api): State<Arc<Api>>,
    caller: super::caller::Caller,
    Path(id): Path<String>,
    Json(mut request): Json<FlagRequest>,
) -> Response {
    request.chat_session_id = request.chat_session_id.or(caller.chat_session_id);
    let chosen = match choose(&api, &id, request).await {
        Ok(chosen) => chosen,
        Err((status, why)) => return (status, Json(json!({"error": why}))).into_response(),
    };
    let (flag, run) = chosen;
    match super::ApiRun::new(&api.store(), &run) {
        Ok(run) => Json(json!({"flag": flag, "run": run})).into_response(),
        Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": format!("{error:#}")})),
        )
            .into_response(),
    }
}

fn abandon_run(api: &Api, id: &str) -> ApiResult<()> {
    let ended = |run: &StoredRun| {
        Failure::Message(
            StatusCode::CONFLICT,
            format!(
                "Run {id} already ended ({}), so there is nothing to abandon.",
                run.status
            ),
        )
    };
    let elsewhere = || {
        Failure::Message(
            StatusCode::CONFLICT,
            format!("Run {id} is supervised by another orx process, such as an orx 0.2 run, so it can't be abandoned. Cancel it instead: `orx exp cancel --run {id}`."),
        )
    };

    let run = api.run(id)?;
    if Phase::parse(&run.status).is_some_and(Phase::is_terminal) {
        return Err(ended(&run));
    }
    if !crate::engine::is_engine_row(&run) && !api.engine.holds(id) {
        return Err(elsewhere());
    }
    let contact = api
        .store()
        .engine_run_state(id)?
        .map_or(Contact::Live, |state| state.contact);
    if contact == Contact::Live && api.engine.cancel_error(id).is_none() {
        return Err(Failure::Message(
            StatusCode::CONFLICT,
            format!("OpenResearch can reach run {id} again. Cancel it instead: `orx exp cancel --run {id}`."),
        ));
    }

    if !api.engine.abandon(id)? {
        let run = api.run(id)?;
        return Err(
            if Phase::parse(&run.status).is_some_and(Phase::is_terminal) {
                ended(&run)
            } else {
                elsewhere()
            },
        );
    }
    Ok(())
}

async fn abandon(State(api): State<Arc<Api>>, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    abandon_run(&api, &id)?;
    let run = api.run(&id)?;
    Ok(Json(
        serde_json::to_value(super::ApiRun::new(&api.store(), &run)?)
            .map_err(crate::error::Error::from)?,
    ))
}

pub(crate) fn host_view(
    store: &Store,
    alias: &str,
    root: &str,
    state: &crate::engine::transport::HostState,
) -> Result<Value> {
    use crate::engine::transport::{HostClass, Status};
    let class = store.engine_host_auth(alias)?.class;
    let connect_required = cfg!(windows)
        && crate::compute::supervised_ssh_needed(&store.list_active_runs()?, alias, |id| {
            installed().is_ok_and(|api| api.engine.holds(id))
        });
    Ok(json!({
        "alias": alias, "root": root,
        "status": match state.status { Status::Idle => "idle", Status::Connecting => "connecting", Status::Live => "live", Status::Backoff => "backoff", Status::NeedsAuth => "needs_auth" },
        "class": class.map(|class| match class { HostClass::Key => "key", HostClass::Interactive => "interactive" }),
        "connectRequired": connect_required,
        "sinceMs": state.since_ms, "nextRetryMs": state.next_retry_ms, "cause": state.cause,
    }))
}

async fn dashboard_pending_work(State(api): State<Arc<Api>>) -> super::ApiResult {
    Ok(Json(json!(api.pending_work().await?)))
}

async fn hosts(State(api): State<Arc<Api>>) -> ApiResult<Json<Value>> {
    let store = api.store();
    let hosts: Result<Vec<_>> = store
        .engine_hosts()?
        .into_iter()
        .map(|(alias, root, state)| host_view(&store, &alias, &root, &state))
        .collect();
    Ok(Json(json!(hosts?)))
}

async fn retry_host(
    State(api): State<Arc<Api>>,
    Path(alias): Path<String>,
) -> ApiResult<Json<Value>> {
    use crate::engine::transport::{HostClass, Status};
    let states = api.commands.host_states(&alias);
    if states.is_empty() {
        return Err(Failure::Message(
            StatusCode::NOT_FOUND,
            "Host not in use".into(),
        ));
    }
    let key = api.store().engine_host_auth(&alias)?.class == Some(HostClass::Key);
    if states.iter().any(|(_, state)| {
        !matches!(state.status, Status::Live | Status::Connecting)
            && (state.status == Status::NeedsAuth || !key)
    }) {
        return Err(Failure::Message(
            StatusCode::CONFLICT,
            "Host requires Connect".into(),
        ));
    }
    api.commands.retry_host(&alias).await;
    let states = api.commands.host_states(&alias);
    let (root, state) = states
        .iter()
        .max_by_key(|(_, state)| state.status.severity())
        .ok_or_else(|| Failure::Message(StatusCode::NOT_FOUND, "Host not in use".into()))?;
    Ok(Json(host_view(&api.store(), &alias, root, state)?))
}

async fn cleanup(State(api): State<Arc<Api>>, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let run = api.run(&id)?;
    if !Phase::parse(&run.status).is_some_and(Phase::is_terminal) {
        return Err(Failure::Message(
            StatusCode::CONFLICT,
            "Cleanup requires a finished run".into(),
        ));
    }
    let handle = handle_of(&run).ok_or_else(|| {
        Failure::Message(
            StatusCode::CONFLICT,
            "This run never started, so there is nothing to clean up".into(),
        )
    })?;
    Ok(Json(
        api.commands.cleanup(&WatchedRun { id, handle }).await?,
    ))
}
async fn compute(
    State(api): State<Arc<Api>>,
    Path(action): Path<String>,
    Json(mut args): Json<Value>,
) -> ApiResult<Json<Value>> {
    if !matches!(action.as_str(), "connect" | "test") {
        return Err(Failure::Message(
            StatusCode::NOT_FOUND,
            "Unknown compute action".into(),
        ));
    }
    #[derive(Deserialize)]
    struct Endpoint {
        port: u16,
        token: String,
    }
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
            return Err(Failure::Message(
                StatusCode::BAD_REQUEST,
                "Incorrect prompt callback".into(),
            ));
        }
        let client = crate::net::loopback_client()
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
    Ok(Json(api.commands.compute(&action, args, prompt).await?))
}

#[derive(Deserialize)]
struct LogQuery {
    start: u64,
    end: u64,
    ident: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct KeptRange {
    pub offset: u64,
    pub len: u64,
    pub file: PathBuf,
    pub ident: crate::engine::FileIdent,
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
    crate::local::git::atomic_write_with_mode(
        &manifest,
        &serde_json::to_vec(&ranges)?,
        Some(0o600),
    )?;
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
        let (ident, offset, synced): (crate::engine::FileIdent, u64, u64) =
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
    expected: Option<&crate::engine::FileIdent>,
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
            (status, Json(json!({ "error": message }))).into_response()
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
    blocking_view(move || crate::engine::view::described(&api.store(), &id)).await
}

async fn view_etag(State(api): State<Arc<Api>>, Path(id): Path<String>) -> Response {
    blocking_view(move || {
        let etag = crate::engine::view::raw_etag(&api.store(), &id)?;
        Ok(json!({"etag": etag}))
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
    headers: axum::http::HeaderMap,
    Json(body): Json<ViewBody>,
) -> Response {
    let Some(expected) = headers
        .get(axum::http::header::IF_MATCH)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
    else {
        return (
            StatusCode::PRECONDITION_REQUIRED,
            Json(json!({"error": format!("Send If-Match with the etag GET /api/experiments/{id}/view returned.")})),
        )
            .into_response();
    };
    blocking_view(move || save_view(&api, &id, &expected, body)).await
}

fn save_view(
    api: &Api,
    id: &str,
    expected: &str,
    body: ViewBody,
) -> std::result::Result<Value, crate::engine::view::Refusal> {
    let store = api.store();
    let source = crate::engine::view::Source {
        file: body.file.as_deref(),
        patterns: body.pattern_file.as_deref(),
        config: body.config_file.as_deref(),
    };
    let saved = crate::engine::view::set(
        &store,
        id,
        expected,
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
            let now = crate::store::now_ms();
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
            let raw = store.run_monitor_json(&run.experiment_id)?;
            let matches = match view::stored(&run.experiment_id, raw.as_deref())? {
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
            (run.experiment_id, view::etag(raw.as_deref()))
        };
        let markup = view::edit_chart(&body.markup, body.block, body.edit)?;
        save_view(
            &api,
            &experiment,
            &expected,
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
    let id = if id == crate::local::resolve::SHOWN_RUN {
        match crate::local::resolve::shown_run(&api.store(), &caller) {
            Ok(id) => id,
            Err(refusal) => return view_answer(Err(refusal)),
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
                let raw = store.run_monitor_json(&row.experiment_id)?;
                json!(
                    crate::engine::view::stored_patterns(&row.experiment_id, raw.as_deref())?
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
                    read_log(api, id, range, expected)
                        .await
                        .map_err(|failure| match failure {
                            Failure::Message(_, message) => anyhow!("{message}"),
                            Failure::Unavailable { host, .. } => anyhow!(
                                "the host {} holding it cannot be reached",
                                host.unwrap_or_default()
                            ),
                        })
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
            let raw = store.run_monitor_json(&run.experiment_id)?;
            let (projection, monitor) = crate::engine::monitor::monitor(&store, &run)?;

            let kept = if projection.snapshot().is_none() {
                crate::engine::monitor::checkpoint(&store, &id)?
            } else { None };
            let snapshot = projection.snapshot().or(kept.as_deref());
            let configured = crate::engine::view::stored_plan(&run.experiment_id, raw.as_deref())?;
            let plan = snapshot.and_then(|snapshot| snapshot.plan.as_deref()).unwrap_or(&configured);
            let pattern_hash = crate::engine::view::stored_patterns(&run.experiment_id, raw.as_deref())?.hash();
            let folded = folded.as_ref().filter(|folded| {
                let log_changed = generation.as_deref() != snapshot.map(|snapshot| snapshot.generation.as_str());
                if log_changed {
                    pattern_error = Some(format!("The log changed while reading it. Run `orx exp view show {id}` again."));
                } else if folded.config_hash != pattern_hash {
                    pattern_error = Some(format!("Patterns changed while reading the log. Run `orx exp view show {id}` again."));
                } else { return true; }
                false
            });
            if store.run_monitor_json(&run.experiment_id)? != raw {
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
    #[serde(default)]
    offline: bool,
}

async fn monitor(
    State(api): State<Arc<Api>>,
    Path(id): Path<String>,
    Query(query): Query<MonitorQuery>,
    headers: axum::http::HeaderMap,
) -> Response {
    let error = |status: StatusCode, message: String| {
        (status, Json(json!({ "error": message }))).into_response()
    };
    let offline = query.offline;
    let read = tokio::task::spawn_blocking(move || -> Result<Option<_>> {
        let store = api.store();
        let Some(run) = store.get_run(&id)? else {
            return Ok(None);
        };
        match crate::engine::monitor::monitor(&store, &run) {
            Ok(read) => Ok(Some(Ok(read))),
            Err(cause) if offline => {
                eprintln!("orx up: monitor of run {id}: {cause:#}; reading it from disk");
                let mut monitor =
                    crate::engine::monitor::offline(&store, &run, crate::store::now_ms())?;
                monitor["offline"] = json!(format!("{cause:#}"));
                Ok(Some(Err(monitor)))
            }
            Err(cause) => Err(cause),
        }
    })
    .await;
    let (projection, monitor) = match read {
        Ok(Ok(Some(Ok(read)))) => read,
        Ok(Ok(Some(Err(monitor)))) => return Json(monitor).into_response(),
        Ok(Ok(None)) => return error(StatusCode::NOT_FOUND, "This run no longer exists.".into()),
        Ok(Err(cause)) => {
            eprintln!("orx up: monitor: {cause:#}");
            return error(StatusCode::SERVICE_UNAVAILABLE, cause.to_string());
        }
        Err(cause) => return error(StatusCode::INTERNAL_SERVER_ERROR, cause.to_string()),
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
            None => error(
                StatusCode::NOT_FOUND,
                format!("This run has no series named \"{name}\"."),
            ),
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

async fn log(
    State(api): State<Arc<Api>>,
    Path(id): Path<String>,
    Query(query): Query<LogQuery>,
) -> ApiResult<Json<Value>> {
    let expected = query
        .ident
        .map(crate::engine::FileIdent::try_from)
        .transpose()
        .map_err(|error| Failure::Message(StatusCode::BAD_REQUEST, error))?;
    let range = ByteRange {
        start: query.start,
        end: query.end,
    };
    let page = read_log(&api, &id, range, expected).await?;
    let mut value = serde_json::to_value(&page).map_err(crate::error::Error::from)?;
    if let LogPage::Data { ident, .. } = &page {
        let kept: Vec<_> = kept_log(&api.data_dir, &id)?
            .iter()
            .filter(|range| range.ident == *ident)
            .map(|range| [range.offset, range.offset + range.len])
            .collect();
        value["kept"] = json!(kept);
    }
    Ok(Json(value))
}

async fn read_log_summary(
    State(api): State<Arc<Api>>,
    caller: super::caller::Caller,
    Path(id): Path<String>,
) -> Result<Json<Value>, super::ApiError> {
    let (run, settled) = {
        let store = api.store();
        let run = crate::local::local_run(&store, &id)?.ok_or_else(|| {
            super::ApiError(
                StatusCode::NOT_FOUND,
                format!(
                    "Run {id} was not found in the orx store at {}. Find local run ids with `orx runs`.",
                    api.data_dir.display()
                ),
            )
        })?;
        let settled =
            crate::local::is_terminal(&run.status) && !store.log_collection_pending(&id)?;
        (run, settled)
    };
    let summary = crate::commands::logs::summary(&api.data_dir, &run).await?;
    if let (true, Some(chat), Some(_)) = (settled, &caller.chat_session_id, summary.get("len")) {
        api.store()
            .result_read_by_agent(&id, chat, crate::store::now_ms())?;
    }
    Ok(Json(summary))
}

async fn read_log(
    api: &Api,
    id: &str,
    range: ByteRange,
    expected: Option<crate::engine::FileIdent>,
) -> ApiResult<LogPage> {
    if range.end < range.start || range.end - range.start > orx_host_proto::MAX_PAGE_LEN {
        return Err(Failure::Message(
            StatusCode::BAD_REQUEST,
            "Choose a log range of at most 1 MiB".into(),
        ));
    }
    let run = api.run(id)?;
    let terminal = Phase::parse(&run.status).is_some_and(Phase::is_terminal)
        && !api.store().log_collection_pending(id)?;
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
                return Ok(LogPage::Data {
                    len,
                    ident,
                    start,
                    bytes,
                    eof: eof && (terminal || filled),
                });
            }
        }
        Some(reset) => return Ok(reset),
        None => {}
    }

    let legacy_log = api.data_dir.join("run-logs").join(format!("{id}.log"));
    if !crate::engine::is_engine_row(&run)
        && (legacy_log.is_file() || legacy_log.with_extension("cursor.json").is_file())
    {
        let snapshot = crate::jobs::ssh::service::logs::read_from(
            &api.data_dir,
            id,
            range.start,
            range.end - range.start,
            None,
        )?;
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(snapshot.generation.as_bytes());
        let ident = crate::engine::FileIdent {
            dev: 0,
            ino: u64::from_be_bytes(digest[..8].try_into().unwrap()),
        };
        if snapshot.offset != range.start || expected.as_ref().is_some_and(|e| *e != ident) {
            return Ok(LogPage::Reset {
                info: Some(orx_host_proto::LogInfo {
                    ident,
                    len: snapshot.size,
                }),
            });
        }
        let eof = snapshot.offset + snapshot.bytes.len() as u64 >= snapshot.size;
        return Ok(LogPage::Data {
            len: Some(snapshot.size),
            ident,
            start: range.start,
            bytes: snapshot.bytes,
            eof,
        });
    }

    let Some(handle) = handle_of(&run) else {
        let message = if terminal {
            "This run never started, so it has no log"
        } else {
            "This run hasn't started yet, so it has no log"
        };
        return Err(Failure::Message(StatusCode::NOT_FOUND, message.into()));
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
    let page = fetch.map_err(|error| {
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
            .downcast_ref::<crate::engine::transport::Unavailable>()
            .map(|error| &error.state);
        if state.is_some() || transport {
            let contact = if state
                .is_some_and(|state| state.status == crate::engine::transport::Status::NeedsAuth)
            {
                "needs_auth"
            } else {
                "unreachable"
            };
            let since = state
                .map(|state| state.since_ms)
                .filter(|since| *since > 0)
                .unwrap_or_else(crate::store::now_ms);
            let host = super::run_host(&api.store(), &run).ok().flatten();
            Failure::Unavailable {
                host,
                since,
                contact,
            }
        } else {
            Failure::Message(StatusCode::BAD_REQUEST, error.to_string())
        }
    })?;
    Ok(page)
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
        .filter(|run| Phase::parse(&run.status).is_some_and(Phase::is_terminal))
        .map(|run| run.id.clone())
        .collect();
    let initial = if filter.wait && filter.project.is_some() && filter.experiment.is_none() {
        rows.iter()
            .all(|run| Phase::parse(&run.status).is_some_and(Phase::is_terminal))
            .then(|| json!({"drained":true}))
    } else if filter.wait {
        rows.first()
            .filter(|run| Phase::parse(&run.status).is_some_and(Phase::is_terminal))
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
                                        Phase::parse(&run.status).is_some_and(Phase::is_terminal)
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
                            && Phase::parse(value["status"].as_str().unwrap_or_default())
                                .is_some_and(Phase::is_terminal);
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
