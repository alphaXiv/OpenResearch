use crate::store::{HostStore, RunStoreExt as _};
use std::collections::HashSet;
use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::Json;
use futures::{Stream, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::broadcast;

use crate::engine::bus::RunEvent;
use crate::engine::serve::{LogError, Unavailable};
use crate::engine::{ByteRange, Engine, LogPage, Phase};
use crate::error::{anyhow, Context, Result};
use crate::http::{ApiErrorResponse as _, Caller, RawError};
use crate::store::{Store, StoredRun};
use orx_projects::commands::gate::{Gates, ProjectAdmissionLease};
use orx_store::api_error::{bad_request, blocking_api, not_found, refused, ApiError};

pub static IDLE_EXIT: AtomicBool = AtomicBool::new(false);

static SERVER: OnceLock<Arc<Api>> = OnceLock::new();

pub use crate::engine::serve::{cancel_run, notices_queued, Commands};

#[async_trait::async_trait]
pub trait Sessions: Send + Sync {
    async fn busy_sessions(&self) -> Vec<String>;
    async fn stopped_by_restart(&self) -> HashSet<String>;
    fn woken(&self, session: &str);
    fn run_launched(&self, store: &Store, session: &str) -> Result<()>;
    async fn changed(&self, session: &str);
}

pub struct Api {
    pub instance: String,
    pub token: String,
    pub engine: Arc<Engine>,
    pub commands: Arc<dyn Commands>,
    pub gates: Gates,
    pub sessions: Arc<dyn Sessions>,
    pub data_dir: PathBuf,
    store: Mutex<Store>,
    clients: AtomicUsize,
}

impl Api {
    pub fn new(
        instance: String,
        token: String,
        engine: Arc<Engine>,
        commands: Arc<dyn Commands>,
        gates: Gates,
        sessions: Arc<dyn Sessions>,
        data_dir: PathBuf,
    ) -> Result<Self> {
        let store = Mutex::new(Store::open_at(data_dir.clone())?);
        Ok(Self {
            instance,
            token,
            engine,
            commands,
            gates,
            sessions,
            data_dir,
            store,
            clients: AtomicUsize::new(0),
        })
    }

    fn admit(&self, project: &str) -> Result<ProjectAdmissionLease> {
        if self.gates.stopping.load(Ordering::SeqCst) {
            return Err(anyhow!("The persistent OpenResearch host is stopping."));
        }
        let admission = self.gates.lifecycle.admit(project)?;
        self.gates.reject_if_moving()?;
        Ok(admission)
    }

    pub fn store(&self) -> MutexGuard<'_, Store> {
        self.store
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub async fn launch(
        &self,
        experiment: &crate::store::model::LocalExperiment,
        mut args: crate::launch::ExpRunArgs,
    ) -> Result<(String, String, Vec<String>)> {
        let project = experiment.project_id.clone();
        let admission = Box::new(self.admit(&project)?);
        let defaulted = args.backend.is_none();
        crate::compute::apply_compute_default(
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
        crate::compute::validate_run_args(&crate::compute::run_spec(&args)?)?;
        let warnings = {
            let store = self.store();
            let mut warnings = orx_compute::trackio::launch_warnings(&backend, || {
                crate::env::saved_project_env(&store, &project)
                    .with_context(|| format!("Couldn't read project {project}'s Trackio settings."))
            })?;
            warnings.extend(
                store.get_local_project(&project)?.and_then(|project| {
                    crate::experiments::legacy_root_warning(&project, experiment)
                }),
            );
            warnings
        };
        let warned = |error: crate::error::Error| {
            if warnings.is_empty() {
                error
            } else {
                error.context(warnings.join("\n"))
            }
        };
        crate::launch::require_caller_settings(&args, &crate::launch::absolute_config_dir())
            .await
            .map_err(warned)?;
        let chat = args.chat_session_id.clone();
        let request = crate::compute::run_request(args).map_err(warned)?;
        let id = self
            .commands
            .run(request, admission)
            .await
            .map_err(warned)?;
        if let Some(chat) = chat {
            if let Err(error) = self.sessions.run_launched(&self.store(), &chat) {
                eprintln!("orx up: report: marking chat {chat}'s launch of run {id}: {error:#}");
            }
        }
        Ok((id, backend, warnings))
    }

    pub fn run(&self, id: &str) -> Result<StoredRun> {
        orx_projects::resolve::resolve_run(&self.store(), id)
    }

    pub fn view(&self, run: &StoredRun) -> Result<Value> {
        Ok(serde_json::to_value(crate::commands::ApiRun::new(
            &self.store(),
            run,
        )?)?)
    }

    pub async fn force_stop_runs(&self, wait: Duration) {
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

                let poll =
                    tokio::time::sleep(orx_system::config::paced(Duration::from_millis(250)));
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

    pub async fn pending_work(&self) -> Result<crate::store::PendingWork> {
        let working = self.sessions.busy_sessions().await;
        let stopped = self.sessions.stopped_by_restart().await;
        let mut work = self.store().pending_work(&working)?;
        for agent in &mut work.agents {
            agent.resumes_after_restart = !stopped.contains(&agent.session_id);
        }
        Ok(work)
    }

    pub async fn busy(&self) -> Result<bool> {
        Ok(!self.pending_work().await?.is_empty() || self.sse_clients() != 0)
    }

    pub fn sse_clients(&self) -> usize {
        self.clients.load(Ordering::SeqCst)
    }
}

pub fn install(api: Arc<Api>) -> Result<()> {
    crate::engine::serve::install(
        api.engine.clone(),
        api.commands.clone(),
        api.data_dir.clone(),
    )?;
    SERVER
        .set(api)
        .map_err(|_| anyhow!("The run engine is already installed"))
}

#[derive(Deserialize)]
pub struct RunImageQuery {
    path: String,
    v: String,
}

pub async fn run_image(
    Path(id): Path<String>,
    Query(query): Query<RunImageQuery>,
) -> std::result::Result<Response, RawError> {
    let preview = tokio::task::spawn_blocking(move || {
        let store = Store::open()?;
        let Some(run) = store.get_run(&id)? else {
            return Ok(None);
        };
        crate::engine::media::open_preview(&store, &run, &query.path, &query.v)
    })
    .await
    .context("Couldn't read the run image")??;
    let (mime, bytes) = preview.ok_or_else(|| not_found("Run image"))?;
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

pub fn installed() -> Result<&'static Arc<Api>> {
    SERVER
        .get()
        .ok_or_else(|| anyhow!("Run engine is not initialized"))
}

pub async fn busy() -> Result<bool> {
    installed()?.busy().await
}

pub async fn force_stop_runs() {
    match installed() {
        Ok(api) => api.force_stop_runs(Duration::from_secs(10)).await,
        Err(error) => eprintln!("orx up: could not stop runs before quitting: {error:#}"),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateExperimentReq {
    title: String,
    description: Option<String>,
    parent: Option<String>,
    #[serde(default)]
    baseline: bool,
    run_command: Option<String>,
}

pub async fn create_experiment(
    State(api): State<Arc<Api>>,
    Path(id): Path<String>,
    caller: Caller,
    Json(req): Json<CreateExperimentReq>,
) -> RawResult<Json<Value>> {
    Ok(blocking_api(move || {
        let store = Store::open()?;
        let project = orx_projects::resolve::resolve_project(&store, &id)?;
        let _admission = api.gates.admit_project(&project.id)?;
        let parent = match &req.parent {
            Some(parent_id) => Some(store.get_local_experiment(parent_id)?.ok_or_else(|| {
                orx_projects::resolve::not_found(format!(
                    "Parent experiment {parent_id} was not found. Choose an existing experiment from `orx project view {}`, or omit --parent to branch off the project root.",
                    project.id
                ))
            })?),
            None if req.baseline => None,
            None => crate::experiments::project_root(&store, &project.id)?,
        };
        let experiment = crate::experiments::create_experiment(
            &store,
            &project,
            parent.as_ref(),
            Some(req.title),
            req.description,
            req.run_command,
            caller.chat_session_id.clone(),
        )
        .map_err(refused)?;
        let mut warnings = Vec::new();
        if project.github_enabled() {
            if let Err(error) = orx_projects::git::spawn_branch_publication(
                std::path::Path::new(&project.repo_path),
                &experiment.branch_name,
                &project.github_owner,
                &project.github_repo,
            ) {
                warnings.push(format!(
                    "warning: experiment created locally, but GitHub sync could not start: {error}"
                ));
            }
        }
        warnings.extend(
            parent
                .as_ref()
                .and_then(|p| crate::experiments::legacy_root_warning(&project, p)),
        );
        Ok(Json(json!({
            "experiment": experiment,
            "defaultedParent": req.parent.is_none() && parent.is_some(),
            "warnings": warnings,
            "repo": project.repo_path,
        })))
    })
    .await?)
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CancelRunReq {
    reason: Option<String>,
}

pub async fn cancel(
    State(api): State<Arc<Api>>,
    caller: Caller,
    Path(id): Path<String>,
    req: Option<Json<CancelRunReq>>,
) -> RawResult<Json<Value>> {
    api.gates.reject_if_moving()?;
    let store = Store::open()?;
    let run = orx_projects::resolve::resolve_run(&store, &id)?;
    if crate::store::is_terminal_status(&run.status) {
        return Ok(Json(json!({ "ok": true, "alreadyTerminal": true })));
    }
    let (reason, stop) = match req {
        Some(Json(req)) => crate::engine::serve::exp_cancel_stop(
            caller.chat_session_id.as_deref(),
            req.reason.as_deref(),
        )
        .map_err(bad_request)?,
        None => (
            "Cancel requested through orx up (dashboard or an older orx CLI).".into(),
            crate::store::StopContext::by(crate::store::StopBy::User),
        ),
    };
    cancel_run(&run, &reason, Some(&stop)).await?;
    let run = orx_projects::resolve::resolve_run(&store, &id)?;
    Ok(Json(
        json!({ "ok": true, "run": crate::commands::ApiRun::new(&store, &run)? }),
    ))
}

pub fn host_target(host: &str, slurm: bool) -> Result<crate::jobs::ssh::SshTarget> {
    installed()?.commands.host_target(host, slurm)
}

pub fn host_states(host: &str) -> Result<Vec<(String, crate::engine::transport::HostState)>> {
    Ok(installed()?.commands.host_states(host))
}

pub async fn check_compute(
    action: &str,
    args: Value,
    prompt: Option<crate::engine::transport::Prompt>,
) -> Result<Value> {
    compute_check(installed()?.commands.as_ref(), action, args, prompt).await
}

pub async fn compute_check(
    commands: &dyn Commands,
    action: &str,
    args: Value,
    prompt: Option<crate::engine::transport::Prompt>,
) -> Result<Value> {
    commands.connect(action, &args, prompt).await?;
    crate::compute_settings::check(
        args["backend"].as_str().unwrap_or_default(),
        args["host"].as_str().map(str::to_owned),
        args["container"].as_str().map(str::to_owned),
        args["noContainer"] == true,
        args["address"].as_str().map(str::to_owned),
        &serde_json::from_value::<Option<_>>(args["callerPythonOverrides"].clone())?
            .unwrap_or_default(),
    )
    .await
}

pub fn follow_log(run: &str) -> Result<Box<dyn Send>> {
    installed()?.commands.follow_log(run)
}

pub fn run_events() -> Result<broadcast::Receiver<RunEvent>> {
    Ok(installed()?.engine.bus.subscribe())
}

pub fn event_client() -> Result<impl Send> {
    let api = installed()?.clone();
    api.clients.fetch_add(1, Ordering::SeqCst);
    let subscription = Subscription { api, _log: None };
    if IDLE_EXIT.load(Ordering::SeqCst) {
        return Err(anyhow!("Run engine is shutting down"));
    }
    Ok(subscription)
}

type ApiResult<T> = std::result::Result<T, ApiError>;
type RawResult<T> = std::result::Result<T, RawError>;

#[derive(Default, Deserialize, Serialize, schemars::JsonSchema)]
#[schemars(rename = "RunFilter")]
pub struct Filter {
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
    pub fn rows(&self, api: &Api) -> Result<Vec<StoredRun>> {
        let store = Store::open_at(api.data_dir.clone())?;
        if let Some(id) = &self.experiment {
            orx_projects::resolve::resolve_experiment(&store, id)?;
        }
        if let Some(id) = &self.project {
            orx_projects::resolve::resolve_project(&store, id)?;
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

pub async fn wake(
    State(api): State<Arc<Api>>,
    caller: Caller,
    Path(id): Path<String>,
) -> RawResult<Json<Value>> {
    let session_id = caller.chat_session_id.ok_or_else(|| {
        ApiError(
            StatusCode::BAD_REQUEST,
            "`orx exp wake` is only available inside a local `orx up` agent session.".into(),
        )
    })?;
    Ok(blocking_api(move || {
        let session_id = session_id.as_str();
        let store = Store::open_at(api.data_dir.clone())?;
        if store.get_chat_session(session_id)?.is_none() {
            return Err(ApiError(
                StatusCode::GONE,
                format!("The current chat session {session_id} no longer exists."),
            ));
        }
        orx_projects::resolve::resolve_experiment(&store, &id)?;
        let run = store.latest_run_for_experiment(&id)?.ok_or_else(|| {
            ApiError(
                StatusCode::CONFLICT,
                format!("Experiment {id} has no runs to wake for."),
            )
        })?;
        let outcome = if run.status == "cancelled" {
            "cancelled"
        } else {
            let now = crate::store::now_ms();
            store.subscribe_run(&run.id, session_id, now)?;
            if !crate::store::is_terminal_status(&run.status) {
                "scheduled"
            } else {
                let body = crate::engine::notify::terminal_notice_body(&store, &run)?;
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
    })
    .await?)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviseRequest {
    experiment_id: String,
}

pub async fn revise(
    State(api): State<Arc<Api>>,
    caller: Caller,
    Path(id): Path<String>,
    Json(request): Json<ReviseRequest>,
) -> RawResult<Json<Value>> {
    let run = api.run(&id)?;
    let experiment = &request.experiment_id;
    let Some(chat) = caller.chat_session_id.as_deref() else {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            format!("`orx exp revise` marks run {id} for the agent repairing its experiment; run it from that agent's chat."),
        ).into());
    };
    if run.experiment_id != *experiment {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            format!(
                "Run {id} belongs to experiment {}, not {experiment}.",
                run.experiment_id
            ),
        )
        .into());
    }
    match Phase::parse(&run.status) {
        Some(Phase::Cancelled) => {}
        Some(phase) if !phase.is_terminal() => {
            return Err(ApiError(
                StatusCode::CONFLICT,
                format!("Run {id} is still {}; stop it first with `orx exp cancel --run {id} --reason '…'`, then mark it.", run.status),
            ).into())
        }
        _ => {
            return Err(ApiError(
                StatusCode::CONFLICT,
                format!("Run {id} ended {}, not stopped, so there is nothing to revise; launch the next run with `orx exp run {experiment}`.", run.status),
            ).into())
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
        )
        .into());
    }
    let Some(turn) = store.active_chat_turn(chat)? else {
        return Err(ApiError(
            StatusCode::CONFLICT,
            format!("Chat {chat} has no turn going, so nothing would be revising run {id}."),
        )
        .into());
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
pub struct FlagRequest {
    flag_id: String,
    choice: String,
    request_id: Option<String>,
    reason: Option<String>,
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
    let (stop_words, stop) = crate::engine::serve::exp_cancel_stop(chat, request.reason.as_deref())
        .map_err(bad_request)?;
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
    let now = crate::store::now_ms();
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
        crate::store::Chosen::Settled => {
            let run = api.run(id)?;
            let flag = reread(&api.store(), &run)?;
            return Err(ApiError(StatusCode::CONFLICT, settled(&run, &flag)));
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
        api.sessions.woken(chat);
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
                contact: state.map_or(crate::store::Contact::Live, |state| state.contact),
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

type Planned = Option<(Vec<crate::store::FlagChoice>, Vec<StoredRun>)>;

fn plan_choice(
    store: &Store,
    run: &StoredRun,
    flag_id: &str,
    choice: &str,
    chat: Option<&str>,
    request: &FlagRequest,
) -> std::result::Result<Planned, ApiError> {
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
    if choice == "stop" && crate::store::is_terminal_status(&run.status) {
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

pub async fn choose_flag(
    State(api): State<Arc<Api>>,
    caller: Caller,
    Path(id): Path<String>,
    Json(request): Json<FlagRequest>,
) -> RawResult<Json<Value>> {
    let (flag, run) = choose(&api, &id, caller.chat_session_id.as_deref(), request).await?;
    Ok(Json(json!({"flag": flag, "run": api.view(&run)?})))
}

#[derive(Debug, Clone, Copy, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "HostStatus")]
pub enum HostStatusView {
    Idle,
    Connecting,
    Live,
    Backoff,
    NeedsAuth,
}

#[derive(Debug, Clone, Copy, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum HostAuthClass {
    Key,
    Interactive,
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EngineHost {
    alias: String,
    root: String,
    status: HostStatusView,
    class: Option<HostAuthClass>,
    since_ms: i64,
    next_retry_ms: Option<i64>,
    cause: Option<String>,
}

pub fn host_view(
    store: &Store,
    alias: &str,
    root: &str,
    state: &crate::engine::transport::HostState,
) -> Result<EngineHost> {
    use crate::engine::transport::{HostClass, Status};
    let class = store.host_auth(alias)?.class;
    Ok(EngineHost {
        alias: alias.to_owned(),
        root: root.to_owned(),
        status: match state.status {
            Status::Idle => HostStatusView::Idle,
            Status::Connecting => HostStatusView::Connecting,
            Status::Live => HostStatusView::Live,
            Status::Backoff => HostStatusView::Backoff,
            Status::NeedsAuth => HostStatusView::NeedsAuth,
        },
        class: class.map(|class| match class {
            HostClass::Key => HostAuthClass::Key,
            HostClass::Interactive => HostAuthClass::Interactive,
        }),
        since_ms: state.since_ms,
        next_retry_ms: state.next_retry_ms,
        cause: state.cause.clone(),
    })
}

pub async fn dashboard_pending_work(
    State(api): State<Arc<Api>>,
) -> RawResult<Json<crate::store::PendingWork>> {
    Ok(Json(api.pending_work().await?))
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

pub async fn view(State(api): State<Arc<Api>>, Path(id): Path<String>) -> Response {
    blocking_view(move || {
        crate::engine::view::described(&Store::open_at(api.data_dir.clone())?, &id)
    })
    .await
}

#[derive(Default, Deserialize)]
pub struct ViewBody {
    markup: Option<String>,
    file: Option<String>,
    patterns: Option<Value>,
    #[serde(rename = "patternFile")]
    pattern_file: Option<String>,
    config: Option<Value>,
    #[serde(rename = "configFile")]
    config_file: Option<String>,
}

pub async fn set_view(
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
pub struct ChartEditBody {
    markup: String,
    is_default: bool,
    block: usize,
    edit: crate::engine::view::ChartEdit,
}

pub async fn edit_chart(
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
pub struct CheckBody {
    markup: Option<String>,
    file: Option<String>,
    patterns: Option<Value>,
    #[serde(rename = "patternFile")]
    pattern_file: Option<String>,
}

const CHECK_BYTES: u64 = 64 * 1024 * 1024;

pub async fn check_view(
    State(api): State<Arc<Api>>,
    Path(id): Path<String>,
    body: Option<Json<CheckBody>>,
) -> Response {
    let Json(body) = body.unwrap_or_default();
    inspect_view(api, id, body, false).await
}

pub async fn show_view(
    State(api): State<Arc<Api>>,
    caller: Caller,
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
    let id = if id == orx_projects::resolve::SHOWN_RUN {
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
pub struct MonitorQuery {
    series: Option<String>,
    after: Option<f64>,
    limit: Option<usize>,
}

pub async fn monitor(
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
        Err(cause) => return ApiError::from(crate::error::Error::from(cause)).into_response(),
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

pub async fn read_log_summary(
    State(api): State<Arc<Api>>,
    caller: Caller,
    Path(id): Path<String>,
) -> RawResult<Json<Value>> {
    Ok(blocking_api(move || {
        let store = Store::open_at(api.data_dir.clone())?;
        let run = orx_projects::resolve::resolve_run(&store, &id)?;
        if let Some(chat) = &caller.chat_session_id {
            if crate::store::is_terminal_status(&run.status)
                && !store.collection_pending(&run.id, crate::store::CollectionKind::Log)?
            {
                store.result_read_by_agent(&run.id, chat, crate::store::now_ms())?;
            }
        }
        Ok(Json(json!({"ok": true})))
    })
    .await?)
}

pub async fn read_log(
    api: &Api,
    id: &str,
    range: ByteRange,
    expected: Option<crate::engine::FileIdent>,
) -> ApiResult<std::result::Result<LogPage, Unavailable>> {
    crate::engine::serve::read_log(
        &api.store,
        &api.data_dir,
        api.commands.as_ref(),
        id,
        range,
        expected,
    )
    .await
    .map_err(|error| match error {
        LogError::Range => ApiError(StatusCode::BAD_REQUEST, error.to_string()),
        LogError::NotFound(message) => ApiError(StatusCode::NOT_FOUND, message.into()),
        LogError::Refused(error) => bad_request(error),
        LogError::Failed(error) => error.into(),
    })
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

pub async fn events(
    State(api): State<Arc<Api>>,
    Query(filter): Query<Filter>,
) -> RawResult<Sse<impl Stream<Item = std::result::Result<Event, Infallible>>>> {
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
        .filter(|run| crate::store::is_terminal_status(&run.status))
        .map(|run| run.id.clone())
        .collect();
    let initial = if filter.wait && filter.project.is_some() && filter.experiment.is_none() {
        rows.iter()
            .all(|run| crate::store::is_terminal_status(&run.status))
            .then(|| json!({"drained":true}))
    } else if filter.wait {
        rows.first()
            .filter(|run| crate::store::is_terminal_status(&run.status))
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
    if IDLE_EXIT.load(Ordering::SeqCst) {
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
                                        crate::store::is_terminal_status(&run.status)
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
                            && crate::store::is_terminal_status(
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
