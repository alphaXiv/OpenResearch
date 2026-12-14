use crate::store::StoreExt;
use axum::http::StatusCode;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::projects::Project;
use super::{Command, Cx, Method};
use crate::client::ResolvedPaper;
use orx_system::ids::lit_sources;
use crate::commands::up::project_settings::{
    compute_default, k8s_namespace, nonempty, slurm_defaults,
};
use crate::commands::up::{
    bad_request, not_found, project_publication_lock, push_project, push_project_for_sync,
    selected_chat_model, stored_agent_selection, ApiError, Operation, StoredAgentSelectionReq,
};
use crate::error::{anyhow, Result};
use crate::local;
use crate::local::agent_profiles::present;
use crate::local::starter::StarterPrompt;
use crate::store::{ComputeDefault, ProjectSettings, SlurmDefaults, Store};
use crate::workspace_state::WorkspaceState;
pub(crate) use orx_projects::commands::git::*;

commands!(
    Status,
    Init,
    EnableGithub,
    DisableGithub,
    PushGithub,
    PublishedLink,
    SharedProject,
    GetOperation,
    GithubAccount,
    GithubOrganizations,
    GithubRepoPreview,
    GithubRepoAccess,
    PathStatus,
    PickFolder,
    InstallGit,
    SearchPapers,
    ResolvePaper,
    GetSettings,
    UpdateSettings,
    GetWorkspace,
    SaveWorkspace,
    StarterPrompts,
    PrewarmStarterPrompts,
);

pub(crate) struct Init;

impl Command for Init {
    const NAME: &'static str = "git.init";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/projects/{id}/git/init";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = GitStatus;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, (): ()) -> Result<GitStatus, ApiError> {
        let state = cx.app();
        let _admission = state.admit_project(&id)?;
        let _lock = project_publication_lock(state, &id).await;
        let _creation_guard = state.project_creation_lock.lock().await;
        let github_status = local::github::status().await;
        tokio::task::spawn_blocking(move || {
            let store = Store::open()?;
            let mut project = local::resolve::resolve_project(&store, &id)?;
            let path = std::path::Path::new(&project.repo_path);
            local::git::initialize_repository(path)?;
            local::git::validate_project_repository(path)?;
            project.baseline_branch = local::git::require_current_branch(path)?;
            store.set_project_baseline_branch(&project.id, &project.baseline_branch)?;
            Ok(GitStatus::of(&project, github_status))
        })
        .await
        .map_err(|error| ApiError::from(anyhow!("git task failed: {error}")))?
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EnableGithubRequest {
    pub(crate) organization: Option<String>,
}

pub(crate) struct EnableGithub;

impl Command for EnableGithub {
    const NAME: &'static str = "github.enable";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/projects/{id}/github";
    type Cx = Cx;
    type Path = String;
    type Input = EnableGithubRequest;
    type Output = GithubReply;
    type Error = ApiError;

    async fn handle(
        cx: Cx,
        id: String,
        req: EnableGithubRequest,
    ) -> Result<GithubReply, ApiError> {
        let state = cx.app();
        let _admission = state.admit_project(&id)?;
        let _lock = project_publication_lock(state, &id).await;
        let store = Store::open()?;
        let project = local::resolve::resolve_project(&store, &id)?;
        let organization = req
            .organization
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let (project, github_status) = push_project_for_sync(project, &state.chat, organization)
            .await
            .map_err(bad_request)?;
        let git = GitStatus::of(&project, github_status);
        Ok(GithubReply {
            project: Project::of(&project),
            git,
        })
    }
}

pub(crate) struct DisableGithub;

impl Command for DisableGithub {
    const NAME: &'static str = "github.disable";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/projects/{id}/github/disable";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = GithubReply;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, (): ()) -> Result<GithubReply, ApiError> {
        let state = cx.app();
        let _admission = state.admit_project(&id)?;
        let _lock = project_publication_lock(state, &id).await;
        let store = Store::open()?;
        let mut project = local::resolve::resolve_project(&store, &id)?;
        store.set_project_github_sync(&project.id, false)?;
        project.github_sync_enabled = false;
        let github_status = local::github::status().await;
        Ok(GithubReply {
            project: Project::of(&project),
            git: GitStatus::of(&project, github_status),
        })
    }
}

pub(crate) struct PushGithub;

impl Command for PushGithub {
    const NAME: &'static str = "github.push";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/projects/{id}/github/push";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = GithubReply;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, (): ()) -> Result<GithubReply, ApiError> {
        let state = cx.app();
        let _admission = state.admit_project(&id)?;
        let _lock = project_publication_lock(state, &id).await;
        let project = local::resolve::resolve_project(&Store::open()?, &id)?;
        let project_for_push = project.clone();
        let github_status = local::github::status().await;
        let git = tokio::task::spawn_blocking(move || -> Result<GitStatus> {
            push_project(&project_for_push)?;
            Ok(GitStatus::of(&project_for_push, github_status))
        })
        .await
        .map_err(|error| ApiError::from(anyhow!("git task failed: {error}")))?
        .map_err(bad_request)?;
        Ok(GithubReply {
            project: Project::of(&project),
            git,
        })
    }
}

pub(crate) struct GetOperation;

impl Command for GetOperation {
    const NAME: &'static str = "operations.get";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/operations/{id}";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = Operation;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, (): ()) -> Result<Operation, ApiError> {
        let operation = cx.app().operations.lock().unwrap().get(&id).cloned();
        operation.ok_or_else(|| {
            ApiError(
                StatusCode::NOT_FOUND,
                "This is no longer running; OpenResearch may have restarted. Try again.".into(),
            )
        })
    }
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct PickedFolder {
    pub(crate) path: Option<String>,
}

pub(crate) struct PickFolder;

impl Command for PickFolder {
    const NAME: &'static str = "projectPath.pick";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/project-path/pick";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = PickedFolder;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<PickedFolder, ApiError> {
        let path = tokio::task::spawn_blocking(crate::folder_picker::pick_folder)
            .await
            .map_err(|error| ApiError::from(anyhow!("folder picker task failed: {error}")))?
            .map_err(bad_request)?;
        Ok(PickedFolder {
            path: path.map(|path| path.to_string_lossy().into_owned()),
        })
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub(crate) struct PaperResolveQuery {
    pub(crate) id: String,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct ResolvedPaperReply {
    pub(crate) paper: ResolvedPaper,
}

pub(crate) struct ResolvePaper;

impl Command for ResolvePaper {
    const NAME: &'static str = "papers.resolve";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/papers/resolve";
    type Cx = Cx;
    type Path = ();
    type Input = PaperResolveQuery;
    type Output = ResolvedPaperReply;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), q: PaperResolveQuery) -> Result<ResolvedPaperReply, ApiError> {
        let id = crate::commands::paper::parse_paper_id(&q.id);
        if id.is_empty() {
            return Err(bad_request("paper id is required"));
        }
        let paper = crate::client::resolve_paper(&id)
            .await
            .map_err(bad_request)?;
        Ok(ResolvedPaperReply { paper })
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProjectSettingsEdit {
    #[serde(default, deserialize_with = "present")]
    compute: Option<Option<ComputeDefault>>,
    #[serde(default, deserialize_with = "present")]
    agent: Option<Option<StoredAgentSelectionReq>>,
    #[serde(default, deserialize_with = "present")]
    #[schemars(with = "Option<Option<Vec<crate::LitSource>>>")]
    disabled_lit_sources: Option<Option<Vec<String>>>,
    #[serde(default)]
    slurm: Option<SlurmDefaults>,
    #[serde(default, deserialize_with = "present")]
    k8s_namespace: Option<Option<String>>,
}

pub(crate) struct UpdateSettings;

impl Command for UpdateSettings {
    const NAME: &'static str = "projectSettings.update";
    const METHOD: Method = Method::Patch;
    const PATH: &'static str = "/api/projects/{id}/settings";
    type Cx = Cx;
    type Path = String;
    type Input = ProjectSettingsEdit;
    type Output = ProjectSettings;
    type Error = ApiError;

    async fn handle(
        cx: Cx,
        id: String,
        edit: ProjectSettingsEdit,
    ) -> Result<ProjectSettings, ApiError> {
        let agent = match edit.agent {
            Some(Some(mut selection)) => {
                selection.model = selected_chat_model(
                    cx.app(),
                    &selection.harness,
                    selection.profile.as_deref(),
                    selection.model.as_deref(),
                )
                .await
                .map_err(bad_request)?;
                Some(Some(
                    stored_agent_selection(selection).map_err(bad_request)?,
                ))
            }
            Some(None) => Some(None),
            None => None,
        };
        let compute = edit
            .compute
            .map(|compute| compute.map(compute_default).transpose())
            .transpose()
            .map_err(bad_request)?;
        let disabled_lit_sources = edit
            .disabled_lit_sources
            .map(|sources| sources.map(lit_sources).transpose())
            .transpose()
            .map_err(bad_request)?;

        let slurm = edit
            .slurm
            .map(slurm_defaults)
            .transpose()
            .map_err(bad_request)?;
        let k8s_namespace = edit
            .k8s_namespace
            .map(|namespace| namespace.and_then(nonempty).map(k8s_namespace).transpose())
            .transpose()
            .map_err(bad_request)?;

        let store = Store::open()?;
        store
            .get_local_project(&id)?
            .ok_or_else(|| not_found("project"))?;
        let saved = store.update_project_settings(&id, |settings| {
            if let Some(slurm) = slurm {
                settings.slurm = slurm;
            }
            if let Some(namespace) = k8s_namespace {
                settings.k8s_namespace = namespace;
            }
            if let Some(compute) = compute {
                settings.compute = compute;
            }
            if let Some(agent) = agent {
                settings.agent = agent;
            }
            if let Some(disabled) = disabled_lit_sources {
                settings.disabled_lit_sources = disabled;
            }
        })?;
        Ok(saved)
    }
}

pub(crate) struct GetWorkspace;

impl Command for GetWorkspace {
    const NAME: &'static str = "workspace.get";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/projects/{id}/ui-state";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = Option<WorkspaceState>;
    type Error = ApiError;

    async fn handle(_: Cx, id: String, (): ()) -> Result<Option<WorkspaceState>, ApiError> {
        tokio::task::spawn_blocking(move || -> Result<Option<WorkspaceState>, ApiError> {
            let store = Store::open()?;
            local::resolve::resolve_project(&store, &id)?;
            Ok(store.project_workspace_state(&id)?)
        })
        .await
        .map_err(|error| ApiError::from(anyhow!("workspace task failed: {error}")))?
    }
}

pub(crate) struct SaveWorkspace;

impl Command for SaveWorkspace {
    const NAME: &'static str = "workspace.save";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/projects/{id}/ui-state";
    type Cx = Cx;
    type Path = String;
    type Input = WorkspaceState;
    type Output = WorkspaceState;
    type Error = ApiError;

    async fn handle(
        _: Cx,
        id: String,
        workspace: WorkspaceState,
    ) -> Result<WorkspaceState, ApiError> {
        workspace.validate().map_err(bad_request)?;
        tokio::task::spawn_blocking(move || -> Result<WorkspaceState, ApiError> {
            let store = Store::open()?;
            if !store.set_project_workspace_state(&id, &workspace)? {
                local::resolve::resolve_project(&store, &id)?;
                return Err(not_found("project"));
            }
            Ok(workspace)
        })
        .await
        .map_err(|error| ApiError::from(anyhow!("workspace task failed: {error}")))?
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub(crate) struct StarterPromptsQuery {
    pub(crate) profile: Option<String>,
    pub(crate) harness: Option<String>,
    pub(crate) model: Option<String>,
    pub(crate) locale: Option<String>,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct ProjectStarterPrompts {
    pub(crate) prompts: Option<Vec<StarterPrompt>>,
    pub(crate) blank: bool,
}

pub(crate) struct StarterPrompts;

impl Command for StarterPrompts {
    const NAME: &'static str = "starterPrompts.get";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/projects/{id}/starter-prompts";
    type Cx = Cx;
    type Path = String;
    type Input = StarterPromptsQuery;
    type Output = ProjectStarterPrompts;
    type Error = ApiError;

    async fn handle(
        cx: Cx,
        id: String,
        q: StarterPromptsQuery,
    ) -> Result<ProjectStarterPrompts, ApiError> {
        let (project, experiment_count) = tokio::task::spawn_blocking(move || {
            let store = Store::open()?;
            let project = local::resolve::resolve_project(&store, &id)?;
            let experiment_count = store.list_experiments_by_project(&project.id)?.len();
            Ok::<_, ApiError>((project, experiment_count))
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("starter task failed: {e}")))??;
        let harness = q
            .harness
            .as_deref()
            .map(str::trim)
            .filter(|h| local::harness::is_chat_harness(h));
        let Some(harness) = harness.filter(|_| experiment_count == 0) else {
            return Ok(ProjectStarterPrompts {
                prompts: Some(Vec::new()),
                blank: false,
            });
        };
        let locale = q.locale.as_deref().unwrap_or("en");
        let model = selected_chat_model(
            cx.app(),
            harness,
            q.profile.as_deref(),
            q.model.as_deref(),
        )
        .await
        .map_err(bad_request)?;
        let agent = local::starter::Agent {
            profile: q.profile,
            harness: harness.to_string(),
            model,
        };
        let (prompts, blank) = match local::starter::prompts(&project, &agent, locale).await {
            local::starter::Starter::Blank => (Some(Vec::new()), true),
            local::starter::Starter::Generated(prompts) => (prompts, false),
        };
        Ok(ProjectStarterPrompts { prompts, blank })
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PrewarmRequest {
    pub(crate) name: String,
    pub(crate) paper_id: Option<String>,
    pub(crate) path: Option<String>,
    pub(crate) locale: Option<String>,
    pub(crate) starter_agent: Option<local::starter::Agent>,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct Prewarmed {
    pub(crate) ok: bool,
}

pub(crate) struct PrewarmStarterPrompts;

impl Command for PrewarmStarterPrompts {
    const NAME: &'static str = "starterPrompts.prewarm";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/projects/starter-prompts/prewarm";
    type Cx = Cx;
    type Path = ();
    type Input = PrewarmRequest;
    type Output = Prewarmed;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), req: PrewarmRequest) -> Result<Prewarmed, ApiError> {
        let name = req.name.trim().to_string();
        if name.is_empty() {
            return Err(bad_request("name is required"));
        }
        let paper_id = req
            .paper_id
            .as_deref()
            .map(crate::commands::paper::parse_paper_id)
            .filter(|id| !id.is_empty());
        let path = req
            .path
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty());
        local::starter::prewarm(
            name,
            paper_id,
            path,
            req.locale.unwrap_or_else(|| "en".to_string()),
            req.starter_agent,
        );
        Ok(Prewarmed { ok: true })
    }
}
