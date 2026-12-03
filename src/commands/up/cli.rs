use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::{anyhow, Result};
use crate::store::Store;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Caller {
    pub cwd: PathBuf,
    pub chat_session_id: Option<String>,
    pub in_local_session: bool,
}

impl Caller {
    fn here() -> Result<Self> {
        Ok(Self {
            cwd: std::env::current_dir()
                .map_err(|error| anyhow!("Could not read the current folder: {error}"))?,
            chat_session_id: crate::local::chat::launching_chat_session(),
            in_local_session: crate::local::chat::in_local_session(),
        })
    }

    pub(crate) fn path(&self, path: &str) -> Result<PathBuf> {
        let trimmed = path.trim();
        if !trimmed.is_empty() && !trimmed.starts_with('~') && Path::new(trimmed).is_relative() {
            return Ok(self.cwd.join(trimmed));
        }
        crate::local::projects::expand_path(trimmed)
    }
}

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Reply {
    pub out: String,
    pub err: String,
    #[serde(default)]
    pub data: Value,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Ask {
    caller: Caller,
    command: Command,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub(crate) enum ComputeSettings {
    Status,
    Show {
        backend: String,
    },
    Default {
        backend: Option<String>,
        flavor: Option<String>,
        machine: bool,
    },
    Configure {
        backend: String,
        body: Value,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "command", content = "args", rename_all = "camelCase")]
pub(crate) enum Command {
    Projects {
        json: bool,
    },
    ProjectView {
        project_id: Option<String>,
        all: bool,
    },
    ProjectEdit {
        project_id: Option<String>,
        name: Option<String>,
        run_command: Option<String>,
    },
    ProjectShare {
        project_id: Option<String>,
        out: Option<String>,
        publish: bool,
        chats: Vec<String>,
        no_chats: bool,
        no_logs: bool,
        no_artifacts: bool,
    },
    ProjectUnpublish {
        project_id: Option<String>,
    },
    ProjectImport {
        file: String,
        path: Option<String>,
    },
    ProjectCreate {
        name: String,
        path: Option<String>,
    },
    Runs {
        project_id: Option<String>,
        experiment: Option<String>,
    },
    Logs {
        run_id: String,
    },
    Metrics {
        run_ids: Vec<String>,
        metrics: Vec<String>,
        points: usize,
        json: bool,
    },
    Tensorboard {
        run_id: String,
    },
    CreateExperiment {
        project_id: Option<String>,
        title: String,
        description: Option<String>,
        parent: Option<String>,
        baseline: bool,
        run_command: Option<String>,
    },
    ExpArchive {
        exp_id: String,
        direction: crate::local::experiments::ArchiveDirection,
        archived: bool,
    },
    ExpDelete {
        exp_id: String,
    },
    ExpMove {
        exp_id: String,
        parent: Option<String>,
    },
    ExpStatus {
        exp_id: String,
        scheduler: bool,
        run: Option<String>,
        json: bool,
    },
    ExpDesc {
        exp_id: String,
        set: Option<String>,
    },
    ExpWake {
        exp_id: String,
    },
    ExpEstimate(Box<crate::ExpRunArgs>),
    ExpViewGet {
        exp_id: String,
        json: bool,
    },
    ShownRun,
    ChatModel,
    LitSources,
    ComputeSettings(ComputeSettings),
    ActiveRuns,
    AntigravityInvocation {
        payload: Value,
        execution_id: Option<String>,
    },
}

impl Command {
    async fn answer(self, store: &mut Store, caller: &Caller, reply: &mut Reply) -> Result<()> {
        use crate::commands::{
            create_experiment, exp, exp_estimate, feedback, logs, mcp, metrics, project, projects,
            runs, tensorboard,
        };
        match self {
            Command::Projects { json } => projects::answer(store, json, reply),
            Command::ProjectView { project_id, all } => {
                project::view(store, caller, project_id.as_deref(), all, reply)
            }
            Command::ProjectEdit {
                project_id,
                name,
                run_command,
            } => project::edit(
                store,
                caller,
                project_id.as_deref(),
                name.as_deref(),
                run_command.as_deref(),
                reply,
            ),
            Command::ProjectShare {
                project_id,
                out,
                publish,
                chats,
                no_chats,
                no_logs,
                no_artifacts,
            } => {
                let options = crate::local::share::ShareOptions {
                    chats: if no_chats {
                        crate::local::share::ChatSelection::None
                    } else if chats.is_empty() {
                        crate::local::share::ChatSelection::All
                    } else {
                        crate::local::share::ChatSelection::Only(chats)
                    },
                    logs: !no_logs,
                    artifacts: !no_artifacts,
                };
                project::share(
                    store,
                    caller,
                    project_id.as_deref(),
                    out.as_deref(),
                    publish,
                    &options,
                    reply,
                )
                .await
            }
            Command::ProjectUnpublish { project_id } => {
                project::unpublish(store, caller, project_id.as_deref(), reply).await
            }
            Command::ProjectImport { file, path } => {
                project::import(store, caller, &file, path.as_deref(), reply).await
            }
            Command::ProjectCreate { name, path } => {
                project::propose(store, caller, &name, path.as_deref(), reply)
            }
            Command::Runs {
                project_id,
                experiment,
            } => runs::answer(
                store,
                caller,
                project_id.as_deref(),
                experiment.as_deref(),
                reply,
            ),
            Command::Logs { run_id } => logs::answer(store, caller, &run_id, reply).await,
            Command::Metrics {
                run_ids,
                metrics,
                points,
                json,
            } => metrics::answer(store, &run_ids, &metrics, points, json, reply).await,
            Command::Tensorboard { run_id } => tensorboard::answer(store, &run_id, reply),
            Command::CreateExperiment {
                project_id,
                title,
                description,
                parent,
                baseline,
                run_command,
            } => create_experiment::answer(
                store,
                caller,
                project_id.as_deref(),
                crate::plane::CreateExperimentSpec {
                    title,
                    parent,
                    baseline,
                    description,
                    run_command,
                },
                reply,
            ),
            Command::ExpArchive {
                exp_id,
                direction,
                archived,
            } => exp::archive(store, &exp_id, direction, archived, reply),
            Command::ExpDelete { exp_id } => exp::delete(store, &exp_id, reply),
            Command::ExpMove { exp_id, parent } => {
                exp::reparent(store, &exp_id, parent.as_deref(), reply)
            }
            Command::ExpStatus {
                exp_id,
                scheduler,
                run,
                json,
            } => exp::status(store, &exp_id, scheduler, run.as_deref(), json, reply).await,
            Command::ExpDesc { exp_id, set } => exp::desc(store, &exp_id, set, reply),
            Command::ExpWake { exp_id } => exp::wake(store, caller, &exp_id, reply),
            Command::ExpEstimate(args) => exp_estimate::answer(store, *args, reply).await,
            Command::ExpViewGet { exp_id, json } => exp::view_get(store, &exp_id, json, reply),
            Command::ShownRun => exp::shown_run(store, caller, reply),
            Command::ChatModel => feedback::chat_model(store, caller, reply),
            Command::LitSources => crate::local::caller_lit_sources(store, caller, reply),
            Command::ComputeSettings(settings) => {
                use super::compute_settings as compute;
                reply.data = match settings {
                    ComputeSettings::Status => compute::status(caller).await?,
                    ComputeSettings::Show { backend } => compute::show(&backend).await?,
                    ComputeSettings::Default {
                        backend,
                        flavor,
                        machine,
                    } => compute::default(caller, backend, flavor, machine).await?,
                    ComputeSettings::Configure { backend, body } => {
                        compute::configure(&backend, body).await?
                    }
                };
                Ok(())
            }
            Command::ActiveRuns => crate::jobs::ssh::service::active_runs(store, reply),
            Command::AntigravityInvocation {
                payload,
                execution_id,
            } => mcp::record_post_invocation(store, &payload, execution_id.as_deref()),
        }
    }
}

pub(super) async fn serve(
    State(api): State<Arc<super::api_v2::Api>>,
    Json(ask): Json<Ask>,
) -> Response {
    let data_dir = api.data_dir().to_path_buf();
    let runtime = tokio::runtime::Handle::current();
    let answered = tokio::task::spawn_blocking(move || {
        let mut reply = Reply::default();
        let outcome = Store::open_at(data_dir).and_then(|mut store| {
            runtime.block_on(ask.command.answer(&mut store, &ask.caller, &mut reply))
        });
        (reply, outcome)
    })
    .await;
    match answered {
        Ok((reply, Ok(()))) => Json(reply).into_response(),
        Ok((reply, Err(error))) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": format!("{error:#}"), "out": reply.out, "err": reply.err})),
        )
            .into_response(),
        Err(error) => {
            eprintln!("orx up: a CLI command stopped: {error}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": format!("OpenResearch stopped while answering this command: {error}")})),
            )
                .into_response()
        }
    }
}

pub(crate) async fn ask(command: Command) -> Result<Value> {
    let reply = crate::plane::local_plane::ApiClient::discover()
        .await?
        .ask(&Ask {
            caller: Caller::here()?,
            command,
        })
        .await?;
    Ok(reply)
}

pub(crate) fn print(out: &str, err: &str) {
    use std::io::Write as _;
    if !out.is_empty() {
        print!("{out}");
        if let Err(error) = std::io::stdout().flush() {
            if error.kind() == std::io::ErrorKind::BrokenPipe {
                crate::output::stdout_closed();
            }
        }
    }
    if !err.is_empty() {
        eprint!("{err}");
    }
}

pub(crate) const VERSION_HEADER: &str = "x-orx-version";

pub(crate) fn version_mismatch(cli: &str, server: &str) -> Option<String> {
    if cli == server || server.is_empty() {
        return None;
    }
    let older = match (semver::Version::parse(cli), semver::Version::parse(server)) {
        (Ok(cli), Ok(server)) if cli < server => "this orx: run `orx update`",
        (Ok(_), Ok(_)) => "the OpenResearch app, or restart `orx up` from this orx",
        _ => "whichever is older: `orx update` for this orx, or the OpenResearch app",
    };
    Some(format!(
        "This orx is {cli} but OpenResearch is running {server}, and they must match. Update {older}, then try again."
    ))
}
