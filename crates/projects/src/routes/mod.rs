pub mod files;
pub mod git;
pub mod latex;
pub mod settings;
pub mod skills;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use api::{
    bad_request, blocking_api, not_found, Admit, Agent, ApiError, Command, Empty, ErrorBody,
    ErrorDetail, FileChangedCode, Host, Method, ProjectIdPath, StatusCode,
};
use base64::Engine as _;
use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest as _, Sha256};
use store::{LocalProject, Store};
use system::error::{anyhow, Result};

use crate::db::ProjectsDb;
use crate::git::Repo;
use crate::paper::overleaf::LinkedProject;
use files::{api_rel_path, touches_git_dir, validated_project_file_path};
use git::push_project_for_sync;

pub type WhileIdle = Box<
    dyn for<'a> Fn(
            &'a [String],
            Box<dyn FnOnce() -> Result<()> + Send + 'a>,
        ) -> BoxFuture<'a, Result<()>>
        + Send
        + Sync,
>;

pub struct Wiring {
    pub busy_sessions: Box<dyn Fn() -> BoxFuture<'static, Vec<String>> + Send + Sync>,
    pub while_idle: WhileIdle,
    pub warm_starter: Box<dyn Fn(LocalProject, String, Option<agents::StarterAgent>) + Send + Sync>,
    pub pick_folder: fn() -> Result<Option<PathBuf>>,
    pub lit_sources: fn(Vec<String>) -> Result<Vec<String>>,
    pub live_events: crate::paper::Events,
    pub owners: store::Owners,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectView {
    #[serde(flatten)]
    pub project: store::LocalProject,
    artifacts_dir: String,
    files_dir: String,
    path: String,
    github_enabled: bool,
    scratch: bool,
    unnamed: bool,
    github_url: Option<String>,
}

impl ProjectView {
    pub fn of(project: store::LocalProject) -> Self {
        let dir = crate::artifacts::display_dir(&project);
        Self {
            artifacts_dir: dir.clone(),
            files_dir: dir,
            path: project.repo_path.clone(),
            github_enabled: project.github_enabled(),
            scratch: project.is_scratch(),
            unnamed: project.is_unnamed_scratch(),
            github_url: project.github_url(),
            project,
        }
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DiffView {
    diff: String,
    truncated: bool,
    bytes_read: usize,
    byte_limit: usize,
}

pub fn diff_view(d: crate::git::DiffPayload) -> DiffView {
    DiffView {
        diff: d.diff,
        truncated: d.truncated,
        bytes_read: d.bytes_read,
        byte_limit: crate::git::MAX_DIFF_BYTES,
    }
}

pub type Locks = Arc<tokio::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>;

#[derive(Clone)]
pub struct Cx {
    pub host: Arc<dyn Host>,
    pub catalog: Arc<agents::catalog::Catalog>,
    pub wiring: Arc<Wiring>,
    pub creation: Arc<tokio::sync::Mutex<()>>,
    pub publications: Locks,
}

impl Cx {
    async fn publication_lock(&self, project_id: &str) -> tokio::sync::OwnedMutexGuard<()> {
        let lock = {
            let mut locks = self.publications.lock().await;
            locks
                .entry(project_id.to_string())
                .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
                .clone()
        };
        lock.lock_owned().await
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Done {
    pub ok: bool,
}

pub struct ListProjects;

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
pub struct ProjectList {
    pub projects: Vec<ProjectView>,
}

impl Command for ListProjects {
    const NAME: &'static str = "projects.list";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/projects";
    const AGENT: Agent = Agent::CLI;
    type Path = ();
    type Input = ();
    type Output = ProjectList;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(_: Cx, (): (), (): ()) -> std::result::Result<ProjectList, ApiError> {
        let projects = ProjectsDb(&Store::open()?)
            .list_local_projects()?
            .into_iter()
            .map(ProjectView::of)
            .collect();
        Ok(ProjectList { projects })
    }
}

pub struct ListProjectActivity;

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectActivity {
    project_id: String,
    active_agents: usize,
    total_agents: i64,
    running_experiments: i64,
    total_experiments: i64,
    last_message_at: Option<i64>,
    last_activity_at: i64,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct ProjectActivityList {
    activity: Vec<ProjectActivity>,
}

impl Command for ListProjectActivity {
    const NAME: &'static str = "projects.activity";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/projects/activity";
    type Path = ();
    type Input = ();
    type Output = ProjectActivityList;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(cx: Cx, (): (), (): ()) -> std::result::Result<ProjectActivityList, ApiError> {
        let busy: HashSet<String> = (cx.wiring.busy_sessions)().await.into_iter().collect();
        let owners = cx.wiring.owners;
        tokio::task::spawn_blocking(move || -> Result<ProjectActivityList> {
            let store = Store::open()?;
            let chats = owners.chats;
            let mut active_agents = HashMap::<String, usize>::new();
            for (session_id, project_id) in chats.list_chat_session_project_ids(&store)? {
                if busy.contains(&session_id)
                    && chats
                        .get_chat_session(&store, &session_id)?
                        .is_some_and(|session| session.side_parent_session_id.is_none())
                    && chats.delegation(&store, &session_id)?.parent.is_none()
                {
                    *active_agents.entry(project_id).or_default() += 1;
                }
            }
            let activity = ProjectsDb(&store)
                .list_project_activity_summaries(owners)?
                .into_iter()
                .map(|summary| ProjectActivity {
                    active_agents: active_agents.get(&summary.project_id).copied().unwrap_or(0),
                    project_id: summary.project_id,
                    total_agents: summary.total_agents,
                    running_experiments: summary.running_experiments,
                    total_experiments: summary.total_experiments,
                    last_message_at: summary.last_message_at,
                    last_activity_at: summary.last_activity_at,
                })
                .collect();
            Ok(ProjectActivityList { activity })
        })
        .await
        .map_err(|error| ApiError::from(anyhow!("project activity task failed: {error}")))?
        .map_err(ApiError::from)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct ProjectPathStatusQ {
    path: Option<String>,
}

pub struct InstallGit;

impl Command for InstallGit {
    const NAME: &'static str = "git.install";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/git/install";
    type Path = ();
    type Input = ();
    type Output = Empty;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(_: Cx, (): (), (): ()) -> std::result::Result<Empty, ApiError> {
        tokio::spawn(crate::paper::portable_git::install())
            .await
            .map_err(|error| ApiError::from(anyhow!("Git install task failed: {error}")))?
            .map_err(|error| {
                eprintln!("orx up: Git install failed: {error:#}");
                ApiError(StatusCode::INTERNAL_SERVER_ERROR, format!("{error:#}"))
            })?;
        Ok(Empty {})
    }
}

pub struct ProjectPathStatus;

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PathStatus {
    git_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    git_installable: Option<bool>,
    resolved_path: Option<String>,
    exists: Option<bool>,
    directory: Option<bool>,
    empty: Option<bool>,
    initialized: Option<bool>,
    git_state: Option<crate::git::RepositoryState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    github_owner: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    github_repo: Option<Option<String>>,
}

impl Command for ProjectPathStatus {
    const NAME: &'static str = "projectPath.status";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/project-path/status";
    type Path = ();
    type Input = ProjectPathStatusQ;
    type Output = PathStatus;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        _: Cx,
        (): (),
        q: ProjectPathStatusQ,
    ) -> std::result::Result<PathStatus, ApiError> {
        tokio::task::spawn_blocking(move || -> Result<PathStatus> {
            let git_version = crate::git::version();
            let Some(path) = q.path.filter(|path| !path.trim().is_empty()) else {
                return Ok(PathStatus {
                    git_installable: Some(cfg!(windows) && git_version.is_none()),
                    git_version,
                    resolved_path: None,
                    exists: None,
                    directory: None,
                    empty: None,
                    initialized: None,
                    git_state: None,
                    github_owner: None,
                    github_repo: None,
                });
            };
            let resolved = system::paths::expand_path(&path)?;
            let exists = resolved.exists();
            let directory = resolved.is_dir();
            let empty = if directory {
                Some(std::fs::read_dir(&resolved)?.next().is_none())
            } else {
                None
            };
            let git_state = (git_version.is_some() && directory)
                .then(|| crate::git::repository_state(&resolved));
            let initialized = git_state.is_some_and(crate::git::RepositoryState::is_initialized);
            let (github_owner, github_repo) = initialized
                .then(|| crate::git::github_publication(&resolved))
                .flatten()
                .unzip();
            Ok(PathStatus {
                git_version,
                git_installable: None,
                resolved_path: Some(resolved.to_string_lossy().into_owned()),
                exists: Some(exists),
                directory: Some(directory),
                empty,
                initialized: Some(initialized),
                git_state,
                github_owner: Some(github_owner),
                github_repo: Some(github_repo),
            })
        })
        .await
        .map_err(|error| ApiError::from(anyhow!("project path task failed: {error}")))?
        .map_err(bad_request)
    }
}

pub struct PickProjectFolder;

#[derive(Serialize, schemars::JsonSchema)]
pub struct PickedFolder {
    path: Option<String>,
}

impl Command for PickProjectFolder {
    const NAME: &'static str = "projectPath.pick";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/project-path/pick";
    type Path = ();
    type Input = ();
    type Output = PickedFolder;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(cx: Cx, (): (), (): ()) -> std::result::Result<PickedFolder, ApiError> {
        let path = tokio::task::spawn_blocking(cx.wiring.pick_folder)
            .await
            .map_err(|error| ApiError::from(anyhow!("folder picker task failed: {error}")))?
            .map_err(bad_request)?;
        Ok(PickedFolder {
            path: path.map(|path| path.to_string_lossy().into_owned()),
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateProjectReq {
    creation_mode: Option<account::telemetry::ProjectCreationMode>,
    name: String,
    path: String,
    run_command: Option<String>,
    paper_id: Option<String>,
    clone_url: Option<String>,
    #[serde(default)]
    create_folder: bool,
    #[serde(default)]
    require_new_folder: bool,
    #[serde(default)]
    initialize_git: bool,
    github_sync_enabled: Option<bool>,
    locale: Option<String>,
    starter_agent: Option<agents::StarterAgent>,
}

pub struct CreateProject;

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreatedProject {
    project: ProjectView,
    github_publication_error: Option<String>,
}

impl Command for CreateProject {
    const NAME: &'static str = "projects.create";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/projects";
    type Path = ();
    type Input = CreateProjectReq;
    type Output = CreatedProject;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        (): (),
        req: CreateProjectReq,
    ) -> std::result::Result<CreatedProject, ApiError> {
        let state = cx;
        let create_admission = state.host.admit(Admit::Project("__project_create__"))?;
        let name = req.name.trim().to_string();
        if name.is_empty() {
            return Err(bad_request("name is required"));
        }
        let locale = req.locale.unwrap_or_else(|| "en".to_string());
        let path = req.path;
        let create_folder = req.create_folder;
        let require_new_folder = req.require_new_folder;
        let initialize_git = req.initialize_git;
        let clone_url = req.clone_url.filter(|url| !url.trim().is_empty());
        let paper_id = req
            .paper_id
            .map(|paper_id| paper_id.trim().to_string())
            .filter(|paper_id| !paper_id.is_empty());
        let paper_pdf = match (paper_id.as_deref(), clone_url.as_deref()) {
            (Some(id), None) => Some(
                account::papers::fetch_paper_pdf(id)
                    .await
                    .map_err(bad_request)?,
            ),
            _ => None,
        };
        let github_sync_enabled = match req.github_sync_enabled {
            Some(enabled) => enabled,
            None => system::settings::read()?
                .github_for_new_projects
                .unwrap_or(false),
        };
        let repo_size_kb = match clone_url.as_deref() {
            Some(url) => crate::github::public_repo_size_kb(url).await,
            None => None,
        };
        let shallow_clone = crate::github::should_shallow_clone(repo_size_kb);
        let run_command = req.run_command;
        let creation_guard = state.creation.clone().lock_owned().await;
        let result = tokio::task::spawn_blocking(move || -> Result<_> {
            let _creation_guard = creation_guard;
            let store = Store::open()?;
            let project = crate::create(
                &store,
                &name,
                &path,
                crate::CreateOptions {
                    create_folder,
                    require_new_folder,
                    initialize_git,
                    clone_url,
                    shallow_clone,
                    run_command,
                    paper_id,
                    paper_pdf,
                },
            )?;
            Ok((project, create_admission))
        })
        .await
        .map_err(|e| anyhow!("project task failed: {e}"))?;
        let (project, create_admission) = result.map_err(bad_request)?;
        (state.wiring.warm_starter)(project.clone(), locale, req.starter_agent);
        let _project_admission = state.host.admit(Admit::Hold(&project.id))?;
        drop(create_admission);
        let (project, github_publication_error) = if github_sync_enabled {
            match push_project_for_sync(project.clone(), &state.wiring, None).await {
                Ok((project, _)) => (project, None),
                Err(error) => {
                    let project =
                        crate::get_local_project(&Store::open()?, &project.id)?.unwrap_or(project);
                    (project, Some(error.to_string()))
                }
            }
        } else {
            (project, None)
        };
        account::telemetry::capture(account::telemetry::Event::ProjectCreated {
            local: true,
            mode: req.creation_mode,
        });
        Ok(CreatedProject {
            project: ProjectView::of(project),
            github_publication_error,
        })
    }
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
pub struct ProjectOutput {
    pub project: ProjectView,
}

pub struct GetProject;

impl Command for GetProject {
    const NAME: &'static str = "projects.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/projects/{id}";
    const AGENT: Agent = Agent::CLI;
    type Path = ProjectIdPath;
    type Input = ();
    type Output = ProjectOutput;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        _: Cx,
        ProjectIdPath { id }: ProjectIdPath,
        (): (),
    ) -> std::result::Result<ProjectOutput, ApiError> {
        let project = crate::get(&Store::open()?, &id)?;
        Ok(ProjectOutput {
            project: ProjectView::of(project),
        })
    }
}

pub struct CreateScratchProject;

impl Command for CreateScratchProject {
    const NAME: &'static str = "projects.createScratch";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/projects/scratch";
    type Path = ();
    type Input = ();
    type Output = ProjectOutput;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(cx: Cx, (): (), (): ()) -> std::result::Result<ProjectOutput, ApiError> {
        let state = cx;
        let _admission = state.host.admit(Admit::Project("__project_create__"))?;
        let creation_guard = state.creation.clone().lock_owned().await;
        let owners = state.wiring.owners;
        let project = tokio::task::spawn_blocking(move || {
            let _creation_guard = creation_guard;
            crate::scratch(&Store::open()?, owners)
        })
        .await
        .map_err(|error| anyhow!("project task failed: {error}"))??;
        Ok(ProjectOutput {
            project: ProjectView::of(project),
        })
    }
}

pub struct OpenProject;

impl Command for OpenProject {
    const NAME: &'static str = "projects.open";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/projects/{id}/open";
    type Path = ProjectIdPath;
    type Input = ();
    type Output = ProjectOutput;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        _: Cx,
        ProjectIdPath { id }: ProjectIdPath,
        (): (),
    ) -> std::result::Result<ProjectOutput, ApiError> {
        let store = Store::open()?;
        ProjectsDb(&store).touch_local_project(&id)?;
        let project = crate::get(&store, &id)?;
        Ok(ProjectOutput {
            project: ProjectView::of(project),
        })
    }
}

pub fn double_option<'de, T, D>(d: D) -> std::result::Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProjectReq {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(
        default,
        deserialize_with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Option<String>")]
    pub run_command: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Option<Value>")]
    pub icon: Option<Option<Value>>,
}

pub fn validate_project_icon(icon: &Value) -> std::result::Result<(), ApiError> {
    let Some(file) = icon.get("file") else {
        return agents::profiles::validate_icon(icon).map_err(bad_request);
    };
    let path = file
        .as_str()
        .ok_or_else(|| bad_request("Choose an image in the project"))?;
    let (_, rel_path) = validated_project_file_path(path)?;
    let image = rel_path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ["png", "jpg", "jpeg", "gif", "webp", "svg", "ico"]
                .contains(&ext.to_ascii_lowercase().as_str())
        });
    let fields = icon.as_object().map_or(0, serde_json::Map::len);
    if !image || fields != 1 + usize::from(icon.get("color").is_some()) {
        return Err(bad_request(
            "Choose a PNG, JPEG, GIF, WebP, SVG or ICO image in the project",
        ));
    }
    Ok(())
}

pub struct UpdateProject;

impl Command for UpdateProject {
    const NAME: &'static str = "projects.update";
    const METHOD: Option<Method> = Some(Method::PATCH);
    const PATH: &'static str = "/api/projects/{id}";
    const AGENT: Agent = Agent::CLI;
    type Path = ProjectIdPath;
    type Input = UpdateProjectReq;
    type Output = ProjectOutput;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        ProjectIdPath { id }: ProjectIdPath,
        req: UpdateProjectReq,
    ) -> std::result::Result<ProjectOutput, ApiError> {
        let store = Store::open()?;
        let id = crate::get(&store, &id)?.id;
        let _admission = cx.host.admit(Admit::Project(&id))?;
        if req.name.is_none() && req.run_command.is_none() && req.icon.is_none() {
            return Err(bad_request(
                "nothing to update: pass name, runCommand or icon",
            ));
        }
        if let Some(Some(icon)) = &req.icon {
            validate_project_icon(icon)?;
        }
        let name = req.name.as_deref().map(str::trim);
        if name.is_some_and(str::is_empty) {
            return Err(bad_request("name cannot be empty"));
        }
        let run_command = req
            .run_command
            .as_ref()
            .map(|cmd| cmd.as_deref().filter(|c| !c.trim().is_empty()));
        ProjectsDb(&store).edit_local_project(
            &id,
            name,
            run_command,
            req.icon.as_ref().map(Option::as_ref),
        )?;
        let project = crate::get(&store, &id)?;
        Ok(ProjectOutput {
            project: ProjectView::of(project),
        })
    }
}
