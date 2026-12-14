use crate::store::StoreExt;
use axum::http::StatusCode;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::projects::Project;
use super::{Command, Cx, Method};
use crate::client::{FastPaperHit, PublicProject, PublishedProject, ResolvedPaper};
use crate::commands::up::project_settings::{
    compute_default, k8s_namespace, lit_sources, nonempty, slurm_defaults,
};
use crate::commands::up::{
    bad_request, not_found, project_publication_lock, push_project, push_project_for_sync,
    selected_chat_model, stored_agent_selection, ApiError, Operation, StoredAgentSelectionReq,
};
use crate::error::{anyhow, Result};
use crate::local;
use crate::local::agent_profiles::present;
use crate::local::model::LocalProject;
use crate::local::starter::StarterPrompt;
use crate::store::{ComputeDefault, ProjectSettings, SlurmDefaults, Store};
use crate::workspace_state::WorkspaceState;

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

#[derive(Serialize, JsonSchema)]
pub(crate) struct GitRemote {
    pub(crate) name: String,
    pub(crate) url: String,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GitIdentity {
    pub(crate) name: Option<String>,
    pub(crate) email: Option<String>,
    pub(crate) name_source: Option<local::git::ConfigScope>,
    pub(crate) email_source: Option<local::git::ConfigScope>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GithubSync {
    pub(crate) gh_installed: bool,
    pub(crate) authenticated: bool,
    pub(crate) enabled: bool,
    pub(crate) owner: String,
    pub(crate) repo: String,
    pub(crate) url: Option<String>,
    pub(crate) sync_status: Option<&'static str>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(rename = "ProjectGitStatus")]
pub(crate) struct GitStatus {
    pub(crate) path: String,
    pub(crate) git_version: Option<String>,
    pub(crate) initialized: bool,
    pub(crate) baseline_branch: String,
    pub(crate) current_branch: Option<String>,
    pub(crate) clean: Option<bool>,
    pub(crate) remotes: Vec<GitRemote>,
    pub(crate) identity: GitIdentity,
    pub(crate) github: GithubSync,
}

impl GitStatus {
    pub(crate) fn of(project: &LocalProject, github_status: local::github::Status) -> Self {
        let path = std::path::Path::new(&project.repo_path);
        let initialized = local::git::is_repository(path);
        let branch = initialized
            .then(|| local::git::require_current_branch(path).ok())
            .flatten();
        let clean = initialized
            .then(|| local::git::is_clean(path).ok())
            .flatten();
        let remotes = if initialized {
            local::git::remotes(path)
                .unwrap_or_default()
                .into_iter()
                .map(|(name, url)| GitRemote { name, url })
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let (name, email, name_source, email_source) = if initialized {
            local::git::identity(path)
        } else {
            (None, None, None, None)
        };
        let sync_status = project.github_enabled().then(|| {
            local::git::publication_sync_status(
                path,
                &project.baseline_branch,
                &project.github_owner,
                &project.github_repo,
            )
        });
        Self {
            path: project.repo_path.clone(),
            git_version: local::git::version(),
            initialized,
            baseline_branch: project.baseline_branch.clone(),
            current_branch: branch,
            clean,
            remotes,
            identity: GitIdentity {
                name,
                email,
                name_source,
                email_source,
            },
            github: GithubSync {
                gh_installed: github_status.installed,
                authenticated: github_status.authenticated,
                enabled: project.github_enabled(),
                owner: project.github_owner.clone(),
                repo: project.github_repo.clone(),
                url: project.github_url(),
                sync_status,
            },
        }
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GithubReply {
    pub(crate) project: Project,
    pub(crate) git: GitStatus,
}

pub(crate) struct Status;

impl Command for Status {
    const NAME: &'static str = "git.status";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/projects/{id}/git";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = GitStatus;
    type Error = ApiError;

    async fn handle(_: Cx, id: String, (): ()) -> Result<GitStatus, ApiError> {
        let github_status = local::github::status().await;
        tokio::task::spawn_blocking(move || {
            let project = local::resolve::resolve_project(&Store::open()?, &id)?;
            Ok(GitStatus::of(&project, github_status))
        })
        .await
        .map_err(|error| ApiError::from(anyhow!("git task failed: {error}")))?
    }
}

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

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProjectLink {
    pub(crate) signed_in: bool,
    pub(crate) shared_project: Option<PublishedProject>,
}

pub(crate) struct PublishedLink;

impl Command for PublishedLink {
    const NAME: &'static str = "sharing.link";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/projects/{id}/publish";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = ProjectLink;
    type Error = ApiError;

    async fn handle(_: Cx, id: String, (): ()) -> Result<ProjectLink, ApiError> {
        let signed_out = ProjectLink {
            signed_in: false,
            shared_project: None,
        };
        let Some(creds) = crate::config::load_credentials().await? else {
            return Ok(signed_out);
        };
        match crate::client::find_published_project(&creds, &id).await {
            Err(error)
                if error
                    .downcast_ref::<crate::client::Unauthorized>()
                    .is_some() =>
            {
                Ok(signed_out)
            }
            link => Ok(ProjectLink {
                signed_in: true,
                shared_project: link.unwrap_or(None),
            }),
        }
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SharedProjectReply {
    pub(crate) shared_project: PublicProject,
}

pub(crate) struct SharedProject;

impl Command for SharedProject {
    const NAME: &'static str = "sharing.get";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/shared-projects/{slug}";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = SharedProjectReply;
    type Error = ApiError;

    async fn handle(_: Cx, slug: String, (): ()) -> Result<SharedProjectReply, ApiError> {
        let slug = crate::client::published_project_slug(&slug)
            .ok_or_else(|| not_found("project link"))?;
        let project =
            crate::client::get_public_project(&crate::config::openresearch_api_url().await, slug)
                .await
                .map_err(bad_request)?;
        Ok(SharedProjectReply {
            shared_project: project,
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
pub(crate) struct GithubLogin {
    pub(crate) login: Option<String>,
}

pub(crate) struct GithubAccount;

impl Command for GithubAccount {
    const NAME: &'static str = "github.account";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/github/account";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = GithubLogin;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<GithubLogin, ApiError> {
        Ok(GithubLogin {
            login: local::github::viewer_login().await.ok(),
        })
    }
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct GithubOrganizationList {
    pub(crate) organizations: Vec<String>,
}

pub(crate) struct GithubOrganizations;

impl Command for GithubOrganizations {
    const NAME: &'static str = "github.organizations";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/github/organizations";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = GithubOrganizationList;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<GithubOrganizationList, ApiError> {
        let organizations = local::github::viewer_organizations()
            .await
            .map_err(bad_request)?;
        Ok(GithubOrganizationList { organizations })
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub(crate) struct RepoPreviewQuery {
    pub(crate) name: String,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct RepoPreview {
    pub(crate) repo: String,
}

pub(crate) struct GithubRepoPreview;

impl Command for GithubRepoPreview {
    const NAME: &'static str = "github.repoPreview";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/github/project-repo-preview";
    type Cx = Cx;
    type Path = ();
    type Input = RepoPreviewQuery;
    type Output = RepoPreview;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), q: RepoPreviewQuery) -> Result<RepoPreview, ApiError> {
        let candidate = local::projects::project_slug_preview(&Store::open()?, q.name.trim())?;
        let repo = local::github::available_project_repo_name(&candidate)
            .await
            .map_err(bad_request)?;
        Ok(RepoPreview { repo })
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub(crate) struct RepoAccessQuery {
    pub(crate) owner: String,
    pub(crate) repo: String,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RepoAccess {
    pub(crate) can_push: bool,
}

pub(crate) struct GithubRepoAccess;

impl Command for GithubRepoAccess {
    const NAME: &'static str = "github.repoAccess";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/github/repo-access";
    type Cx = Cx;
    type Path = ();
    type Input = RepoAccessQuery;
    type Output = RepoAccess;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), q: RepoAccessQuery) -> Result<RepoAccess, ApiError> {
        let owner = q.owner.trim();
        let repo = q.repo.trim();
        if owner.is_empty() || repo.is_empty() {
            return Err(bad_request("owner and repo are required"));
        }
        let meta = local::github::repo_meta(owner, repo)
            .await
            .map_err(bad_request)?;
        Ok(RepoAccess {
            can_push: meta.is_some_and(|meta| meta.can_push && !meta.archived),
        })
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub(crate) struct PathStatusQuery {
    pub(crate) path: Option<String>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProjectPathStatus {
    pub(crate) git_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) git_installable: Option<bool>,
    pub(crate) resolved_path: Option<String>,
    pub(crate) exists: Option<bool>,
    pub(crate) directory: Option<bool>,
    pub(crate) empty: Option<bool>,
    pub(crate) initialized: Option<bool>,
    pub(crate) git_state: Option<local::git::RepositoryState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(extend("x-nullable" = true))]
    pub(crate) github_owner: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(extend("x-nullable" = true))]
    pub(crate) github_repo: Option<Option<String>>,
}

pub(crate) struct PathStatus;

impl Command for PathStatus {
    const NAME: &'static str = "projectPath.status";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/project-path/status";
    type Cx = Cx;
    type Path = ();
    type Input = PathStatusQuery;
    type Output = ProjectPathStatus;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), q: PathStatusQuery) -> Result<ProjectPathStatus, ApiError> {
        tokio::task::spawn_blocking(move || -> Result<ProjectPathStatus> {
            let git_version = local::git::version();
            let Some(path) = q.path.filter(|path| !path.trim().is_empty()) else {
                return Ok(ProjectPathStatus {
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
            let resolved = local::projects::expand_path(&path)?;
            let exists = resolved.exists();
            let directory = resolved.is_dir();
            let empty = if directory {
                Some(std::fs::read_dir(&resolved)?.next().is_none())
            } else {
                None
            };
            let git_state = (git_version.is_some() && directory)
                .then(|| local::git::repository_state(&resolved));
            let initialized = git_state.is_some_and(local::git::RepositoryState::is_initialized);
            let github_publication = initialized
                .then(|| local::git::github_publication(&resolved))
                .flatten();
            let (github_owner, github_repo) = github_publication.unzip();
            Ok(ProjectPathStatus {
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

#[derive(Serialize, JsonSchema)]
pub(crate) struct GitInstalled {}

pub(crate) struct InstallGit;

impl Command for InstallGit {
    const NAME: &'static str = "git.install";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/git/install";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = GitInstalled;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<GitInstalled, ApiError> {
        tokio::spawn(local::portable_git::install())
            .await
            .map_err(|error| ApiError::from(anyhow!("Git install task failed: {error}")))?
            .map_err(|error| {
                eprintln!("orx up: Git install failed: {error:#}");
                ApiError(StatusCode::INTERNAL_SERVER_ERROR, format!("{error:#}"))
            })?;
        Ok(GitInstalled {})
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub(crate) struct PaperSearchQuery {
    pub(crate) q: String,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct PaperHits {
    pub(crate) papers: Vec<FastPaperHit>,
}

pub(crate) struct SearchPapers;

impl Command for SearchPapers {
    const NAME: &'static str = "papers.search";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/papers/search";
    type Cx = Cx;
    type Path = ();
    type Input = PaperSearchQuery;
    type Output = PaperHits;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), q: PaperSearchQuery) -> Result<PaperHits, ApiError> {
        let query = q.q.trim();
        if query.is_empty() {
            return Ok(PaperHits { papers: Vec::new() });
        }
        let papers = crate::client::search_papers_fast(query)
            .await
            .map_err(bad_request)?;
        Ok(PaperHits { papers })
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

pub(crate) struct GetSettings;

impl Command for GetSettings {
    const NAME: &'static str = "projectSettings.get";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/projects/{id}/settings";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = ProjectSettings;
    type Error = ApiError;

    async fn handle(_: Cx, id: String, (): ()) -> Result<ProjectSettings, ApiError> {
        let store = Store::open()?;
        store
            .get_local_project(&id)?
            .ok_or_else(|| not_found("project"))?;
        Ok(store.project_settings(&id)?)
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
