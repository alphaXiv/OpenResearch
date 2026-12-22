use super::*;
use crate::db::ProjectsDb;

#[derive(Serialize, schemars::JsonSchema)]
pub struct GitRemote {
    name: String,
    url: String,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitIdentity {
    name: Option<String>,
    email: Option<String>,
    name_source: Option<String>,
    email_source: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectGithub {
    gh_installed: bool,
    authenticated: bool,
    enabled: bool,
    owner: String,
    repo: String,
    url: Option<String>,
    sync_status: Option<&'static str>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectGit {
    path: String,
    git_version: Option<String>,
    initialized: bool,
    baseline_branch: String,
    current_branch: Option<String>,
    clean: Option<bool>,
    remotes: Vec<GitRemote>,
    identity: GitIdentity,
    github: ProjectGithub,
}

pub fn project_git(
    project: &store::LocalProject,
    github_status: crate::github::Status,
) -> ProjectGit {
    let path = std::path::Path::new(&project.repo_path);
    let initialized = Repo::open(path).is_repository();
    let branch = initialized
        .then(|| Repo::open(path).require_current_branch().ok())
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
        Repo::open(path).identity()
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
    ProjectGit {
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
        github: ProjectGithub {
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

pub struct ProjectGitStatus;

impl Command for ProjectGitStatus {
    const NAME: &'static str = "projects.git";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/projects/{id}/git";
    type Path = ProjectIdPath;
    type Input = ();
    type Output = ProjectGit;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        _: Cx,
        ProjectIdPath { id }: ProjectIdPath,
        (): (),
    ) -> std::result::Result<ProjectGit, ApiError> {
        let github_status = crate::github::status().await;
        tokio::task::spawn_blocking(move || {
            let project = crate::get(&Store::open()?, &id)?;
            Ok(project_git(&project, github_status))
        })
        .await
        .map_err(|error| ApiError::from(anyhow!("git task failed: {error}")))?
    }
}

pub struct InitializeProjectGit;

impl Command for InitializeProjectGit {
    const NAME: &'static str = "projects.initGit";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/projects/{id}/git/init";
    type Path = ProjectIdPath;
    type Input = ();
    type Output = ProjectGit;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        ProjectIdPath { id }: ProjectIdPath,
        (): (),
    ) -> std::result::Result<ProjectGit, ApiError> {
        let state = cx;
        let _admission = state.host.admit(Admit::Project(&id))?;
        let _lock = state.publication_lock(&id).await;
        let _creation_guard = state.creation.clone().lock_owned().await;
        let github_status = crate::github::status().await;
        tokio::task::spawn_blocking(move || {
            let store = Store::open()?;
            let mut project = crate::get(&store, &id)?;
            let path = std::path::Path::new(&project.repo_path);
            crate::git::initialize_repository(path)?;
            crate::git::validate_project_repository(path)?;
            project.baseline_branch = Repo::open(path).require_current_branch()?;
            ProjectsDb(&store)
                .set_project_baseline_branch(&project.id, &project.baseline_branch)?;
            Ok(project_git(&project, github_status))
        })
        .await
        .map_err(|error| ApiError::from(anyhow!("git task failed: {error}")))?
    }
}

pub fn push_project(project: &store::LocalProject) -> Result<()> {
    if !project.github_enabled() {
        return Err(anyhow!(
            "Enable GitHub syncing for this project before pushing."
        ));
    }
    let path = std::path::Path::new(&project.repo_path);
    crate::git::add_github_remote(path, &project.github_owner, &project.github_repo)?;
    crate::git::push_all(
        path,
        &project.baseline_branch,
        &project.github_owner,
        &project.github_repo,
    )
}

pub fn github_push_was_rejected(error: &str) -> bool {
    let error = error.to_ascii_lowercase();
    error.contains("403")
        || error.contains("permission denied")
        || error.contains("write access")
        || error.contains("archived")
        || error.contains("read-only")
        || error.contains("repository not found")
        || error.contains("authentication failed")
        || error.contains("could not read username")
}

pub async fn create_independent_project_repository(
    mut project: store::LocalProject,
    wiring: &Wiring,
    organization: Option<&str>,
) -> Result<store::LocalProject> {
    let store = Store::open()?;
    let mut legacy = Vec::new();
    for session in wiring
        .owners
        .chats
        .list_chat_sessions_by_project(&store, &project.id)?
    {
        let worktree = crate::git::existing_session_worktree_path(
            &store,
            wiring.owners,
            &project,
            &session.id,
        )?;
        if worktree != crate::git::session_worktree_path(&project.id, &session.id) {
            legacy.push(session.id);
        }
    }
    (wiring.while_idle)(
        &legacy,
        Box::new(|| crate::git::migrate_legacy_project_worktrees(&project, &legacy)),
    )
    .await?;
    let source_repository = project
        .has_github_repository()
        .then(|| (project.github_owner.clone(), project.github_repo.clone()));
    let reroot_shallow = crate::git::prepare_shallow_repository_for_publication(
        std::path::Path::new(&project.repo_path),
    )?;
    let name = system::paths::slugify(&project.name);
    let (owner, repo) = crate::github::create_repo(&name, organization).await?;
    if reroot_shallow {
        crate::git::reroot_shallow_repository(
            std::path::Path::new(&project.repo_path),
            &project.baseline_branch,
            source_repository.as_ref(),
        )?;
    }
    ProjectsDb(&store).set_project_github_repository(&project.id, &owner, &repo)?;
    project.github_owner = owner;
    project.github_repo = repo;
    project.github_sync_enabled = false;
    Ok(project)
}

pub async fn push_project_for_sync(
    mut project: store::LocalProject,
    wiring: &Wiring,
    organization: Option<&str>,
) -> Result<(store::LocalProject, crate::github::Status)> {
    let github_status = crate::github::status().await;
    if !github_status.installed {
        return Err(anyhow!(
            "GitHub CLI (`gh`) is required — install it from https://cli.github.com."
        ));
    }
    if !github_status.authenticated {
        return Err(anyhow!("Authenticate GitHub first with `gh auth login`."));
    }

    let mut using_existing_repository = project.has_github_repository();
    if using_existing_repository {
        let can_push = crate::github::repo_meta(&project.github_owner, &project.github_repo)
            .await?
            .is_some_and(|meta| meta.can_push && !meta.archived);
        if !can_push {
            project = create_independent_project_repository(project, wiring, organization).await?;
            using_existing_repository = false;
        }
    } else {
        project = create_independent_project_repository(project, wiring, organization).await?;
        using_existing_repository = false;
    }

    let push_once = |project: &store::LocalProject| {
        let mut project = project.clone();
        project.github_sync_enabled = true;
        tokio::task::spawn_blocking(move || push_project(&project))
    };
    let first_push = push_once(&project)
        .await
        .map_err(|error| anyhow!("Git push task failed: {error}"))?;
    if let Err(error) = first_push {
        if !using_existing_repository || !github_push_was_rejected(&error.to_string()) {
            return Err(error);
        }
        project = create_independent_project_repository(project, wiring, organization).await?;
        push_once(&project)
            .await
            .map_err(|error| anyhow!("Git push task failed: {error}"))??;
    }

    ProjectsDb(&Store::open()?).set_project_github_sync(&project.id, true)?;
    project.github_sync_enabled = true;
    Ok((project, github_status))
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EnableProjectGithubReq {
    organization: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct ProjectWithGit {
    project: ProjectView,
    git: ProjectGit,
}

pub struct EnableProjectGithub;
pub struct DisableProjectGithub;
pub struct PushProjectGithub;

impl Command for EnableProjectGithub {
    const NAME: &'static str = "projects.github.enable";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/projects/{id}/github";
    type Path = ProjectIdPath;
    type Input = EnableProjectGithubReq;
    type Output = ProjectWithGit;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        ProjectIdPath { id }: ProjectIdPath,
        req: EnableProjectGithubReq,
    ) -> std::result::Result<ProjectWithGit, ApiError> {
        let state = cx;
        let _admission = state.host.admit(Admit::Project(&id))?;
        let _lock = state.publication_lock(&id).await;
        let store = Store::open()?;
        let project = crate::get(&store, &id)?;
        let organization = req
            .organization
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let (project, github_status) = push_project_for_sync(project, &state.wiring, organization)
            .await
            .map_err(bad_request)?;
        let git = project_git(&project, github_status);
        Ok(ProjectWithGit {
            project: ProjectView::of(project),
            git,
        })
    }
}

impl Command for DisableProjectGithub {
    const NAME: &'static str = "projects.github.disable";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/projects/{id}/github/disable";
    type Path = ProjectIdPath;
    type Input = ();
    type Output = ProjectWithGit;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        ProjectIdPath { id }: ProjectIdPath,
        (): (),
    ) -> std::result::Result<ProjectWithGit, ApiError> {
        let state = cx;
        let _admission = state.host.admit(Admit::Project(&id))?;
        let _lock = state.publication_lock(&id).await;
        let store = Store::open()?;
        let mut project = crate::get(&store, &id)?;
        ProjectsDb(&store).set_project_github_sync(&project.id, false)?;
        project.github_sync_enabled = false;
        let github_status = crate::github::status().await;
        let git = project_git(&project, github_status);
        Ok(ProjectWithGit {
            project: ProjectView::of(project),
            git,
        })
    }
}

impl Command for PushProjectGithub {
    const NAME: &'static str = "projects.github.push";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/projects/{id}/github/push";
    type Path = ProjectIdPath;
    type Input = ();
    type Output = ProjectWithGit;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        ProjectIdPath { id }: ProjectIdPath,
        (): (),
    ) -> std::result::Result<ProjectWithGit, ApiError> {
        let state = cx;
        let _admission = state.host.admit(Admit::Project(&id))?;
        let _lock = state.publication_lock(&id).await;
        let project = crate::get(&Store::open()?, &id)?;
        let project_for_push = project.clone();
        let github_status = crate::github::status().await;
        let git = tokio::task::spawn_blocking(move || -> Result<ProjectGit> {
            push_project(&project_for_push)?;
            Ok(project_git(&project_for_push, github_status))
        })
        .await
        .map_err(|error| ApiError::from(anyhow!("git task failed: {error}")))?
        .map_err(bad_request)?;
        Ok(ProjectWithGit {
            project: ProjectView::of(project),
            git,
        })
    }
}

pub struct GithubAccount;
pub struct GithubOrganizations;
pub struct GithubProjectRepoPreview;
pub struct GithubRepoAccess;

#[derive(Serialize, schemars::JsonSchema)]
pub struct GithubLogin {
    login: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct GithubOrganizationList {
    organizations: Vec<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct GithubRepoName {
    repo: String,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GithubAccess {
    can_push: bool,
}

impl Command for GithubAccount {
    const NAME: &'static str = "github.account";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/github/account";
    type Path = ();
    type Input = ();
    type Output = GithubLogin;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(_: Cx, (): (), (): ()) -> std::result::Result<GithubLogin, ApiError> {
        Ok(GithubLogin {
            login: crate::github::viewer_login().await.ok(),
        })
    }
}

impl Command for GithubOrganizations {
    const NAME: &'static str = "github.organizations";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/github/organizations";
    type Path = ();
    type Input = ();
    type Output = GithubOrganizationList;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        _: Cx,
        (): (),
        (): (),
    ) -> std::result::Result<GithubOrganizationList, ApiError> {
        let organizations = crate::github::viewer_organizations()
            .await
            .map_err(bad_request)?;
        Ok(GithubOrganizationList { organizations })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct ProjectRepoPreviewQuery {
    name: String,
}

impl Command for GithubProjectRepoPreview {
    const NAME: &'static str = "github.projectRepoPreview";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/github/project-repo-preview";
    type Path = ();
    type Input = ProjectRepoPreviewQuery;
    type Output = GithubRepoName;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        _: Cx,
        (): (),
        q: ProjectRepoPreviewQuery,
    ) -> std::result::Result<GithubRepoName, ApiError> {
        let candidate = crate::project_slug_preview(&Store::open()?, q.name.trim())?;
        let repo = crate::github::available_project_repo_name(&candidate)
            .await
            .map_err(bad_request)?;
        Ok(GithubRepoName { repo })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct RepoAccessQuery {
    owner: String,
    repo: String,
}

impl Command for GithubRepoAccess {
    const NAME: &'static str = "github.repoAccess";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/github/repo-access";
    type Path = ();
    type Input = RepoAccessQuery;
    type Output = GithubAccess;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        _: Cx,
        (): (),
        q: RepoAccessQuery,
    ) -> std::result::Result<GithubAccess, ApiError> {
        let owner = q.owner.trim();
        let repo = q.repo.trim();
        if owner.is_empty() || repo.is_empty() {
            return Err(bad_request("owner and repo are required"));
        }
        let meta = crate::github::repo_meta(owner, repo)
            .await
            .map_err(bad_request)?;
        Ok(GithubAccess {
            can_push: meta.is_some_and(|meta| meta.can_push && !meta.archived),
        })
    }
}
