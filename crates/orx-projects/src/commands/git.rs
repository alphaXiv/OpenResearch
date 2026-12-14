use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::projects::Project;
use super::Cx;
use crate::error::{anyhow, Result};
use crate::model::LocalProject;
use crate::store::{ProjectSettings, ProjectStoreExt, Store};
use orx_account::client::{FastPaperHit, PublicProject, PublishedProject};
use orx_store::api_error::{bad_request, not_found, ApiError};
use orx_system::command::{Command, Method, StatusCode};

#[derive(Serialize, JsonSchema)]
pub struct GitRemote {
    pub name: String,
    pub url: String,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitIdentity {
    pub name: Option<String>,
    pub email: Option<String>,
    pub name_source: Option<crate::git::ConfigScope>,
    pub email_source: Option<crate::git::ConfigScope>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GithubSync {
    pub gh_installed: bool,
    pub authenticated: bool,
    pub enabled: bool,
    pub owner: String,
    pub repo: String,
    pub url: Option<String>,
    pub sync_status: Option<&'static str>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(rename = "ProjectGitStatus")]
pub struct GitStatus {
    pub path: String,
    pub git_version: Option<String>,
    pub initialized: bool,
    pub baseline_branch: String,
    pub current_branch: Option<String>,
    pub clean: Option<bool>,
    pub remotes: Vec<GitRemote>,
    pub identity: GitIdentity,
    pub github: GithubSync,
}

impl GitStatus {
    pub fn of(project: &LocalProject, github_status: crate::github::Status) -> Self {
        let path = std::path::Path::new(&project.repo_path);
        let initialized = crate::git::is_repository(path);
        let branch = initialized
            .then(|| crate::git::require_current_branch(path).ok())
            .flatten();
        let clean = initialized
            .then(|| crate::git::is_clean(path).ok())
            .flatten();
        let remotes = if initialized {
            crate::git::remotes(path)
                .unwrap_or_default()
                .into_iter()
                .map(|(name, url)| GitRemote { name, url })
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let (name, email, name_source, email_source) = if initialized {
            crate::git::identity(path)
        } else {
            (None, None, None, None)
        };
        let sync_status = project.github_enabled().then(|| {
            crate::git::publication_sync_status(
                path,
                &project.baseline_branch,
                &project.github_owner,
                &project.github_repo,
            )
        });
        Self {
            path: project.repo_path.clone(),
            git_version: crate::git::version(),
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
pub struct GithubReply {
    pub project: Project,
    pub git: GitStatus,
}

pub struct Status;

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
        let github_status = crate::github::status().await;
        tokio::task::spawn_blocking(move || {
            let project = crate::resolve::resolve_project(&Store::open()?, &id)?;
            Ok(GitStatus::of(&project, github_status))
        })
        .await
        .map_err(|error| ApiError::from(anyhow!("git task failed: {error}")))?
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectLink {
    pub signed_in: bool,
    pub shared_project: Option<PublishedProject>,
}

pub struct PublishedLink;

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
        let Some(creds) = orx_account::config::load_credentials().await? else {
            return Ok(signed_out);
        };
        match orx_account::client::find_published_project(&creds, &id).await {
            Err(error)
                if error
                    .downcast_ref::<orx_account::client::Unauthorized>()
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
pub struct SharedProjectReply {
    pub shared_project: PublicProject,
}

pub struct SharedProject;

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
        let slug = orx_account::client::published_project_slug(&slug)
            .ok_or_else(|| not_found("project link"))?;
        let project = orx_account::client::get_public_project(
            &orx_account::config::openresearch_api_url().await,
            slug,
        )
        .await
        .map_err(bad_request)?;
        Ok(SharedProjectReply {
            shared_project: project,
        })
    }
}

#[derive(Serialize, JsonSchema)]
pub struct GithubLogin {
    pub login: Option<String>,
}

pub struct GithubAccount;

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
            login: crate::github::viewer_login().await.ok(),
        })
    }
}

#[derive(Serialize, JsonSchema)]
pub struct GithubOrganizationList {
    pub organizations: Vec<String>,
}

pub struct GithubOrganizations;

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
        let organizations = crate::github::viewer_organizations()
            .await
            .map_err(bad_request)?;
        Ok(GithubOrganizationList { organizations })
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct RepoPreviewQuery {
    pub name: String,
}

#[derive(Serialize, JsonSchema)]
pub struct RepoPreview {
    pub repo: String,
}

pub struct GithubRepoPreview;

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
        let candidate = crate::projects::project_slug_preview(&Store::open()?, q.name.trim())?;
        let repo = crate::github::available_project_repo_name(&candidate)
            .await
            .map_err(bad_request)?;
        Ok(RepoPreview { repo })
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct RepoAccessQuery {
    pub owner: String,
    pub repo: String,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RepoAccess {
    pub can_push: bool,
}

pub struct GithubRepoAccess;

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
        let meta = crate::github::repo_meta(owner, repo)
            .await
            .map_err(bad_request)?;
        Ok(RepoAccess {
            can_push: meta.is_some_and(|meta| meta.can_push && !meta.archived),
        })
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct PathStatusQuery {
    pub path: Option<String>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectPathStatus {
    pub git_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub git_installable: Option<bool>,
    pub resolved_path: Option<String>,
    pub exists: Option<bool>,
    pub directory: Option<bool>,
    pub empty: Option<bool>,
    pub initialized: Option<bool>,
    pub git_state: Option<crate::git::RepositoryState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(extend("x-nullable" = true))]
    pub github_owner: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(extend("x-nullable" = true))]
    pub github_repo: Option<Option<String>>,
}

pub struct PathStatus;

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
            let git_version = crate::git::version();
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
            let resolved = crate::projects::expand_path(&path)?;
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
            let github_publication = initialized
                .then(|| crate::git::github_publication(&resolved))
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
pub struct GitInstalled {}

pub struct InstallGit;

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
        tokio::spawn(crate::portable_git::install())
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
pub struct PaperSearchQuery {
    pub q: String,
}

#[derive(Serialize, JsonSchema)]
pub struct PaperHits {
    pub papers: Vec<FastPaperHit>,
}

pub struct SearchPapers;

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
        let papers = orx_account::client::search_papers_fast(query)
            .await
            .map_err(bad_request)?;
        Ok(PaperHits { papers })
    }
}

pub struct GetSettings;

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

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(rename = "DiffPayload")]
pub struct DiffReply {
    pub diff: String,
    pub truncated: bool,
    pub bytes_read: usize,
    pub byte_limit: usize,
}

impl DiffReply {
    pub fn of(d: crate::git::DiffPayload) -> Self {
        Self {
            diff: d.diff,
            truncated: d.truncated,
            bytes_read: d.bytes_read,
            byte_limit: crate::git::MAX_DIFF_BYTES,
        }
    }
}
