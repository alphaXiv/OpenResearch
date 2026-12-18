use std::collections::HashSet;
use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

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

use super::command::{Agent, Command, Cx};
use super::ApiError;
use super::SessionPath;
use ::runs::bus::RunEvent;
use ::runs::commands::engine::{read_log, Filter, Unavailable};
use ::runs::commands::RunHost;
use ::runs::logs::{kept_log, kept_page};
pub(crate) use ::runs::runtime::{Commands, ComputeAction, ComputeArgs, PromptEndpoint};
use axum::http::Method;
use compute::api::{ByteRange, LogPage};
use runs::Engine;
use schemars::JsonSchema;
use store::{Store, StoredRun};
use system::error::{anyhow, Context, Result};

static SERVER: OnceLock<Arc<Api>> = OnceLock::new();

pub(crate) type Admit = Box<dyn Fn(&str) -> Result<Box<dyn Send>> + Send + Sync>;

pub(crate) struct Api {
    instance: String,
    token: String,
    pub(crate) runs: Arc<RunHost>,
    admit: Admit,
    chat: Arc<chats::ChatHost>,
    clients: AtomicUsize,
}

impl Api {
    pub fn new(
        instance: String,
        token: String,
        engine: Arc<Engine>,
        commands: Arc<dyn Commands>,
        admit: Admit,
        chat: Arc<chats::ChatHost>,
        data_dir: PathBuf,
    ) -> Result<Self> {
        Ok(Self {
            instance,
            token,
            runs: Arc::new(RunHost::new(engine, commands, data_dir)?),
            admit,
            chat,
            clients: AtomicUsize::new(0),
        })
    }

    pub(crate) async fn launch(
        &self,
        experiment: &store::LocalExperiment,
        mut args: crate::ExpRunArgs,
    ) -> Result<(String, String, Vec<String>)> {
        let project = experiment.project_id.clone();
        let admission = (self.admit)(&project)?;
        let defaulted = args.backend.is_none();
        crate::local::apply_compute_default(
            &self.runs.store(),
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
            let store = self.runs.store();
            let mut warnings = crate::local::trackio::launch_warnings(&store, &project, &backend)?;
            warnings.extend(store.get_local_project(&project)?.and_then(|project| {
                ::runs::experiments::legacy_root_warning(&project, experiment)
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
        let id = self
            .runs
            .commands
            .run(args, admission)
            .await
            .map_err(warned)?;
        if let Some(chat) = chat {
            if let Err(error) = chats::report::after_turn(&self.runs.store(), &chat) {
                eprintln!("orx up: report: marking chat {chat}'s launch of run {id}: {error:#}");
            }
        }
        Ok((id, backend, warnings))
    }

    fn view(&self, run: &StoredRun) -> Result<Value> {
        Ok(serde_json::to_value(self.runs.api_run(run)?)?)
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
                    let stored = match self.runs.run(&run.run_id) {
                        Ok(stored) => stored,
                        Err(error) => {
                            eprintln!("orx up: could not stop run {}: {error:#}", run.run_id);
                            continue;
                        }
                    };
                    let launched = compute::handle::handle_of(&stored).is_some();
                    unsettled |= !launched || self.runs.engine.delivering_cancel(&stored.id);
                    if !asked.insert((run.run_id, launched)) {
                        continue;
                    }
                    stops.push(async move {
                        if let Err(error) = self
                            .runs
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
        let mut work = self.runs.store().pending_work(&working)?;
        for agent in &mut work.agents {
            agent.resumes_after_restart = !stopped.contains(&agent.session_id);
        }
        Ok(work)
    }

    pub(super) async fn busy(&self) -> Result<bool> {
        Ok(!self.pending_work().await?.is_empty()
            || self.runs.store().has_unsent_run_notices()?
            || self.sse_clients() != 0)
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
        ::runs::media::open_preview(&store, &run, &query.path, &query.v)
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

type ApiResult<T> = std::result::Result<T, ApiError>;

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
    match read_log(&api.runs, id, range, expected).await {
        Ok(Ok(page)) => Ok(page),
        Ok(Err(Unavailable { host, .. })) => Err(anyhow!(
            "The log is on {}, which is out of contact",
            host.as_deref().unwrap_or("the run's machine")
        )),
        Err(ApiError(_, message)) => Err(anyhow!("{message}")),
    }
}

pub(crate) fn notices_queued(chats: Vec<String>) {
    if let (Ok(api), false) = (installed(), chats.is_empty()) {
        api.runs.engine.bus.publish(RunEvent::Notices { chats });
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
        api.runs.engine.bus.publish(RunEvent::FlagReview { run_id });
    }
}

pub(crate) fn cancel_error(run_id: &str) -> Option<String> {
    installed().ok()?.runs.engine.cancel_error(run_id)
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
    installed()?.runs.commands.cancel(run, reason, stop).await
}

pub(crate) fn host_target(host: &str, slurm: bool) -> Result<remote::ssh::SshTarget> {
    installed()?.runs.commands.host_target(host, slurm)
}

pub(crate) fn host_states(host: &str) -> Result<Vec<(String, remote::transport::HostState)>> {
    Ok(installed()?.runs.commands.host_states(host))
}

pub(crate) async fn check_compute(
    action: ComputeAction,
    args: ComputeArgs,
    prompt: Option<remote::transport::Prompt>,
) -> Result<Value> {
    installed()?
        .runs
        .commands
        .compute(action, args, prompt)
        .await
}

pub(crate) fn follow_log(run: &str) -> Result<Box<dyn Send>> {
    installed()?.runs.commands.follow_log(run)
}

pub(crate) fn run_events() -> Result<broadcast::Receiver<RunEvent>> {
    Ok(installed()?.runs.engine.bus.subscribe())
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

pub(crate) struct Milestone;

#[derive(Serialize, Deserialize, JsonSchema)]
pub(crate) struct MilestoneRequest {
    pub(crate) note: String,
    #[serde(default)]
    pub(crate) stop: bool,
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
    type Cx = super::command::Cx;

    async fn handle(
        _: Cx,
        SessionPath { id }: SessionPath,
        request: MilestoneRequest,
    ) -> ApiResult<MilestoneNoted> {
        use chats::report;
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
        let stopped = {
            let store = api.runs.store();
            // Not 404, which `orx milestone` reads as an `orx up` older than this route.
            let chat = store.get_chat_session(&id)?.ok_or_else(|| {
                ApiError(
                    StatusCode::GONE,
                    format!("Chat {id} no longer exists, so it has no status report."),
                )
            })?;
            if request.stop {
                match chats::research::may_stop(&store, &id)? {
                chats::research::Stop::NotResearching => {
                    return Err(ApiError(
                        StatusCode::CONFLICT,
                        "This chat isn't researching on its own, so there is nothing to stop and nothing was noted. Run `orx milestone \"<what changed>\"` without --stop.".into(),
                    ))
                }
                chats::research::Stop::TooSoon { reviews } => {
                    return Err(ApiError(
                        StatusCode::CONFLICT,
                        format!(
                            "Not yet: this chat has had {reviews} of the {} direction reviews it needs before it may stop on its own, and nothing was noted. Pivot to an adjacent idea you haven't tried (`orx-experiment-tree` references/review.md) and keep going.",
                            chats::research::REVIEWS_BEFORE_STOP
                        ),
                    ))
                }
                chats::research::Stop::Allowed => {}
            }
            }
            let noted = report::milestone(&store, &chat, &note)?;
            if !request.stop {
                return Ok(match noted {
                    report::Milestone::Noted => MilestoneNoted::Noted { noted: true },
                    report::Milestone::Skipped(why) => {
                        MilestoneNoted::Skipped { noted: false, why }
                    }
                });
            }
            store.stop_chat_research(&id, system::now_ms())?;
            store.get_chat_session(&id)?
        };
        api.chat.emit_session(stopped).await;
        Ok(MilestoneNoted::Noted { noted: true })
    }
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
    type Cx = super::command::Cx;

    async fn handle(_: Cx, (): (), (): ()) -> ApiResult<store::PendingWork> {
        Ok(installed()?.pending_work().await?)
    }
}

fn view_answer(answer: std::result::Result<Value, ::runs::view::Refusal>) -> Response {
    use ::runs::view::Refusal;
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
    work: impl FnOnce() -> std::result::Result<Value, ::runs::view::Refusal> + Send + 'static,
) -> Response {
    match tokio::task::spawn_blocking(work).await {
        Ok(answer) => view_answer(answer),
        Err(cause) => view_answer(Err(::runs::view::Refusal::Failed(cause.to_string()))),
    }
}

async fn view(State(api): State<Arc<Api>>, Path(id): Path<String>) -> Response {
    blocking_view(move || ::runs::view::described(&Store::open_at(api.runs.data_dir.clone())?, &id))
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
) -> std::result::Result<Value, ::runs::view::Refusal> {
    let store = api.runs.store();
    let current = ::runs::view::etag(store.experiment_monitor_settings(id)?.as_ref());
    let source = ::runs::view::Source {
        file: body.file.as_deref(),
        patterns: body.pattern_file.as_deref(),
        config: body.config_file.as_deref(),
    };
    let saved = ::runs::view::set(
        &store,
        id,
        expected.unwrap_or(&current),
        body.markup.as_deref(),
        body.patterns.as_ref(),
        body.config.as_ref(),
        &source,
    )?;
    if body.patterns.is_some() {
        api.runs.commands.collect_signals_now();
    }
    match store.list_runs_by_experiment(id) {
        Ok(runs) => {
            let now = system::now_ms();
            for run in runs {
                if let Err(error) = ::runs::monitor::advance(&store, &run, now) {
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
    edit: ::runs::view::ChartEdit,
}

async fn edit_chart(
    State(api): State<Arc<Api>>,
    Path(id): Path<String>,
    Json(body): Json<ChartEditBody>,
) -> Response {
    use runs::{monitor, view};
    use view::Refusal;

    blocking_view(move || {
        let changed = || {
            Refusal::Changed(
                "The experiment's view changed. Choose the chart setting again.".into(),
            )
        };
        let (experiment, expected) = {
            let store = api.runs.store();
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
    use ::runs::view::Refusal;
    let reading = api.clone();
    let shown = move || {
        let chat = caller.chat_session_id.as_deref().ok_or_else(|| {
            Refusal::Invalid(
                "Pass a run id: `orx exp view show RUN`. Find run ids with `orx runs <projectId>`."
                    .into(),
            )
        })?;
        let runs: Vec<String> = reading
            .runs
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
    use ::runs::view::Refusal;
    let body = Arc::new(body);
    let (given, run) = (body.clone(), id.clone());
    let reading = api.clone();
    let patterns = tokio::task::spawn_blocking(move || {
        let store = reading.runs.store();
        let row = store
            .get_run(&run)?
            .ok_or_else(|| Refusal::Missing(format!("Run {run} not found.")))?;
        let source = ::runs::view::Source {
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
                json!(::runs::view::stored_patterns(&row.experiment_id, raw.as_ref())?.patterns)
            }
        };
        let patterns = ::runs::view::patterns(&list, &source, &fix)?.1;
        let generation = if show && patterns.is_some() {
            ::runs::monitor::checkpoint(&store, &run)?.map(|snapshot| snapshot.generation.clone())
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
        Some(patterns) => {
            match ::runs::view::fold_for_check(&id, patterns, CHECK_BYTES, |range, expected| {
                let (api, id) = (&api, &id);
                async move {
                    match read_log(&api.runs, id, range, expected).await {
                        Ok(Ok(page)) => Ok(page),
                        Ok(Err(Unavailable { host, .. })) => Err(anyhow!(
                            "the host {} holding it cannot be reached",
                            host.unwrap_or_default()
                        )),
                        Err(ApiError(_, message)) => Err(anyhow!("{message}")),
                    }
                }
            })
            .await
            {
                Ok(folded) => Some(folded),
                Err(error) => {
                    let message = format!(
                        "Run {id}'s log could not be read to check its patterns: {error:#}"
                    );
                    if !show {
                        return view_answer(Err(Refusal::Failed(message)));
                    }
                    pattern_error = Some(message);
                    None
                }
            }
        }
        None => None,
    };
    blocking_view(move || {
        let store = api.runs.store();
        if show {
            let run = store.get_run(&id)?
                .ok_or_else(|| Refusal::Missing(format!("Run {id} not found.")))?;
            let raw = store.experiment_monitor_settings(&run.experiment_id)?;
            let (projection, monitor) = ::runs::monitor::monitor(&store, &run)?;

            let kept = if projection.snapshot().is_none() {
                ::runs::monitor::checkpoint(&store, &id)?
            } else { None };
            let snapshot = projection.snapshot().or(kept.as_deref());
            let configured = ::runs::view::stored_plan(&run.experiment_id, raw.as_ref())?;
            let plan = snapshot.and_then(|snapshot| snapshot.plan.as_deref()).unwrap_or(&configured);
            let pattern_hash = ::runs::view::stored_patterns(&run.experiment_id, raw.as_ref())?.hash();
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
            let text = ::runs::view::shown(
                &run, &monitor, projection.summary(), plan, folded, pattern_error.as_deref(),
            );
            return Ok(json!({"text": text}));
        }
        let source = ::runs::view::Source {
            file: body.file.as_deref(),
            patterns: body.pattern_file.as_deref(),
            config: None,
        };
        ::runs::view::check(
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
        let store = Store::open_at(api.runs.data_dir.clone())?;
        let Some(run) = store.get_run(&id)? else {
            return Ok(None);
        };
        ::runs::monitor::monitor(&store, &run).map(Some)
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
        let page =
            ::runs::monitor::series_page(&monitor, &name, query.after, query.limit.unwrap_or(2048));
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
    let body = ::runs::monitor::bounded(monitor);
    ([(axum::http::header::ETAG, etag)], Json(body)).into_response()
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
    let receiver = api.runs.engine.bus.subscribe();
    let rows = filter.rows(&api.runs)?;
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
            api.runs.commands.follow_log(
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
                        api.runs.run(run_id).and_then(|run| {
                            if !filter.matches(&run) || filter.wait && completed.contains(run_id) {
                                return Ok(None);
                            }
                            if filter.wait && filter.experiment.is_some() {
                                let rows = filter.rows(&api.runs)?;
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
                            filter.rows(&api.runs).and_then(|rows| {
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
