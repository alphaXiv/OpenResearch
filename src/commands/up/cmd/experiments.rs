use crate::store::StoreExt;
use std::collections::HashSet;
use std::time::Duration;

use axum::http::StatusCode;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::projects::Project;
use super::{Command, Cx, Method, ENGINE_BODY_LIMIT};
use crate::commands::up::{bad_request, blocking_api, double_option, refused, ApiError, ApiRun};
use crate::error::Result;
use crate::local;
use crate::local::model::LocalExperiment;
use crate::store::Store;

commands!(List, Get, Update, Delete, Archive, Diff, Commits, CommitDiff, Status, Estimate);

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(rename = "DiffPayload")]
pub(crate) struct DiffReply {
    pub(crate) diff: String,
    pub(crate) truncated: bool,
    pub(crate) bytes_read: usize,
    pub(crate) byte_limit: usize,
}

impl DiffReply {
    pub(crate) fn of(d: local::git::DiffPayload) -> Self {
        Self {
            diff: d.diff,
            truncated: d.truncated,
            bytes_read: d.bytes_read,
            byte_limit: local::git::MAX_DIFF_BYTES,
        }
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub(crate) struct ExperimentList {
    pub(crate) experiments: Vec<LocalExperiment>,
    pub(crate) project: Project,
}

pub(crate) struct List;

impl Command for List {
    const NAME: &'static str = "experiments.list";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/projects/{id}/experiments";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = ExperimentList;
    type Error = ApiError;

    async fn handle(_: Cx, id: String, (): ()) -> Result<ExperimentList, ApiError> {
        let store = Store::open()?;
        let project = local::resolve::resolve_project(&store, &id)?;
        let experiments = store.list_experiments_by_project(&project.id)?;
        Ok(ExperimentList {
            experiments,
            project: Project::of(&project),
        })
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub(crate) struct ExperimentReply {
    pub(crate) experiment: LocalExperiment,
}

pub(crate) struct Get;

impl Command for Get {
    const NAME: &'static str = "experiments.get";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/experiments/{id}";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = ExperimentReply;
    type Error = ApiError;

    async fn handle(_: Cx, id: String, (): ()) -> Result<ExperimentReply, ApiError> {
        blocking_api(move || {
            let store = Store::open()?;
            Ok(ExperimentReply {
                experiment: local::resolve::resolve_experiment(&store, &id)?,
            })
        })
        .await
    }
}

#[derive(Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ExperimentEdit {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) description: Option<String>,
    #[serde(
        default,
        deserialize_with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub(crate) parent: Option<Option<String>>,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UpdatedExperiment {
    pub(crate) experiment: LocalExperiment,
    pub(crate) previous_parent_id: Option<String>,
}

pub(crate) struct Update;

impl Command for Update {
    const NAME: &'static str = "experiments.update";
    const METHOD: Method = Method::Patch;
    const PATH: &'static str = "/api/experiments/{id}";
    type Cx = Cx;
    type Path = String;
    type Input = ExperimentEdit;
    type Output = UpdatedExperiment;
    type Error = ApiError;

    async fn handle(
        cx: Cx,
        id: String,
        req: ExperimentEdit,
    ) -> Result<UpdatedExperiment, ApiError> {
        if req.description.is_none() && req.parent.is_none() {
            return Err(bad_request("nothing to update: pass description or parent"));
        }
        let state = cx.app().clone();
        blocking_api(move || {
            let store = Store::open()?;
            let mut experiment = local::resolve::resolve_experiment(&store, &id)?;
            let _admission = state.admit_project(&experiment.project_id)?;
            let previous_parent = match &req.parent {
                Some(parent) => {
                    local::experiments::move_experiment(&store, &experiment.id, parent.as_deref())
                        .map_err(refused)?
                        .parent_experiment_id
                }
                None => None,
            };
            if let Some(description) = req.description {
                experiment.description = Some(description);
                store.update_local_experiment(&experiment)?;
            }
            Ok(UpdatedExperiment {
                experiment: local::resolve::resolve_experiment(&store, &experiment.id)?,
                previous_parent_id: previous_parent,
            })
        })
        .await
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DeletedExperiment {
    pub(crate) ok: bool,
    pub(crate) branch_commit: Option<String>,
    pub(crate) experiment: LocalExperiment,
    pub(crate) runs: usize,
}

pub(crate) struct Delete;

impl Command for Delete {
    const NAME: &'static str = "experiments.delete";
    const METHOD: Method = Method::Delete;
    const PATH: &'static str = "/api/experiments/{id}";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = DeletedExperiment;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, (): ()) -> Result<DeletedExperiment, ApiError> {
        let state = cx.app().clone();
        let chat = cx.chat().clone();
        let (response, chats) = blocking_api(move || {
            let store = Store::open()?;
            let experiment = local::resolve::resolve_experiment(&store, &id)?;
            let _admission = state.admit_project(&experiment.project_id)?;
            let mut chats = HashSet::new();
            for run in store.list_runs_by_experiment(&experiment.id)? {
                chats.extend(store.run_followers(&run.id)?);
            }
            let deleted =
                local::experiments::delete_experiment(&store, &experiment.id).map_err(refused)?;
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
            match Store::open().and_then(|store| store.get_chat_session(&id)) {
                Ok(session) => {
                    chat.emit_session(session).await;
                }
                Err(error) => eprintln!(
                    "orx up: could not refresh chat {id}'s sidebar card after deleting its runs: {error:#}"
                ),
            }
        }
        Ok(response)
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ArchiveRequest {
    pub(crate) direction: String,
    pub(crate) archived: bool,
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub(crate) struct ArchivedExperiments {
    pub(crate) ids: Vec<String>,
}

pub(crate) struct Archive;

impl Command for Archive {
    const NAME: &'static str = "experiments.archive";
    const METHOD: Method = Method::Patch;
    const PATH: &'static str = "/api/experiments/{id}/archive";
    type Cx = Cx;
    type Path = String;
    type Input = ArchiveRequest;
    type Output = ArchivedExperiments;
    type Error = ApiError;

    async fn handle(
        cx: Cx,
        id: String,
        request: ArchiveRequest,
    ) -> Result<ArchivedExperiments, ApiError> {
        let direction = match request.direction.as_str() {
            "ancestors" => local::experiments::ArchiveDirection::Ancestors,
            "descendants" => local::experiments::ArchiveDirection::Descendants,
            "only" => local::experiments::ArchiveDirection::Only,
            "region" => local::experiments::ArchiveDirection::Region,
            "taskRegion" => local::experiments::ArchiveDirection::TaskRegion,
            _ => {
                return Err(bad_request(
                    "direction must be ancestors, descendants, only, region, or taskRegion",
                ))
            }
        };
        let mut store = Store::open()?;
        let project_id = local::resolve::resolve_experiment(&store, &id)?.project_id;
        let _admission = cx.app().admit_project(&project_id)?;
        let ids = local::experiments::set_archived(&mut store, &id, direction, request.archived)?;
        Ok(ArchivedExperiments { ids })
    }
}

pub(crate) struct Diff;

impl Command for Diff {
    const NAME: &'static str = "experiments.diff";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/experiments/{id}/diff";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = DiffReply;
    type Error = ApiError;

    async fn handle(_: Cx, id: String, (): ()) -> Result<DiffReply, ApiError> {
        blocking_api(move || {
            let store = Store::open()?;
            let exp = local::resolve::resolve_experiment(&store, &id)?;
            let project = local::resolve::resolve_project(&store, &exp.project_id)?;
            let base = match &exp.parent_experiment_id {
                Some(parent_id) => {
                    local::resolve::resolve_experiment(&store, parent_id)?.branch_name
                }
                None => project.baseline_branch.clone(),
            };
            let repo = std::path::Path::new(&project.repo_path);
            Ok(DiffReply::of(local::git::diff_range(
                repo,
                &base,
                &exp.branch_name,
            )?))
        })
        .await
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ExperimentCommit {
    pub(crate) sha: String,
    pub(crate) subject: String,
    pub(crate) committed_at: i64,
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub(crate) struct ExperimentCommits {
    pub(crate) commits: Vec<ExperimentCommit>,
}

pub(crate) struct Commits;

impl Command for Commits {
    const NAME: &'static str = "experiments.commits";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/experiments/{id}/commits";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = ExperimentCommits;
    type Error = ApiError;

    async fn handle(_: Cx, id: String, (): ()) -> Result<ExperimentCommits, ApiError> {
        blocking_api(move || {
            let store = Store::open()?;
            let exp = local::resolve::resolve_experiment(&store, &id)?;
            let project = local::resolve::resolve_project(&store, &exp.project_id)?;
            let repo = std::path::Path::new(&project.repo_path);
            let commits = match &exp.parent_experiment_id {
                Some(pid) => {
                    let parent = local::resolve::resolve_experiment(&store, pid)?;
                    local::git::list_commits_between(
                        repo,
                        &parent.branch_name,
                        &exp.branch_name,
                        100,
                    )?
                }
                None if exp.branch_name != project.baseline_branch => {
                    local::git::list_commits_between(
                        repo,
                        &project.baseline_branch,
                        &exp.branch_name,
                        100,
                    )?
                }
                None => local::git::list_commits(repo, &exp.branch_name, 25)?,
            };
            Ok(ExperimentCommits {
                commits: commits
                    .into_iter()
                    .map(|c| ExperimentCommit {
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

pub(crate) struct CommitDiff;

impl Command for CommitDiff {
    const NAME: &'static str = "experiments.commitDiff";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/experiments/{id}/commits/{sha}/diff";
    type Cx = Cx;
    type Path = (String, String);
    type Input = ();
    type Output = DiffReply;
    type Error = ApiError;

    async fn handle(_: Cx, (id, sha): (String, String), (): ()) -> Result<DiffReply, ApiError> {
        if !sha.chars().all(|c| c.is_ascii_hexdigit()) || sha.len() < 7 || sha.len() > 64 {
            return Err(bad_request("invalid commit sha"));
        }
        blocking_api(move || {
            let store = Store::open()?;
            let exp = local::resolve::resolve_experiment(&store, &id)?;
            let project = local::resolve::resolve_project(&store, &exp.project_id)?;
            let repo = std::path::Path::new(&project.repo_path);
            let payload = local::git::commit_diff(repo, &sha)?;
            Ok(DiffReply::of(payload))
        })
        .await
    }
}

#[derive(Default, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "ExperimentStatusQuery")]
pub(crate) struct StatusQuery {
    #[serde(default)]
    pub(crate) scheduler: bool,
    pub(crate) run: Option<String>,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ExperimentStatus {
    pub(crate) experiment: LocalExperiment,
    pub(crate) parent_branch: Option<String>,
    pub(crate) project_run_command: Option<String>,
    pub(crate) runs: Vec<ApiRun>,
    pub(crate) selected: Option<String>,
    pub(crate) monitor: Value,
    pub(crate) monitor_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) scheduler: Option<Value>,
}

pub(crate) struct Status;

impl Command for Status {
    const NAME: &'static str = "experiments.status";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/experiments/{id}/status";
    type Cx = Cx;
    type Path = String;
    type Input = StatusQuery;
    type Output = ExperimentStatus;
    type Error = ApiError;

    async fn handle(_: Cx, id: String, query: StatusQuery) -> Result<ExperimentStatus, ApiError> {
        let api = crate::commands::up::api_v2::installed()?;
        let data_dir = api.data_dir.clone();
        let run = query.run;
        let mut status = blocking_api(move || {
            let store = Store::open_at(data_dir)?;
            let experiment = local::resolve::resolve_experiment(&store, &id)?;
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
            let selected = match &run {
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
                        crate::engine::monitor::offline(&store, run, crate::store::now_ms())?,
                        Some(format!("{cause:#}")),
                    ),
                },
                None => (Value::Null, None),
            };
            let mut runs = rows
                .iter()
                .map(|row| ApiRun::new(&store, row))
                .collect::<Result<Vec<_>>>()?;
            if let (Some(run), Some(row)) = (runs.first_mut(), rows.first()) {
                run.run = crate::plane::Run::from_store(&store, row)?;
            }
            Ok(ExperimentStatus {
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
        if query.scheduler {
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
    let Some(backend) = serde_json::from_value::<crate::jobs::BackendDescriptor>(backend.clone())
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
        crate::jobs::slurm::diagnostics(host, job_id),
    )
    .await
    {
        Ok(Ok(details)) => json!({ "details": details }),
        Ok(Err(error)) => json!({ "unknown": error.to_string() }),
        Err(_) => json!({"unknown": "query timed out"}),
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub(crate) struct EstimateReply {
    pub(crate) text: String,
}

pub(crate) struct Estimate;

impl Command for Estimate {
    const NAME: &'static str = "experiments.estimate";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/experiments/{id}/estimate";
    const BODY_LIMIT: Option<usize> = Some(ENGINE_BODY_LIMIT);
    type Cx = Cx;
    type Path = String;
    type Input = crate::ExpRunArgs;
    type Output = EstimateReply;
    type Error = ApiError;

    async fn handle(
        _: Cx,
        id: String,
        mut args: crate::ExpRunArgs,
    ) -> Result<EstimateReply, ApiError> {
        args.exp_id = id;
        blocking_api(move || {
            let text = crate::commands::exp_estimate::estimate(args).map_err(refused)?;
            Ok(EstimateReply { text })
        })
        .await
    }
}
