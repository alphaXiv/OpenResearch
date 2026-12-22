pub mod engine;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use crate::db::is_terminal_status;
use api::ProjectIdPath;
use api::{
    bad_request, blocking_api, not_found, Admit, Agent, ApiError, Command, Host, Method, StatusCode,
};
use base64::Engine as _;
use compute::{LaunchSpec, StoredRun};
use futures::future::BoxFuture;
use projects::git::{Diff, Repo};
use projects::routes::double_option;
use projects::routes::{diff_view, DiffView, ProjectView};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use store::{LocalExperiment, Store, StoredChatSession};
use system::error::Result;

use crate::db::RunsDb;
use crate::run::ApiRun;
use crate::runtime::Runtime;
use crate::Engine;
use compute::backend::ExpRunArgs;
use compute::backend::{ByteRange, FileIdent, LogPage};

type Launched = Result<(String, String, Vec<String>)>;
type Launch = dyn Fn(LocalExperiment, ExpRunArgs) -> BoxFuture<'static, Launched> + Send + Sync;

type EmitSession = dyn Fn(Option<StoredChatSession>) -> BoxFuture<'static, ()> + Send + Sync;
type ResumeChats = dyn Fn(Vec<String>) -> BoxFuture<'static, ()> + Send + Sync;

pub struct Wiring {
    launch: Box<Launch>,
    emit_session: Box<EmitSession>,
    resume_chats: Box<ResumeChats>,
    demo_run_label: fn(&LocalExperiment) -> Option<&'static str>,
    estimate: fn(ExpRunArgs) -> Result<String>,
}

impl Wiring {
    pub fn new(
        launch: Box<Launch>,
        emit_session: Box<EmitSession>,
        resume_chats: Box<ResumeChats>,
        demo_run_label: fn(&LocalExperiment) -> Option<&'static str>,
        estimate: fn(ExpRunArgs) -> Result<String>,
    ) -> Self {
        Self {
            launch,
            emit_session,
            resume_chats,
            demo_run_label,
            estimate,
        }
    }
}

pub struct Cx {
    runs: Arc<Runs>,
    host: Arc<dyn Host>,
    wiring: Arc<Wiring>,
    chat: std::result::Result<Option<String>, ApiError>,
}

impl Cx {
    pub fn new(
        runs: Arc<Runs>,
        host: Arc<dyn Host>,
        wiring: Arc<Wiring>,
        chat: std::result::Result<Option<String>, ApiError>,
    ) -> Self {
        Self {
            runs,
            host,
            wiring,
            chat,
        }
    }
}

pub struct Runs {
    pub(crate) engine: Arc<Engine>,
    pub(crate) runtime: Arc<Runtime>,
    pub(crate) data_dir: PathBuf,
    store: Mutex<Store>,
    leases: system::lease::Leases,
    pub(crate) owners: store::Owners,
}

impl Runs {
    pub fn new(
        clock: Arc<dyn system::clock::Clock>,
        data_dir: PathBuf,
        ssh_config: Option<PathBuf>,
        compute: Arc<compute::commands::Wiring>,
        leases: system::lease::Leases,
        owners: store::Owners,
    ) -> Result<Arc<Self>> {
        let engine = Arc::new(Engine::new(
            Store::open_at(data_dir.clone())?,
            clock.clone(),
            owners,
        ));
        let runtime = Runtime::new(engine.clone(), clock, data_dir.clone(), ssh_config, compute);
        let store = Mutex::new(Store::open_at(data_dir.clone())?);
        Ok(Arc::new(Self {
            engine,
            runtime,
            data_dir,
            store,
            leases,
            owners,
        }))
    }

    pub fn events(&self) -> tokio::sync::broadcast::Receiver<crate::RunEvent> {
        self.engine.bus.subscribe()
    }

    pub fn flag_changed(&self, run_id: String) {
        self.engine
            .bus
            .publish(crate::RunEvent::FlagReview { run_id });
    }

    pub fn stopping(&self, run_id: &str) -> bool {
        self.engine.delivering_cancel(run_id)
    }

    pub async fn log(
        &self,
        id: &str,
        range: ByteRange,
        expected: Option<FileIdent>,
    ) -> Result<LogPage> {
        match engine::read_log(self, id, range, expected).await {
            Ok(Ok(page)) => Ok(page),
            Ok(Err(engine::Unavailable { host, .. })) => Err(system::error::anyhow!(
                "The log is on {}, which is out of contact",
                host.as_deref().unwrap_or("the run's machine")
            )),
            Err(ApiError(_, message)) => Err(system::error::anyhow!("{message}")),
        }
    }

    pub(crate) fn store(&self) -> MutexGuard<'_, Store> {
        self.store
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn run(&self, id: &str) -> Result<StoredRun> {
        crate::resolve::resolve_run(&self.store(), id)
    }

    pub fn api_run(&self, store: &Store, run: &StoredRun) -> Result<ApiRun> {
        ApiRun::new(&self.engine, store, run)
    }

    pub fn monitor(
        &self,
        store: &Store,
        run: &StoredRun,
    ) -> Result<(Arc<crate::monitor::Projection>, Value)> {
        crate::monitor::monitor(&self.engine, store, run)
    }

    pub fn advance_monitor(
        &self,
        store: &Store,
        run: &StoredRun,
        now: i64,
    ) -> Result<Arc<crate::monitor::Projection>> {
        crate::monitor::advance(&self.engine, store, run, now)
    }

    pub fn monitor_summary(
        &self,
        store: &Store,
        run: &StoredRun,
    ) -> Result<Option<Arc<crate::monitor::Projection>>> {
        crate::monitor::current(&self.engine, store, run)
    }

    pub(crate) fn cancel_error(&self, run_id: &str) -> Option<String> {
        self.engine.cancel_error(run_id)
    }

    pub fn find(store: &Store, find: Find) -> Result<Vec<StoredRun>> {
        let db = RunsDb(store);
        match find {
            Find::Id(id) => Ok(db.get_run(id)?.into_iter().collect()),
            Find::Project(id) => db.list_runs_by_project(id),
            Find::Experiment(id) => db.list_runs_by_experiment(id),
            Find::Latest(limit) => db.list_runs(limit),
            Find::StartedInChats => Ok(db
                .chat_active_runs()?
                .into_iter()
                .filter(|(chat, run)| run.chat_session_id.as_ref() == Some(chat))
                .map(|(_, run)| run)
                .collect()),
            Find::Metered { chat, since } => {
                let mut active = Vec::new();
                for run in db.billed_runs::<compute::backend::Quote>(
                    &compute::handle::BILLED,
                    since,
                    Some(chat),
                )? {
                    if run.finished || run.created_at < since {
                        continue;
                    }
                    if let Some(run) = db.get_run(&run.id)? {
                        active.push(run);
                    }
                }
                Ok(active)
            }
        }
    }

    pub fn followers<'a>(
        store: &Store,
        runs: impl IntoIterator<Item = &'a String>,
    ) -> Result<Vec<String>> {
        let mut chats = Vec::new();
        for run in runs {
            chats.extend(RunsDb(store).run_followers(run)?);
        }
        Ok(chats)
    }

    pub fn launch_spec(store: &Store, run_id: &str) -> Result<Option<LaunchSpec>> {
        Ok(RunsDb(store)
            .engine_run_state(run_id)?
            .and_then(|state| state.launch))
    }

    pub fn live_runs(
        store: &Store,
        backend: &str,
    ) -> Result<Vec<compute::commands::gpus::LiveRun>> {
        let mut runs = Vec::new();
        for run in RunsDb(store).list_active_runs()? {
            let launch = Self::launch_spec(store, &run.id)?.filter(|launch| launch.kind == backend);
            let Some(launch) = launch else {
                continue;
            };
            let flavor = launch.options["flavor"]
                .as_str()
                .or(launch.options["gpu"].as_str());

            runs.push(compute::commands::gpus::LiveRun {
                handle: compute::handle::handle_of(&run),
                id: run.id,
                flavor: flavor.map(str::to_owned),
            });
        }
        Ok(runs)
    }

    pub fn pending_work(
        owners: store::Owners,
        store: &Store,
        working: &[String],
        stopped: &HashSet<String>,
    ) -> Result<crate::PendingWork> {
        let mut work = RunsDb(store).pending_work(owners, working, system::holds::sessions())?;
        for agent in &mut work.agents {
            agent.resumes_after_restart = !stopped.contains(&agent.session_id);
        }
        Ok(work)
    }

    pub fn has_pending_work(
        owners: store::Owners,
        store: &Store,
        working: &[String],
    ) -> Result<bool> {
        Ok(!RunsDb(store)
            .pending_work(owners, working, system::holds::sessions())?
            .is_empty()
            || RunsDb(store).has_unsent_run_notices()?)
    }

    pub fn with_run_artifacts<T>(
        store: &Store,
        run_id: &str,
        f: impl FnOnce(StoredRun) -> Result<T>,
    ) -> Result<Option<T>> {
        RunsDb(store).with_run_artifacts_shared(|| match RunsDb(store).get_run(run_id)? {
            Some(run) => f(run).map(Some),
            None => Ok(None),
        })
    }

    pub fn delete_project<T>(
        store: &Store,
        leases: &system::lease::Leases,
        id: &str,
        purge: impl FnOnce() -> Result<()>,
        rows: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        RunsDb(store).while_deleting(leases, "project", || {
            RunsDb(store).cleanup_deleted_run_artifacts(
                &RunsDb(store).list_runs_by_project(id)?,
                "project",
            )?;
            purge()?;
            // A deferred read-to-write upgrade can skip SQLite's busy timeout.
            let tx = store.begin_immediate()?;
            let deleted = rows()?;
            RunsDb(store).delete_project_runs(id)?;
            projects::delete_row(store, id)?;
            tx.commit()?;
            Ok(deleted)
        })
    }

    pub fn copy_project(
        store: &Store,
        experiments: &[LocalExperiment],
        runs: &[StoredRun],
    ) -> Result<()> {
        for experiment in experiments {
            RunsDb(store).create_local_experiment(experiment)?;
        }
        for run in runs {
            RunsDb(store).insert_run(run)?;
        }
        Ok(())
    }
}

pub enum Find<'a> {
    Id(&'a str),
    Project(&'a str),
    Experiment(&'a str),
    Latest(usize),
    StartedInChats,
    Metered { chat: &'a str, since: i64 },
}

type Answer<T> = std::result::Result<T, ApiError>;

pub fn refused(err: system::error::Error) -> ApiError {
    match ApiError::from(err) {
        ApiError(StatusCode::INTERNAL_SERVER_ERROR, message) => bad_request(message),
        error => error,
    }
}

pub const MAX_REASON: usize = 2048;

pub fn exp_cancel_stop(
    chat_session_id: Option<&str>,
    reason: Option<&str>,
) -> std::result::Result<(String, crate::db::StopContext), String> {
    let reason = reason.map(str::trim);
    if let Some(reason) = reason.filter(|r| r.is_empty() || r.len() > MAX_REASON) {
        return Err(format!(
            "--reason must be 1 to {MAX_REASON} bytes of text (got {} bytes).",
            reason.len()
        ));
    }
    let asked = match chat_session_id {
        Some(id) => format!("Cancel requested by agent session {id} with `orx exp cancel`"),
        None => "Cancel requested with `orx exp cancel`".into(),
    };
    let words = match reason {
        Some(reason) => format!("{asked}: {reason}"),
        None => format!("{asked}."),
    };
    let by = match chat_session_id {
        Some(_) => crate::db::StopBy::Agent,
        None => crate::db::StopBy::User,
    };
    let stop = crate::db::StopContext {
        reason: reason.map(str::to_owned),
        ..crate::db::StopContext::by(by)
    };
    Ok((words, stop))
}

#[derive(serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct RunDir {
    pub host: Option<String>,
    pub dir: String,
}

pub fn run_dir(run: &StoredRun, launch: Option<&LaunchSpec>) -> Result<Option<RunDir>> {
    let containerized = launch.is_some_and(|launch| !launch.options["container"].is_null());
    Ok(compute::handle::run_dir(run, containerized)?.map(|(host, dir)| RunDir { host, dir }))
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct RunPath {
    pub id: String,
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct ExperimentPath {
    pub id: String,
}

#[derive(Deserialize, JsonSchema)]
pub struct CommitPath {
    id: String,
    sha: String,
}

pub struct ListExperiments;

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct ExperimentList {
    pub experiments: Vec<store::LocalExperiment>,
    pub project: ProjectView,
}

impl Command for ListExperiments {
    const NAME: &'static str = "experiments.list";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/projects/{id}/experiments";
    const AGENT: Agent = Agent::CLI;
    type Path = ProjectIdPath;
    type Input = ();
    type Output = ExperimentList;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(_: Cx, ProjectIdPath { id }: ProjectIdPath, (): ()) -> Answer<ExperimentList> {
        let store = Store::open()?;
        let project = crate::resolve::resolve_project(&store, &id)?;
        let experiments = crate::db::experiments(&store, &project.id)?;
        Ok(ExperimentList {
            experiments,
            project: ProjectView::of(project),
        })
    }
}

pub struct CreateExperiment;

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateExperimentReq {
    pub title: String,
    pub description: Option<String>,
    pub parent: Option<String>,
    #[serde(default)]
    pub baseline: bool,
    pub run_command: Option<String>,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreatedExperiment {
    pub experiment: store::LocalExperiment,
    pub defaulted_parent: bool,
    pub warnings: Vec<String>,
    pub repo: String,
}

impl Command for CreateExperiment {
    const NAME: &'static str = "experiments.create";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/projects/{id}/experiments";
    const AGENT: Agent = Agent::CLI;
    type Path = ProjectIdPath;
    type Input = CreateExperimentReq;
    type Output = CreatedExperiment;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        ProjectIdPath { id }: ProjectIdPath,
        req: CreateExperimentReq,
    ) -> Answer<CreatedExperiment> {
        let chat = cx.chat?;
        let host = cx.host;
        blocking_api(move || {
            let store = Store::open()?;
            let project = crate::resolve::resolve_project(&store, &id)?;
            let _admission = host.admit(Admit::Project(&project.id))?;
            let parent = match &req.parent {
                Some(parent_id) => Some(RunsDb(&store).get_local_experiment(parent_id)?.ok_or_else(|| {
                    crate::resolve::not_found(format!(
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
                chat.clone(),
            )
            .map_err(refused)?;
            let mut warnings = Vec::new();
            if project.github_enabled() {
                if let Err(error) = Repo::open(&project.repo_path).publish(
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
            Ok(CreatedExperiment {
                experiment,
                defaulted_parent: req.parent.is_none() && parent.is_some(),
                warnings,
                repo: project.repo_path,
            })
        })
        .await
    }
}

pub struct GetExperiment;

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct ExperimentDetail {
    pub experiment: store::LocalExperiment,
}

impl Command for GetExperiment {
    const NAME: &'static str = "experiments.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/experiments/{id}";
    const AGENT: Agent = Agent::CLI;
    type Path = ExperimentPath;
    type Input = ();
    type Output = ExperimentDetail;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        _: Cx,
        ExperimentPath { id }: ExperimentPath,
        (): (),
    ) -> Answer<ExperimentDetail> {
        blocking_api(move || {
            let store = Store::open()?;
            Ok(ExperimentDetail {
                experiment: crate::resolve::resolve_experiment(&store, &id)?,
            })
        })
        .await
    }
}

pub struct UpdateExperiment;

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateExperimentReq {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(
        default,
        deserialize_with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub parent: Option<Option<String>>,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdatedExperiment {
    pub experiment: store::LocalExperiment,
    pub previous_parent_id: Option<String>,
}

impl Command for UpdateExperiment {
    const NAME: &'static str = "experiments.update";
    const METHOD: Option<Method> = Some(Method::PATCH);
    const PATH: &'static str = "/api/experiments/{id}";
    const AGENT: Agent = Agent::CLI;
    type Path = ExperimentPath;
    type Input = UpdateExperimentReq;
    type Output = UpdatedExperiment;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        ExperimentPath { id }: ExperimentPath,
        req: UpdateExperimentReq,
    ) -> Answer<UpdatedExperiment> {
        if req.description.is_none() && req.parent.is_none() {
            return Err(bad_request("nothing to update: pass description or parent"));
        }
        let host = cx.host;
        blocking_api(move || {
            let store = Store::open()?;
            let mut experiment = crate::resolve::resolve_experiment(&store, &id)?;
            let _admission = host.admit(Admit::Project(&experiment.project_id))?;
            let previous_parent = match &req.parent {
                Some(parent) => {
                    crate::experiments::move_experiment(&store, &experiment.id, parent.as_deref())
                        .map_err(refused)?
                        .parent_experiment_id
                }
                None => None,
            };
            if let Some(description) = req.description {
                experiment.description = Some(description);
                RunsDb(&store).update_local_experiment(&experiment)?;
            }
            Ok(UpdatedExperiment {
                experiment: crate::resolve::resolve_experiment(&store, &experiment.id)?,
                previous_parent_id: previous_parent,
            })
        })
        .await
    }
}

pub struct ArchiveExperiment;

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveExperimentRequest {
    pub direction: String,
    pub archived: bool,
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct ArchivedExperiments {
    pub ids: Vec<String>,
}

impl Command for ArchiveExperiment {
    const NAME: &'static str = "experiments.archive";
    const METHOD: Option<Method> = Some(Method::PATCH);
    const PATH: &'static str = "/api/experiments/{id}/archive";
    const AGENT: Agent = Agent::CLI;
    type Path = ExperimentPath;
    type Input = ArchiveExperimentRequest;
    type Output = ArchivedExperiments;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        ExperimentPath { id }: ExperimentPath,
        request: ArchiveExperimentRequest,
    ) -> Answer<ArchivedExperiments> {
        let direction = match request.direction.as_str() {
            "ancestors" => crate::experiments::ArchiveDirection::Ancestors,
            "descendants" => crate::experiments::ArchiveDirection::Descendants,
            "only" => crate::experiments::ArchiveDirection::Only,
            "region" => crate::experiments::ArchiveDirection::Region,
            "taskRegion" => crate::experiments::ArchiveDirection::TaskRegion,
            _ => {
                return Err(bad_request(
                    "direction must be ancestors, descendants, only, region, or taskRegion",
                ))
            }
        };
        let mut store = Store::open()?;
        let project_id = crate::resolve::resolve_experiment(&store, &id)?.project_id;
        let _admission = cx.host.admit(Admit::Project(&project_id))?;
        let ids = crate::experiments::set_archived(&mut store, &id, direction, request.archived)?;
        Ok(ArchivedExperiments { ids })
    }
}

pub struct DeleteExperiment;

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeletedExperiment {
    ok: bool,
    pub branch_commit: Option<String>,
    pub experiment: store::LocalExperiment,
    pub runs: usize,
}

impl Command for DeleteExperiment {
    const NAME: &'static str = "experiments.delete";
    const METHOD: Option<Method> = Some(Method::DELETE);
    const PATH: &'static str = "/api/experiments/{id}";
    const AGENT: Agent = Agent::CLI;
    type Path = ExperimentPath;
    type Input = ();
    type Output = DeletedExperiment;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        ExperimentPath { id }: ExperimentPath,
        (): (),
    ) -> Answer<DeletedExperiment> {
        let owners = cx.runs.owners;
        let host = cx.host;
        let runs = cx.runs.clone();
        let (response, chats) = blocking_api(move || {
            let store = Store::open()?;
            let experiment = crate::resolve::resolve_experiment(&store, &id)?;
            let _admission = host.admit(Admit::Project(&experiment.project_id))?;
            let mut chats = HashSet::new();
            for run in RunsDb(&store).list_runs_by_experiment(&experiment.id)? {
                chats.extend(RunsDb(&store).run_followers(&run.id)?);
            }
            let deleted =
                crate::experiments::delete_experiment(&store, &runs.leases, &experiment.id)
                    .map_err(refused)?;
            Ok((
                DeletedExperiment {
                    ok: true,
                    branch_commit: deleted.branch_commit,
                    experiment: deleted.experiment,
                    runs: deleted.runs,
                },
                chats,
            ))
        })
        .await?;
        for id in chats {
            match Store::open().and_then(|store| owners.chats.get_chat_session(&store, &id)) {
                Ok(session) => {
                    (cx.wiring.emit_session)(session).await;
                }
                Err(error) => eprintln!(
                    "orx up: could not refresh chat {id}'s sidebar card after deleting its runs: {error:#}"
                ),
            }
        }
        Ok(response)
    }
}

pub struct ListProjectRuns;

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct ProjectRunsQuery {
    #[serde(default)]
    pub stages: bool,
    pub experiment: Option<String>,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectRunList {
    pub runs: Vec<ApiRun>,
    pub experiment_titles: serde_json::Map<String, Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stages: Option<serde_json::Map<String, Value>>,
}

impl Command for ListProjectRuns {
    const NAME: &'static str = "runs.byProject";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/projects/{id}/runs";
    const AGENT: Agent = Agent::CLI;
    type Path = ProjectIdPath;
    type Input = ProjectRunsQuery;
    type Output = ProjectRunList;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        ProjectIdPath { id }: ProjectIdPath,
        query: ProjectRunsQuery,
    ) -> Answer<ProjectRunList> {
        let api = cx.runs;
        blocking_api(move || {
            let store = Store::open()?;
            let project = crate::resolve::resolve_project(&store, &id)?;
            let titles: serde_json::Map<String, Value> =
                crate::db::experiments(&store, &project.id)?
                    .into_iter()
                    .map(|exp| (exp.id.clone(), json!(exp.display_name())))
                    .collect();
            let mut runs = Vec::new();
            let mut stages = serde_json::Map::new();
            for run in RunsDb(&store).list_runs_by_project(&project.id)? {
                if query
                    .experiment
                    .as_deref()
                    .is_some_and(|experiment| run.experiment_id != experiment)
                {
                    continue;
                }
                if query.stages {
                    if let Some(snapshot) = crate::monitor::checkpoint(&store, &run.id)? {
                        stages.insert(run.id.clone(), json!(snapshot.phases));
                    }
                }
                runs.push(api.api_run(&store, &run)?);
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

pub struct RunTensorboard;

impl Command for RunTensorboard {
    const NAME: &'static str = "runs.tensorboard";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/runs/{id}/tensorboard";
    const AGENT: Agent = Agent::CLI;
    type Path = RunPath;
    type Input = ();
    type Output = RunDir;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(_: Cx, RunPath { id }: RunPath, (): ()) -> Answer<RunDir> {
        blocking_api(move || {
            let store = Store::open()?;
            let run = crate::resolve::resolve_run(&store, &id)?;
            let launch = RunsDb(&store)
                .engine_run_state(&run.id)?
                .and_then(|state| state.launch);
            run_dir(&run, launch.as_ref())?.ok_or_else(|| {
                bad_request(
                    "TensorBoard logs are kept only for local, Slurm, and SSH runs outside a container",
                )
            })
        })
        .await
    }
}

pub struct GetRun;

#[derive(Serialize, JsonSchema)]
pub struct RunView {
    run: ApiRun,
}

impl Command for GetRun {
    const NAME: &'static str = "runs.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/runs/{id}";
    type Path = RunPath;
    type Input = ();
    type Output = RunView;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(cx: Cx, RunPath { id }: RunPath, (): ()) -> Answer<RunView> {
        let store = Store::open()?;
        let run = crate::resolve::resolve_run(&store, &id)?;
        if is_terminal_status(&run.status) {
            if let Err(error) = compute::remove_hf_staging(&run) {
                eprintln!(
                    "orx up: could not remove run {id}'s Hugging Face staging folder: {error:#}"
                );
            }
        }
        Ok(RunView {
            run: cx.runs.api_run(&store, &run)?,
        })
    }
}

const INSTANCES_LIMIT: usize = 500;

pub struct ListInstances;

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Instance {
    #[serde(flatten)]
    run: ApiRun,
    #[serde(skip_serializing_if = "Option::is_none")]
    project_name: Option<String>,
}

#[derive(Serialize, JsonSchema)]
pub struct InstanceList {
    instances: Vec<Instance>,
}

impl Command for ListInstances {
    const NAME: &'static str = "instances.list";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/instances";
    type Path = ();
    type Input = ();
    type Output = InstanceList;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(cx: Cx, (): (), (): ()) -> Answer<InstanceList> {
        let store = Store::open()?;
        let names: HashMap<String, String> = projects::list(&store)?
            .into_iter()
            .map(|p| (p.id, p.name))
            .collect();
        let instances = RunsDb(&store)
            .list_runs(INSTANCES_LIMIT)?
            .into_iter()
            .map(|run| {
                Ok(Instance {
                    run: cx.runs.api_run(&store, &run)?,
                    project_name: names.get(&run.project_id).cloned(),
                })
            })
            .collect::<Result<_>>()?;
        Ok(InstanceList { instances })
    }
}

pub struct SshServiceActiveRuns;

impl Command for SshServiceActiveRuns {
    const NAME: &'static str = "sshService.activeRuns";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/ssh-service/active-runs";
    const AGENT: Agent = Agent::CLI;
    type Path = ();
    type Input = ();
    type Output = remote::ssh::service::ActiveRuns;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(_: Cx, (): (), (): ()) -> Answer<remote::ssh::service::ActiveRuns> {
        blocking_api(|| {
            Ok(remote::ssh::service::active_runs(crate::count_active_runs(
                &Store::open()?,
                compute::jobs::localbox::orphaned_job_is_running,
            )?))
        })
        .await
    }
}

pub struct CancelRun;

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CancelRunReq {
    pub reason: Option<String>,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(untagged, rename_all_fields = "camelCase")]
pub enum CancelledRun {
    AlreadyTerminal { ok: bool, already_terminal: bool },
    Cancelled { ok: bool, run: Box<ApiRun> },
}

impl Command for CancelRun {
    const NAME: &'static str = "runs.cancel";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/runs/{id}/cancel";
    const AGENT: Agent = Agent::CLI;
    type Path = RunPath;
    type Input = Option<CancelRunReq>;
    type Output = CancelledRun;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        RunPath { id }: RunPath,
        req: Option<CancelRunReq>,
    ) -> Answer<CancelledRun> {
        let chat = cx.chat?;
        cx.host.admit(Admit::DataDir)?;
        let store = Store::open()?;
        let run = crate::resolve::resolve_run(&store, &id)?;
        if is_terminal_status(&run.status) {
            return Ok(CancelledRun::AlreadyTerminal {
                ok: true,
                already_terminal: true,
            });
        }
        let (reason, stop) = match req {
            Some(req) => {
                exp_cancel_stop(chat.as_deref(), req.reason.as_deref()).map_err(bad_request)?
            }
            None => (
                "Cancel requested through orx up (dashboard or an older orx CLI).".into(),
                crate::db::StopContext::by(crate::db::StopBy::User),
            ),
        };
        cx.runs.cancel(&run, &reason, Some(&stop)).await?;
        let run = crate::resolve::resolve_run(&store, &id)?;
        Ok(CancelledRun::Cancelled {
            ok: true,
            run: Box::new(cx.runs.api_run(&store, &run)?),
        })
    }
}

pub struct RunLogs;

#[derive(Deserialize, JsonSchema)]
pub struct LogsQuery {
    cursor: Option<u64>,
    generation: Option<String>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LogChunk {
    generation: String,
    offset: u64,
    data_base64: String,
    next_cursor: u64,
    eof: bool,
}

impl Command for RunLogs {
    const NAME: &'static str = "runs.logs";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/runs/{id}/logs";
    type Path = RunPath;
    type Input = LogsQuery;
    type Output = LogChunk;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(_: Cx, RunPath { id }: RunPath, q: LogsQuery) -> Answer<LogChunk> {
        let store = Store::open()?;
        let run = RunsDb(&store)
            .get_run(&id)?
            .ok_or_else(|| not_found("run"))?;
        let complete = is_terminal_status(&run.status)
            && !RunsDb(&store).collection_pending(&id, crate::db::CollectionKind::Log)?;
        let snapshot = remote::ssh::service::logs::read(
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

pub struct RunDiff;

impl Command for RunDiff {
    const NAME: &'static str = "runs.diff";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/runs/{id}/diff";
    type Path = RunPath;
    type Input = ();
    type Output = DiffView;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(_: Cx, RunPath { id }: RunPath, (): ()) -> Answer<DiffView> {
        blocking_api(move || {
            let store = Store::open()?;
            let run = crate::resolve::resolve_run(&store, &id)?;
            let sha = run
                .commit_sha
                .clone()
                .ok_or_else(|| bad_request("run has no commit to diff"))?;
            let exp = crate::resolve::resolve_experiment(&store, &run.experiment_id)?;
            let project = crate::resolve::resolve_project(&store, &exp.project_id)?;
            let base = match exp.parent_experiment_id {
                Some(parent_id) => {
                    crate::resolve::resolve_experiment(&store, &parent_id)?.branch_name
                }
                None => project.baseline_branch.clone(),
            };
            let repo = Repo::open(&project.repo_path);
            Ok(diff_view(repo.diff(Diff::Range {
                base: &base,
                head: &sha,
            })?))
        })
        .await
    }
}

pub struct ExperimentDiff;

impl Command for ExperimentDiff {
    const NAME: &'static str = "experiments.diff";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/experiments/{id}/diff";
    type Path = ExperimentPath;
    type Input = ();
    type Output = DiffView;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(_: Cx, ExperimentPath { id }: ExperimentPath, (): ()) -> Answer<DiffView> {
        blocking_api(move || {
            let store = Store::open()?;
            let exp = crate::resolve::resolve_experiment(&store, &id)?;
            let project = crate::resolve::resolve_project(&store, &exp.project_id)?;
            let base = match &exp.parent_experiment_id {
                Some(parent_id) => {
                    crate::resolve::resolve_experiment(&store, parent_id)?.branch_name
                }
                None => project.baseline_branch.clone(),
            };
            let repo = Repo::open(&project.repo_path);
            Ok(diff_view(repo.diff(Diff::Range {
                base: &base,
                head: &exp.branch_name,
            })?))
        })
        .await
    }
}

pub struct ExperimentCommits;

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Commit {
    sha: String,
    subject: String,
    committed_at: i64,
}

#[derive(Serialize, JsonSchema)]
pub struct CommitList {
    commits: Vec<Commit>,
}

impl Command for ExperimentCommits {
    const NAME: &'static str = "experiments.commits";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/experiments/{id}/commits";
    type Path = ExperimentPath;
    type Input = ();
    type Output = CommitList;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(_: Cx, ExperimentPath { id }: ExperimentPath, (): ()) -> Answer<CommitList> {
        blocking_api(move || {
            let store = Store::open()?;
            let exp = crate::resolve::resolve_experiment(&store, &id)?;
            let project = crate::resolve::resolve_project(&store, &exp.project_id)?;
            let repo = Repo::open(&project.repo_path);
            let commits = match &exp.parent_experiment_id {
                Some(pid) => {
                    let parent = crate::resolve::resolve_experiment(&store, pid)?;
                    repo.commits(Some(&parent.branch_name), &exp.branch_name, 100)?
                }
                None if exp.branch_name != project.baseline_branch => {
                    repo.commits(Some(&project.baseline_branch), &exp.branch_name, 100)?
                }
                None => repo.commits(None, &exp.branch_name, 25)?,
            };
            Ok(CommitList {
                commits: commits
                    .into_iter()
                    .map(|c| Commit {
                        sha: c.sha,
                        subject: c.subject,
                        committed_at: c.committed_at,
                    })
                    .collect(),
            })
        })
        .await
    }
}

pub struct ExperimentCommitDiff;

impl Command for ExperimentCommitDiff {
    const NAME: &'static str = "experiments.commitDiff";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/experiments/{id}/commits/{sha}/diff";
    type Path = CommitPath;
    type Input = ();
    type Output = DiffView;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(_: Cx, CommitPath { id, sha }: CommitPath, (): ()) -> Answer<DiffView> {
        if !sha.chars().all(|c| c.is_ascii_hexdigit()) || sha.len() < 7 || sha.len() > 64 {
            return Err(bad_request("invalid commit sha"));
        }
        blocking_api(move || {
            let store = Store::open()?;
            let exp = crate::resolve::resolve_experiment(&store, &id)?;
            let project = crate::resolve::resolve_project(&store, &exp.project_id)?;
            Ok(diff_view(
                Repo::open(&project.repo_path).diff(Diff::Commit(&sha))?,
            ))
        })
        .await
    }
}

pub struct RunEngineSettings;

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RunEngine {
    enabled: bool,
    forced_by: Option<String>,
}

impl Command for RunEngineSettings {
    const NAME: &'static str = "settings.runEngine";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/settings/run-engine";
    type Path = ();
    type Input = ();
    type Output = RunEngine;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(_: Cx, (): (), (): ()) -> Answer<RunEngine> {
        Ok(RunEngine {
            enabled: true,
            forced_by: None,
        })
    }
}

pub struct SetRunEngine;

impl Command for SetRunEngine {
    const NAME: &'static str = "settings.setRunEngine";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/settings/run-engine";
    type Path = ();
    type Input = ();
    type Output = RunEngine;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(_: Cx, (): (), (): ()) -> Answer<RunEngine> {
        Err(bad_request(
            "Every build now uses the new experiment engine; update this app to remove the switch.",
        ))
    }
}
