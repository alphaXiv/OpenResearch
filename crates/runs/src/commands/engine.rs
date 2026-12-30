use crate::db::NoticeTarget;
use std::sync::Arc;
use std::time::Duration;

use api::{
    bad_request, blocking_api, not_found, Agent, ApiError, Command, ErrorBody, ErrorDetail, Method,
    OkReply, StatusCode, OK,
};
use compute::backend::{ByteRange, LogFile, LogPage, Release, WatchedRun};
use compute::handle::handle_of;
use compute::{Contact, StoredRun};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use store::Store;
use system::error::{anyhow, Context, Result};

use super::{refused, Cx, ExperimentPath, RunPath, Runs, Wiring};
use crate::db::RunsDb;
use crate::logs::{kept_log, kept_page};
use crate::run::ApiRun;
use crate::runtime::{ComputeAction, ComputeArgs};
use crate::Phase;
use compute::backend::ExpRunArgs;

pub struct Look;

impl Command for Look {
    const NAME: &'static str = "runs.look";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/runs/{id}/look";
    type Path = RunPath;
    type Input = ();
    type Output = crate::watch::LookStarted;
    type Error = RunError;
    type Cx = Cx;

    fn status(_: &Self::Output) -> StatusCode {
        StatusCode::ACCEPTED
    }

    async fn handle(
        cx: Cx,
        RunPath { id }: RunPath,
        (): (),
    ) -> std::result::Result<Self::Output, RunError> {
        use crate::watch::LookNow;
        let api = cx.runs.clone();
        tokio::task::spawn_blocking(move || {
            let store = Store::open_at(api.data_dir.clone())?;
            let run = RunsDb(&store)
                .get_run(&id)?
                .ok_or_else(|| not_found(&format!("Run {id}")))?;
            match crate::watch::look_now(api.owners, &store, &run) {
                Ok(look) => Ok(look),
                Err(LookNow::TooSoon(at)) => Err(RunError::TooSoon {
                    error: format!(
                        "The next look can start at {}.",
                        crate::monitor::clock_text(at)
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

type ApiResult<T> = std::result::Result<T, ApiError>;

pub struct Unavailable {
    pub host: Option<String>,
    pub since: i64,
    pub contact: &'static str,
}

pub enum RunError {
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

#[derive(Default, Deserialize, Serialize)]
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
    pub fn matches(&self, run: &StoredRun) -> bool {
        self.project.as_ref().is_none_or(|id| *id == run.project_id)
            && self
                .experiment
                .as_ref()
                .is_none_or(|id| *id == run.experiment_id)
            && self.run.as_ref().is_none_or(|id| *id == run.id)
    }
    pub fn rows(&self, api: &Runs) -> Result<Vec<StoredRun>> {
        let store = Store::open_at(api.data_dir.clone())?;
        if let Some(id) = &self.experiment {
            crate::resolve::resolve_experiment(&store, id)?;
        }
        if let Some(id) = &self.project {
            crate::resolve::resolve_project(&store, id)?;
        }
        let rows = if let Some(id) = &self.run {
            RunsDb(&store).get_run(id)?.into_iter().collect()
        } else if let Some(id) = &self.experiment {
            if self.wait {
                RunsDb(&store)
                    .latest_run_for_experiment(id)?
                    .into_iter()
                    .collect()
            } else {
                RunsDb(&store).list_runs_by_experiment(id)?
            }
        } else if let Some(id) = &self.project {
            RunsDb(&store).list_runs_by_project(id)?
        } else {
            RunsDb(&store).list_runs(200)?
        };
        Ok(rows.into_iter().filter(|run| self.matches(run)).collect())
    }
}

pub struct CreateRun;

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LaunchedRun {
    pub run: ApiRun,
    pub backend: String,
    pub warnings: Vec<String>,
    pub demo_run_label: Option<String>,
}

impl Command for CreateRun {
    const NAME: &'static str = "runs.create";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/runs";
    const AGENT: Agent = Agent::CLI;
    type Path = ();
    type Input = ExpRunArgs;
    type Output = LaunchedRun;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(cx: Cx, (): (), mut args: ExpRunArgs) -> ApiResult<LaunchedRun> {
        let chat = cx.chat?;
        let api = cx.runs.clone();
        let experiment = crate::resolve::resolve_experiment(&api.store(), &args.exp_id)?;
        args.chat_session_id = chat;
        let (id, backend, warnings) = (cx.wiring.launch)(experiment.clone(), args)
            .await
            .map_err(refused)?;
        let run = api.run(&id).and_then(|run| api.api_run(&api.store(), &run)).map_err(|error| {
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
            demo_run_label: (cx.wiring.demo_run_label)(&experiment).map(str::to_owned),
        })
    }
}

pub struct ListRuns;

#[derive(Default, Deserialize, Serialize, JsonSchema)]
#[schemars(rename = "Filter")]
pub struct RunsQuery {
    pub project: Option<String>,
    pub experiment: Option<String>,
    pub run: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wait: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub follow: bool,
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct RunRows {
    pub runs: Vec<StoredRun>,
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
    type Cx = Cx;

    async fn handle(cx: Cx, (): (), query: RunsQuery) -> ApiResult<RunRows> {
        let api = cx.runs.clone();
        let filter = Filter {
            project: query.project,
            experiment: query.experiment,
            run: query.run,
            wait: query.wait,
            follow: query.follow,
        };
        blocking_api(move || {
            Ok(RunRows {
                runs: filter.rows(&api)?,
            })
        })
        .await
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct StatusQuery {
    #[serde(default)]
    pub scheduler: bool,
    pub run: Option<String>,
}

pub struct ExperimentStatus;

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StatusView {
    pub experiment: store::LocalExperiment,
    pub parent_branch: Option<String>,
    pub project_run_command: Option<String>,
    pub runs: Vec<ApiRun>,
    pub selected: Option<String>,
    pub monitor: Value,
    pub monitor_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scheduler: Option<Value>,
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
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        ExperimentPath { id }: ExperimentPath,
        query: StatusQuery,
    ) -> ApiResult<StatusView> {
        let api = cx.runs.clone();
        let scheduler = query.scheduler;
        let mut status = blocking_api(move || {
            let store = Store::open_at(api.data_dir.clone())?;
            let experiment = crate::resolve::resolve_experiment(&store, &id)?;
            let parent_branch = match &experiment.parent_experiment_id {
                Some(parent) => RunsDb(&store)
                    .get_local_experiment(parent)?
                    .map(|parent| parent.branch_name),
                None => None,
            };
            let project_command = ::projects::get_local_project(&store, &experiment.project_id)?
                .and_then(|project| project.run_command);
            let rows = RunsDb(&store).list_runs_by_experiment(&experiment.id)?;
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
                Some(run) => match crate::monitor::monitor(&api.engine, &store, run) {
                    Ok((_, monitor)) => (crate::monitor::bounded(monitor), None),
                    Err(cause) => (
                        crate::monitor::offline(
                            api.owners,
                            &store,
                            run,
                            system::now_ms(),
                            api.cancel_error(&run.id),
                        )?,
                        Some(format!("{cause:#}")),
                    ),
                },
                None => (Value::Null, None),
            };
            let mut runs = rows
                .iter()
                .map(|row| api.api_run(&store, row))
                .collect::<Result<Vec<_>>>()?;
            if let (Some(run), Some(row)) = (runs.first_mut(), rows.first()) {
                run.run = crate::run::Run::from_store(&store, row, api.cancel_error(&row.id))?;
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
        .filter(compute::jobs::BackendDescriptor::is_slurm)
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

pub struct Wake;

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Woken {
    pub run_id: String,
    pub outcome: WakeOutcome,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum WakeOutcome {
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
    type Cx = Cx;

    async fn handle(cx: Cx, ExperimentPath { id }: ExperimentPath, (): ()) -> ApiResult<Woken> {
        let owners = cx.runs.owners;
        let chat = cx.chat?;
        let api = cx.runs.clone();
        let session_id = chat.ok_or_else(|| {
            ApiError(
                StatusCode::BAD_REQUEST,
                "`orx exp wake` is only available inside a local `orx up` agent session.".into(),
            )
        })?;
        blocking_api(move || {
            let session_id = session_id.as_str();
            let store = Store::open_at(api.data_dir.clone())?;
            if owners.chats.get_chat_session(&store, session_id)?.is_none() {
                return Err(ApiError(
                    StatusCode::GONE,
                    format!("The current chat session {session_id} no longer exists."),
                ));
            }
            crate::resolve::resolve_experiment(&store, &id)?;
            let run = RunsDb(&store)
                .latest_run_for_experiment(&id)?
                .ok_or_else(|| {
                    ApiError(
                        StatusCode::CONFLICT,
                        format!("Experiment {id} has no runs to wake for."),
                    )
                })?;
            let outcome = if run.status == "cancelled" {
                WakeOutcome::Cancelled
            } else {
                let now = system::now_ms();
                RunsDb(&store).subscribe_run(owners, &run.id, session_id, now)?;
                if !crate::db::is_terminal_status(&run.status) {
                    WakeOutcome::Scheduled
                } else {
                    let body = crate::notify::terminal_notice_body(owners, &store, &run)?;
                    let terminal = crate::db::TERMINAL;
                    if RunsDb(&store).insert_run_notice(
                        owners,
                        NoticeTarget {
                            run: &run.id,
                            chat: session_id,
                        },
                        terminal,
                        terminal,
                        &body,
                        now,
                    )? {
                        api.engine.notices_queued(vec![session_id.to_owned()]);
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

pub struct Estimate;

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct Estimated {
    pub text: String,
}

impl Command for Estimate {
    const NAME: &'static str = "experiments.estimate";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/experiments/{id}/estimate";
    const AGENT: Agent = Agent::CLI;
    type Path = ExperimentPath;
    type Input = ExpRunArgs;
    type Output = Estimated;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        ExperimentPath { id }: ExperimentPath,
        mut args: ExpRunArgs,
    ) -> ApiResult<Estimated> {
        args.exp_id = id;
        let estimate = cx.wiring.estimate;
        blocking_api(move || {
            let text = estimate(args).map_err(refused)?;
            Ok(Estimated { text })
        })
        .await
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReviseRequest {
    pub experiment_id: String,
}

pub struct Revise;

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct Revised {
    pub run: ApiRun,
    pub revising: bool,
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
    type Cx = Cx;

    async fn handle(cx: Cx, RunPath { id }: RunPath, request: ReviseRequest) -> ApiResult<Revised> {
        let chat = cx.chat?;
        let api = cx.runs;
        let run = api.run(&id)?;
        let experiment = &request.experiment_id;
        let Some(chat) = chat.as_deref() else {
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
        if let Some(newest) = RunsDb(&store)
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
        let Some(turn) = turns::db::active_chat_turn(&store, chat)? else {
            return Err(ApiError(
                StatusCode::CONFLICT,
                format!("Chat {chat} has no turn going, so nothing would be revising run {id}."),
            ));
        };
        RunsDb(&store).record_revision(&id, &turn)?;
        crate::monitor::advance(&api.engine, &store, &run, system::now_ms())?;
        drop(store);
        let state = RunsDb(&api.store()).engine_run_state(&id)?;
        api.engine.bus.publish(crate::bus::RunEvent::Changed {
            run_id: id.clone(),
            phase: Phase::Cancelled,
            contact: state.map_or(compute::Contact::Live, |state| state.contact),
            cancelling: false,
        });
        let run = api.run(&id)?;
        let revising = RunsDb(&api.store()).run_revising(&run)?;
        let run = api.api_run(&api.store(), &run)?;
        Ok(Revised { run, revising })
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FlagRequest {
    pub flag_id: String,
    pub choice: String,
    pub reason: Option<String>,
    pub request_id: Option<String>,
}

async fn choose(
    wiring: &Wiring,
    api: &Runs,
    id: &str,
    chat: Option<&str>,
    request: FlagRequest,
) -> std::result::Result<(Value, StoredRun), ApiError> {
    let owners = api.owners;
    use crate::flags;
    let run = api.run(id)?;
    let flag_id = request.flag_id.trim();
    let choice = request.choice.as_str();
    if !matches!(choice, "keep" | "stop" | "ask") {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            format!("A flag's choice is keep, stop or ask (got \"{choice}\")."),
        ));
    }
    let (stop_words, stop) =
        super::exp_cancel_stop(chat, request.reason.as_deref()).map_err(bad_request)?;
    let stop_words = match (chat, request.reason.as_deref().map(str::trim)) {
        (Some(_), _) => stop_words,
        (None, Some(reason)) => format!("Stopped by the user at flag {flag_id}: {reason}"),
        (None, None) => format!("Stopped by the user at flag {flag_id}."),
    };
    let reread = |store: &Store, run: &StoredRun| -> std::result::Result<Value, ApiError> {
        flags::read(owners, store, run)?
            .into_iter()
            .find(|flag| flag["id"] == flag_id)
            .ok_or_else(|| ApiError::from(anyhow!("Run {id}'s flag {flag_id} is gone")))
    };
    let now = system::now_ms();
    let planned = {
        let store = api.store();
        plan_choice(owners, &store, &run, flag_id, choice, chat, &request)?
    };
    let Some((choices, touched)) = planned else {
        return Ok((reread(&api.store(), &run)?, run));
    };
    let stopping = (choice == "stop").then_some((stop_words.as_str(), &stop));
    let chosen = RunsDb(&api.store()).record_flag_choices(owners, &choices, stopping, now)?;
    match chosen {
        crate::db::Chosen::Settled => {
            let run = api.run(id)?;
            let flag = reread(&api.store(), &run)?;
            return Err(ApiError(StatusCode::CONFLICT, settled(&run, &flag)));
        }
        crate::db::Chosen::Repeated => {}
        crate::db::Chosen::Recorded if choice == "stop" => {
            if let Err(error) = api.cancel(&run, &stop_words, Some(&stop)).await {
                eprintln!("orx up: stopping run {id} at flag {flag_id}: {error:#}");
            }
        }
        crate::db::Chosen::Recorded => {}
    }
    let woken: Vec<String> = choices
        .iter()
        .flat_map(|choice| choice.wakes.iter().map(|(chat, _)| chat.clone()))
        .collect();
    (wiring.resume_chats)(woken.clone()).await;
    let store = api.store();
    api.engine.notices_queued(woken);
    for touched in &touched {
        let Some(touched) = &RunsDb(&store).get_run(&touched.id)? else {
            continue;
        };
        crate::monitor::advance(&api.engine, &store, touched, now)?;
        let state = RunsDb(&store).engine_run_state(&touched.id)?;
        let phase = Phase::parse(&touched.status).unwrap_or(Phase::Running);
        api.engine.bus.publish(crate::bus::RunEvent::Changed {
            run_id: touched.id.clone(),
            phase,
            contact: state.map_or(compute::Contact::Live, |state| state.contact),
            cancelling: choice == "stop" && touched.id == id,
        });
    }
    let run = RunsDb(&store)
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

type ChoicePlan = (Vec<crate::db::FlagChoice>, Vec<StoredRun>);

fn plan_choice(
    owners: store::Owners,
    store: &Store,
    run: &StoredRun,
    flag_id: &str,
    choice: &str,
    chat: Option<&str>,
    request: &FlagRequest,
) -> std::result::Result<Option<ChoicePlan>, ApiError> {
    use crate::flags;
    let id = run.id.as_str();
    let exp = &run.experiment_id;
    let all = flags::read(owners, store, run)?;
    let Some(flag) = all.iter().find(|flag| flag["id"] == flag_id) else {
        return Err(ApiError(
            StatusCode::NOT_FOUND,
            format!("Run {id} has no flag {flag_id}; run `orx exp status {exp} --run {id}` to see its flags."),
        ));
    };
    let repeated = request.request_id.as_deref().is_some_and(|request| {
        RunsDb(store).run_flag_events(id).is_ok_and(|events| {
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
    if choice == "stop" && crate::db::is_terminal_status(&run.status) {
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
    let mut choices = vec![crate::db::FlagChoice {
        run_id: id.to_owned(),
        body: body(flag_id),
        wakes: Vec::new(),
    }];
    let mut touched = vec![run.clone()];
    if choice == "ask" && chat.is_none() {
        let mut asked = vec![(run.clone(), flag.clone())];
        if let Some(look) = flag["lookId"].as_str().and_then(|look| look.parse().ok()) {
            for row in RunsDb(store)
                .watch_look_runs(look)?
                .into_iter()
                .filter(|row| row.run_id != id)
            {
                let Some(other) = RunsDb(store).get_run(&row.run_id)? else {
                    continue;
                };
                let theirs = flags::read(owners, store, &other)?;
                if let Some(open) = theirs
                    .iter()
                    .find(|f| f["lookId"] == flag["lookId"] && !flags::settled(f))
                {
                    choices.push(crate::db::FlagChoice {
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
            let home = RunsDb(store)
                .run_followers(&asked_run.id)?
                .into_iter()
                .find(|chat| {
                    owners
                        .chats
                        .get_chat_session(store, chat)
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

pub struct ChooseFlag;

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct FlagChosen {
    pub flag: Value,
    pub run: ApiRun,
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
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        RunPath { id }: RunPath,
        request: FlagRequest,
    ) -> ApiResult<FlagChosen> {
        let chat = cx.chat?;
        let api = cx.runs.clone();
        let (flag, run) = choose(&cx.wiring, &api, &id, chat.as_deref(), request).await?;
        let run = api.api_run(&api.store(), &run)?;
        Ok(FlagChosen { flag, run })
    }
}

fn abandon_run(api: &Runs, id: &str) -> ApiResult<()> {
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
    if crate::db::is_terminal_status(&run.status) {
        return Err(ended(&run));
    }
    let contact = RunsDb(&api.store())
        .engine_run_state(id)?
        .map_or(Contact::Live, |state| state.contact);
    if contact == Contact::Live && api.cancel_error(id).is_none() {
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

pub struct Abandon;

impl Command for Abandon {
    const NAME: &'static str = "runs.abandon";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/runs/{id}/abandon";
    const AGENT: Agent = Agent::CLI;
    type Path = RunPath;
    type Input = ();
    type Output = ApiRun;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(cx: Cx, RunPath { id }: RunPath, (): ()) -> ApiResult<ApiRun> {
        let api = cx.runs;
        abandon_run(&api, &id)?;
        let run = api.run(&id)?;
        let view = api.api_run(&api.store(), &run)?;
        Ok(view)
    }
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HostView {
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
pub enum HostStatus {
    Idle,
    Connecting,
    Live,
    Backoff,
    NeedsAuth,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HostClassName {
    Key,
    Interactive,
}

pub fn host_view(
    store: &Store,
    alias: &str,
    root: &str,
    state: &remote::transport::HostState,
) -> Result<HostView> {
    use remote::transport::{HostClass, Status};
    let class = remote::transport::host_class(store, alias)?;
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

pub struct Hosts;

impl Command for Hosts {
    const NAME: &'static str = "compute.hosts";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/compute/hosts";
    type Path = ();
    type Input = ();
    type Output = Vec<HostView>;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(cx: Cx, (): (), (): ()) -> ApiResult<Vec<HostView>> {
        let api = cx.runs;
        let store = api.store();
        Ok(remote::transport::host_roots(&store)?
            .into_iter()
            .map(|(alias, root, state)| host_view(&store, &alias, &root, &state))
            .collect::<Result<_>>()?)
    }
}

pub struct RetryHost;

impl Command for RetryHost {
    const NAME: &'static str = "compute.retryHost";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/compute/hosts/{alias}/retry";
    type Path = HostAliasPath;
    type Input = ();
    type Output = HostView;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(cx: Cx, HostAliasPath { alias }: HostAliasPath, (): ()) -> ApiResult<HostView> {
        use remote::transport::{HostClass, Status};
        let api = cx.runs.clone();
        let states = api.host_states(&alias);
        if states.is_empty() {
            return Err(ApiError(StatusCode::NOT_FOUND, "Host not in use".into()));
        }
        let key = remote::transport::host_class(&api.store(), &alias)? == Some(HostClass::Key);
        if states.iter().any(|(_, state)| {
            !matches!(state.status, Status::Live | Status::Connecting)
                && (state.status == Status::NeedsAuth || !key)
        }) {
            return Err(ApiError(
                StatusCode::CONFLICT,
                "Host requires Connect".into(),
            ));
        }
        api.retry_host(&alias).await;
        let states = api.host_states(&alias);
        let (root, state) = states
            .iter()
            .max_by_key(|(_, state)| state.status.severity())
            .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "Host not in use".into()))?;
        let view = host_view(&api.store(), &alias, root, state)?;
        Ok(view)
    }
}

pub struct Cleanup;

impl Command for Cleanup {
    const NAME: &'static str = "runs.cleanup";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/runs/{id}/cleanup";
    type Path = RunPath;
    type Input = ();
    type Output = CleanedUp;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(cx: Cx, RunPath { id }: RunPath, (): ()) -> ApiResult<CleanedUp> {
        let api = cx.runs.clone();
        let run = api.run(&id)?;
        if !crate::db::is_terminal_status(&run.status) {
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
        if !handle.cleanable() {
            return Err(ApiError(
                StatusCode::CONFLICT,
                format!(
                    "Run {id} was started by orx 0.2.x, and this version of orx cannot clean up \
                     what 0.2.x left for it. Nothing was removed."
                ),
            ));
        }
        Ok(CleanedUp(api.cleanup(&WatchedRun { id, handle }).await?))
    }
}

#[derive(Serialize, Deserialize)]
#[serde(transparent)]
pub struct CleanedUp(supervisor_shared::messages::CleanupAck);

impl JsonSchema for CleanedUp {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "CleanupAck".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({ "enum": ["accepted", "nothing_lingering"] })
    }
}

#[derive(Deserialize, JsonSchema)]
pub struct HostAliasPath {
    alias: String,
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct ComputeActionPath {
    pub action: String,
}

pub struct Compute;

impl Command for Compute {
    const NAME: &'static str = "compute.check";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/compute/{action}";
    const AGENT: Agent = Agent::CLI;
    type Path = ComputeActionPath;
    type Input = ComputeArgs;
    type Output = ComputeCheck;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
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
        let api = cx.runs.clone();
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
        api.compute(action, args, prompt)
            .await
            .map(ComputeCheck)
            .map_err(bad_request)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(transparent)]
pub struct ComputeCheck(pub Value);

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
pub struct LogQuery {
    pub start: u64,
    pub end: u64,
    pub ident: Option<String>,
}

pub struct RunLog;

impl Command for RunLog {
    const NAME: &'static str = "runs.log";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/runs/{id}/log";
    const AGENT: Agent = Agent::CLI;
    type Path = RunPath;
    type Input = LogQuery;
    type Output = RunLogPage;
    type Error = RunError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        RunPath { id }: RunPath,
        query: LogQuery,
    ) -> std::result::Result<RunLogPage, RunError> {
        let api = cx.runs.clone();
        let expected = query
            .ident
            .map(compute::backend::FileIdent::try_from)
            .transpose()
            .map_err(bad_request)?;
        let range = ByteRange {
            start: query.start,
            end: query.end,
        };
        let page = read_log(&api, &id, range, expected)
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
pub struct RunLogPage {
    #[serde(flatten)]
    pub page: LogPage,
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

pub struct ReadLog;

impl Command for ReadLog {
    const NAME: &'static str = "runs.readLog";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/runs/{id}/log/read";
    const AGENT: Agent = Agent::CLI;
    type Path = RunPath;
    type Input = ();
    type Output = OkReply;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(cx: Cx, RunPath { id }: RunPath, (): ()) -> ApiResult<OkReply> {
        let chat = cx.chat?;
        let api = cx.runs.clone();
        blocking_api(move || {
            let store = Store::open_at(api.data_dir.clone())?;
            let run = crate::resolve::resolve_run(&store, &id)?;
            if let Some(chat) = &chat {
                if crate::db::is_terminal_status(&run.status)
                    && !RunsDb(&store)
                        .collection_pending(&run.id, crate::db::CollectionKind::Log)?
                {
                    RunsDb(&store).result_read_by_agent(&run.id, chat, system::now_ms())?;
                }
            }
            Ok(OK)
        })
        .await
    }
}

pub async fn read_log(
    api: &Runs,
    id: &str,
    range: ByteRange,
    expected: Option<compute::backend::FileIdent>,
) -> ApiResult<std::result::Result<LogPage, Unavailable>> {
    if range.end < range.start
        || range.end - range.start > supervisor_shared::messages::MAX_PAGE_LEN
    {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "Choose a log range of at most 1 MiB".into(),
        ));
    }
    let run = api.run(id)?;
    let terminal = crate::db::is_terminal_status(&run.status)
        && !RunsDb(&api.store()).collection_pending(id, crate::db::CollectionKind::Log)?;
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
        let ident = compute::backend::FileIdent {
            dev: 0,
            ino: u64::from_be_bytes(digest[..8].try_into().unwrap()),
        };
        if snapshot.offset != range.start || expected.as_ref().is_some_and(|e| *e != ident) {
            return Ok(Ok(LogPage::Reset {
                info: Some(supervisor_shared::messages::LogInfo {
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
        let backend = api.backend(&run)?;
        let watched = WatchedRun {
            id: id.to_owned(),
            handle,
        };
        let page = backend
            .read_log(&watched, LogFile::Log, range, expected.as_ref())
            .await;
        if terminal {
            backend.release(Release::Unwatched(&watched)).await?;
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
        return Err(bad_request(error));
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
    let host = crate::run::run_host(&api.store(), &run).ok().flatten();
    Ok(Err(Unavailable {
        host,
        since,
        contact,
    }))
}
