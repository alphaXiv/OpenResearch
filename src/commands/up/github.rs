use super::projects::project_json;
use super::*;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/projects/{id}/git", get(project_git_status))
        .route("/api/projects/{id}/git/init", post(initialize_project_git))
        .route("/api/projects/{id}/github", post(enable_project_github))
        .route(
            "/api/projects/{id}/github/disable",
            post(disable_project_github),
        )
        .route("/api/projects/{id}/github/push", post(push_project_github))
        .route("/api/github/account", get(github_account))
        .route("/api/github/organizations", get(github_organizations))
        .route(
            "/api/github/project-repo-preview",
            get(github_project_repo_preview),
        )
        .route("/api/github/repo-access", get(github_repo_access))
}

async fn project_publication_lock(
    state: &AppState,
    project_id: &str,
) -> tokio::sync::OwnedMutexGuard<()> {
    let lock = {
        let mut locks = state.publication_locks.lock().await;
        locks
            .entry(project_id.to_string())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    };
    lock.lock_owned().await
}

fn project_git_json(
    project: &local::model::LocalProject,
    github_status: local::github::Status,
) -> Value {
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
            .map(|(name, url)| json!({ "name": name, "url": url }))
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
    json!({
        "path": project.repo_path,
        "gitVersion": local::git::version(),
        "initialized": initialized,
        "baselineBranch": project.baseline_branch,
        "currentBranch": branch,
        "clean": clean,
        "remotes": remotes,
        "identity": {
            "name": name,
            "email": email,
            "nameSource": name_source,
            "emailSource": email_source,
        },
        "github": {
            "ghInstalled": github_status.installed,
            "authenticated": github_status.authenticated,
            "enabled": project.github_enabled(),
            "owner": project.github_owner,
            "repo": project.github_repo,
            "url": project.github_url(),
            "syncStatus": sync_status,
        },
    })
}

async fn project_git_status(Path(id): Path<String>) -> ApiResult {
    let github_status = local::github::status().await;
    tokio::task::spawn_blocking(move || {
        let project = Store::open()?
            .get_local_project(&id)?
            .ok_or_else(|| anyhow!("project not found"))?;
        Ok(Json(project_git_json(&project, github_status)))
    })
    .await
    .map_err(|error| ApiError::from(anyhow!("git task failed: {error}")))?
}

async fn initialize_project_git(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult {
    reject_if_moving(&state)?;
    let _admission = state
        .project_lifecycle
        .admit(&id)
        .ok_or_else(|| bad_request("project deletion is in progress"))?;
    reject_if_moving(&state)?;
    let _lock = project_publication_lock(&state, &id).await;
    let _creation_guard = state.project_creation_lock.lock().await;
    let github_status = local::github::status().await;
    tokio::task::spawn_blocking(move || {
        let store = Store::open()?;
        let mut project = store
            .get_local_project(&id)?
            .ok_or_else(|| anyhow!("project not found"))?;
        let path = std::path::Path::new(&project.repo_path);
        local::git::initialize_repository(path)?;
        local::git::validate_project_repository(path)?;
        project.baseline_branch = local::git::require_current_branch(path)?;
        store.set_project_baseline_branch(&project.id, &project.baseline_branch)?;
        Ok(Json(project_git_json(&project, github_status)))
    })
    .await
    .map_err(|error| ApiError::from(anyhow!("git task failed: {error}")))?
}

fn push_project(project: &local::model::LocalProject) -> Result<()> {
    if !project.github_enabled() {
        return Err(anyhow!(
            "Enable GitHub syncing for this project before pushing."
        ));
    }
    let path = std::path::Path::new(&project.repo_path);
    local::git::add_github_remote(path, &project.github_owner, &project.github_repo)?;
    local::git::push_all(
        path,
        &project.baseline_branch,
        &project.github_owner,
        &project.github_repo,
    )
}

fn github_push_was_rejected(error: &str) -> bool {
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

async fn create_independent_project_repository(
    mut project: local::model::LocalProject,
    chat: &ChatHost,
    organization: Option<&str>,
) -> Result<local::model::LocalProject> {
    let store = Store::open()?;
    let mut legacy = Vec::new();
    for session in store.list_chat_sessions_by_project(&project.id)? {
        let worktree = local::git::existing_session_worktree_path(&store, &project, &session.id)?;
        if worktree != local::git::session_worktree_path(&project.id, &session.id) {
            legacy.push(session.id);
        }
    }
    chat.while_idle(&legacy, || {
        local::git::migrate_legacy_project_worktrees(&project, &legacy)
    })
    .await?;
    let source_repository = project
        .has_github_repository()
        .then(|| (project.github_owner.clone(), project.github_repo.clone()));
    let reroot_shallow = local::git::prepare_shallow_repository_for_publication(
        std::path::Path::new(&project.repo_path),
    )?;
    let name = local::slugify(&project.name);
    let (owner, repo) = local::github::create_project_repo(&name, organization).await?;
    if reroot_shallow {
        local::git::reroot_shallow_repository(
            std::path::Path::new(&project.repo_path),
            &project.baseline_branch,
            source_repository.as_ref(),
        )?;
    }
    store.set_project_github_repository(&project.id, &owner, &repo)?;
    project.github_owner = owner;
    project.github_repo = repo;
    project.github_sync_enabled = false;
    Ok(project)
}

pub(super) async fn push_project_for_sync(
    mut project: local::model::LocalProject,
    chat: &ChatHost,
    organization: Option<&str>,
) -> Result<(local::model::LocalProject, local::github::Status)> {
    let github_status = local::github::status().await;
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
        let can_push = local::github::repo_meta(&project.github_owner, &project.github_repo)
            .await?
            .is_some_and(|meta| meta.can_push && !meta.archived);
        if !can_push {
            project = create_independent_project_repository(project, chat, organization).await?;
            using_existing_repository = false;
        }
    } else {
        project = create_independent_project_repository(project, chat, organization).await?;
        using_existing_repository = false;
    }

    let push_once = |project: &local::model::LocalProject| {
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
        project = create_independent_project_repository(project, chat, organization).await?;
        push_once(&project)
            .await
            .map_err(|error| anyhow!("Git push task failed: {error}"))??;
    }

    Store::open()?.set_project_github_sync(&project.id, true)?;
    project.github_sync_enabled = true;
    Ok((project, github_status))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EnableProjectGithubReq {
    organization: Option<String>,
}

async fn enable_project_github(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<EnableProjectGithubReq>,
) -> ApiResult {
    reject_if_moving(&state)?;
    let _admission = state
        .project_lifecycle
        .admit(&id)
        .ok_or_else(|| bad_request("project deletion is in progress"))?;
    reject_if_moving(&state)?;
    let _lock = project_publication_lock(&state, &id).await;
    let store = Store::open()?;
    let project = store
        .get_local_project(&id)?
        .ok_or_else(|| not_found("project"))?;
    let organization = req
        .organization
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let (project, github_status) = push_project_for_sync(project, &state.chat, organization)
        .await
        .map_err(bad_request)?;
    let git_status = project_git_json(&project, github_status);
    Ok(Json(
        json!({ "project": project_json(&project), "git": git_status }),
    ))
}

async fn disable_project_github(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult {
    reject_if_moving(&state)?;
    let _admission = state
        .project_lifecycle
        .admit(&id)
        .ok_or_else(|| bad_request("project deletion is in progress"))?;
    reject_if_moving(&state)?;
    let _lock = project_publication_lock(&state, &id).await;
    let store = Store::open()?;
    let mut project = store
        .get_local_project(&id)?
        .ok_or_else(|| not_found("project"))?;
    store.set_project_github_sync(&project.id, false)?;
    project.github_sync_enabled = false;
    let github_status = local::github::status().await;
    Ok(Json(json!({
        "project": project_json(&project),
        "git": project_git_json(&project, github_status),
    })))
}

async fn push_project_github(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult {
    reject_if_moving(&state)?;
    let _admission = state
        .project_lifecycle
        .admit(&id)
        .ok_or_else(|| bad_request("project deletion is in progress"))?;
    reject_if_moving(&state)?;
    let _lock = project_publication_lock(&state, &id).await;
    let project = Store::open()?
        .get_local_project(&id)?
        .ok_or_else(|| not_found("project"))?;
    let project_for_push = project.clone();
    let github_status = local::github::status().await;
    let git_status = tokio::task::spawn_blocking(move || -> Result<Value> {
        push_project(&project_for_push)?;
        Ok(project_git_json(&project_for_push, github_status))
    })
    .await
    .map_err(|error| ApiError::from(anyhow!("git task failed: {error}")))?
    .map_err(bad_request)?;
    Ok(Json(
        json!({ "project": project_json(&project), "git": git_status }),
    ))
}

async fn github_account() -> ApiResult {
    Ok(Json(
        json!({ "login": local::github::viewer_login().await.ok() }),
    ))
}

async fn github_organizations() -> ApiResult {
    let organizations = local::github::viewer_organizations()
        .await
        .map_err(bad_request)?;
    Ok(Json(json!({ "organizations": organizations })))
}

#[derive(Deserialize)]
struct ProjectRepoPreviewQuery {
    name: String,
}

async fn github_project_repo_preview(Query(q): Query<ProjectRepoPreviewQuery>) -> ApiResult {
    let candidate = local::projects::project_slug_preview(&Store::open()?, q.name.trim())?;
    let repo = local::github::available_project_repo_name(&candidate)
        .await
        .map_err(bad_request)?;
    Ok(Json(json!({ "repo": repo })))
}

#[derive(Deserialize)]
struct RepoAccessQuery {
    owner: String,
    repo: String,
}

async fn github_repo_access(Query(q): Query<RepoAccessQuery>) -> ApiResult {
    let owner = q.owner.trim();
    let repo = q.repo.trim();
    if owner.is_empty() || repo.is_empty() {
        return Err(bad_request("owner and repo are required"));
    }
    let meta = local::github::repo_meta(owner, repo)
        .await
        .map_err(bad_request)?;
    Ok(Json(json!({
        "canPush": meta.is_some_and(|meta| meta.can_push && !meta.archived),
    })))
}
