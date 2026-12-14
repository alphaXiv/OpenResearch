use crate::store::StoreExt;
use std::collections::{HashMap, HashSet};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Command, Cx, Method};
use crate::commands::up::{
    bad_request, delete_project_inner, double_option, push_project_for_sync, validate_project_icon,
    ApiError, DeleteProjectQuery,
};
use crate::error::{anyhow, Result};
use crate::local;
use crate::local::model::LocalProject;
use crate::store::Store;

commands!(List, Activity, Create, Scratch, Get, Update, Delete, Open);

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Project {
    #[serde(flatten)]
    pub(crate) project: LocalProject,
    pub(crate) artifacts_dir: String,
    pub(crate) files_dir: String,
    pub(crate) path: String,
    pub(crate) github_enabled: bool,
    pub(crate) scratch: bool,
    pub(crate) unnamed: bool,
    pub(crate) github_url: Option<String>,
}

impl Project {
    pub(crate) fn of(project: &LocalProject) -> Self {
        let dir = local::files::files_dir_display(project);
        Self {
            artifacts_dir: dir.clone(),
            files_dir: dir,
            path: project.repo_path.clone(),
            github_enabled: project.github_enabled(),
            scratch: project.is_scratch(),
            unnamed: project.is_unnamed_scratch(),
            github_url: project.github_url(),
            project: project.clone(),
        }
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub(crate) struct ProjectReply {
    pub(crate) project: Project,
}

impl ProjectReply {
    fn of(project: &LocalProject) -> Self {
        Self {
            project: Project::of(project),
        }
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub(crate) struct ProjectList {
    pub(crate) projects: Vec<Project>,
}

pub(crate) struct List;

impl Command for List {
    const NAME: &'static str = "projects.list";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/projects";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = ProjectList;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<ProjectList, ApiError> {
        let projects = Store::open()?.list_local_projects()?;
        Ok(ProjectList {
            projects: projects.iter().map(Project::of).collect(),
        })
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProjectActivity {
    project_id: String,
    active_agents: usize,
    total_agents: i64,
    running_experiments: i64,
    total_experiments: i64,
    last_message_at: Option<i64>,
    last_activity_at: i64,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct ProjectActivityList {
    activity: Vec<ProjectActivity>,
}

pub(crate) struct Activity;

impl Command for Activity {
    const NAME: &'static str = "projects.activity";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/projects/activity";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = ProjectActivityList;
    type Error = ApiError;

    async fn handle(cx: Cx, (): (), (): ()) -> Result<ProjectActivityList, ApiError> {
        let busy: HashSet<String> = cx.chat().busy_sessions().await.into_iter().collect();
        tokio::task::spawn_blocking(move || -> Result<ProjectActivityList> {
            let store = Store::open()?;
            let mut active_agents = HashMap::<String, usize>::new();
            for (session_id, project_id) in store.list_chat_session_project_ids()? {
                if busy.contains(&session_id)
                    && store
                        .get_chat_session(&session_id)?
                        .is_some_and(|session| session.side_parent_session_id.is_none())
                    && store.delegation(&session_id)?.parent.is_none()
                {
                    *active_agents.entry(project_id).or_default() += 1;
                }
            }
            let activity = store
                .list_project_activity_summaries()?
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

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NewProject {
    creation_mode: Option<crate::telemetry::ProjectCreationMode>,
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
    starter_agent: Option<local::starter::Agent>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CreatedProject {
    project: Project,
    github_publication_error: Option<String>,
}

pub(crate) struct Create;

impl Command for Create {
    const NAME: &'static str = "projects.create";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/projects";
    type Cx = Cx;
    type Path = ();
    type Input = NewProject;
    type Output = CreatedProject;
    type Error = ApiError;

    async fn handle(cx: Cx, (): (), req: NewProject) -> Result<CreatedProject, ApiError> {
        let state = cx.app();
        let create_admission = state.admit_project("__project_create__")?;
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
                crate::client::fetch_paper_pdf(id)
                    .await
                    .map_err(bad_request)?,
            ),
            _ => None,
        };
        let github_sync_enabled = req
            .github_sync_enabled
            .unwrap_or_else(crate::config::github_for_new_projects);
        let repo_size_kb = match clone_url.as_deref() {
            Some(url) => local::github::public_repo_size_kb(url).await,
            None => None,
        };
        let shallow_clone = local::github::should_shallow_clone(repo_size_kb);
        let run_command = req.run_command;
        let creation_guard = state.project_creation_lock.clone().lock_owned().await;
        let result = tokio::task::spawn_blocking(move || -> Result<_> {
            let _creation_guard = creation_guard;
            let store = Store::open()?;
            let project = local::projects::create_project(
                &store,
                &name,
                &path,
                local::projects::CreateProjectOptions {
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
        local::starter::warm(project.clone(), locale, req.starter_agent);
        let _project_admission = state.project_lifecycle.admit(&project.id)?;
        drop(create_admission);
        let (project, github_publication_error) = if github_sync_enabled {
            match push_project_for_sync(project.clone(), &state.chat, None).await {
                Ok((project, _)) => (project, None),
                Err(error) => {
                    let project = Store::open()?
                        .get_local_project(&project.id)?
                        .unwrap_or(project);
                    (project, Some(error.to_string()))
                }
            }
        } else {
            (project, None)
        };
        crate::telemetry::capture_project_created(true, req.creation_mode);
        Ok(CreatedProject {
            project: Project::of(&project),
            github_publication_error,
        })
    }
}

pub(crate) struct Scratch;

impl Command for Scratch {
    const NAME: &'static str = "projects.scratch";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/projects/scratch";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = ProjectReply;
    type Error = ApiError;

    async fn handle(cx: Cx, (): (), (): ()) -> Result<ProjectReply, ApiError> {
        let state = cx.app();
        let _admission = state.admit_project("__project_create__")?;
        let creation_guard = state.project_creation_lock.clone().lock_owned().await;
        let project = tokio::task::spawn_blocking(move || {
            let _creation_guard = creation_guard;
            local::projects::scratch_project(&Store::open()?)
        })
        .await
        .map_err(|error| anyhow!("project task failed: {error}"))??;
        Ok(ProjectReply::of(&project))
    }
}

pub(crate) struct Get;

impl Command for Get {
    const NAME: &'static str = "projects.get";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/projects/{id}";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = ProjectReply;
    type Error = ApiError;

    async fn handle(_: Cx, id: String, (): ()) -> Result<ProjectReply, ApiError> {
        let project = local::resolve::resolve_project(&Store::open()?, &id)?;
        Ok(ProjectReply::of(&project))
    }
}

#[derive(Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProjectEdit {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) name: Option<String>,
    #[serde(
        default,
        deserialize_with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub(crate) run_command: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(schema_with = "local::agent_profiles::nullable_project_icon_schema")]
    pub(crate) icon: Option<Option<Value>>,
}

pub(crate) struct Update;

impl Command for Update {
    const NAME: &'static str = "projects.update";
    const METHOD: Method = Method::Patch;
    const PATH: &'static str = "/api/projects/{id}";
    type Cx = Cx;
    type Path = String;
    type Input = ProjectEdit;
    type Output = ProjectReply;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, req: ProjectEdit) -> Result<ProjectReply, ApiError> {
        let store = Store::open()?;
        let id = local::resolve::resolve_project(&store, &id)?.id;
        let _admission = cx.app().admit_project(&id)?;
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
        store.edit_local_project(
            &id,
            name,
            run_command,
            req.icon.as_ref().map(Option::as_ref),
        )?;
        let project = local::resolve::resolve_project(&store, &id)?;
        Ok(ProjectReply::of(&project))
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DeletedProject {
    pub(crate) ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(extend("x-nullable" = true))]
    pub(crate) artifacts_error: Option<Option<String>>,
}

pub(crate) struct Delete;

impl Command for Delete {
    const NAME: &'static str = "projects.delete";
    const METHOD: Method = Method::Delete;
    const PATH: &'static str = "/api/projects/{id}";
    type Cx = Cx;
    type Path = String;
    type Input = DeleteProjectQuery;
    type Output = DeletedProject;
    type Error = ApiError;

    async fn handle(
        cx: Cx,
        id: String,
        query: DeleteProjectQuery,
    ) -> Result<DeletedProject, ApiError> {
        tokio::spawn(delete_project_inner(cx.app().clone(), id, query))
            .await
            .map_err(|error| ApiError::from(anyhow!("project deletion task failed: {error}")))?
    }
}

pub(crate) struct Open;

impl Command for Open {
    const NAME: &'static str = "projects.open";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/projects/{id}/open";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = ProjectReply;
    type Error = ApiError;

    async fn handle(_: Cx, id: String, (): ()) -> Result<ProjectReply, ApiError> {
        let store = Store::open()?;
        store.touch_local_project(&id)?;
        let project = local::resolve::resolve_project(&store, &id)?;
        Ok(ProjectReply::of(&project))
    }
}
