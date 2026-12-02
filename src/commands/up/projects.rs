use super::files::validated_project_file_path;
use super::github::push_project_for_sync;
use super::harnesses::selected_chat_model;
use super::*;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/project-path/status", get(project_path_status))
        .route("/api/project-path/pick", post(pick_project_folder))
        .route("/api/git/install", post(install_git))
        .route("/api/projects", get(list_projects).post(create_project))
        .route(
            "/api/projects/starter-prompts/prewarm",
            post(prewarm_starter_prompts),
        )
        .route("/api/projects/activity", get(list_project_activity))
        .route("/api/projects/scratch", post(create_scratch_project))
        .route(
            "/api/projects/{id}",
            get(get_project)
                .patch(update_project)
                .delete(delete_project),
        )
        .route(
            "/api/projects/{id}/settings",
            get(project_settings::project_settings)
                .patch(project_settings::update_project_settings),
        )
        .route("/api/projects/{id}/open", post(open_project))
        .route(
            "/api/projects/{id}/starter-prompts",
            get(project_starter_prompts),
        )
}

pub(super) fn project_json(p: &local::model::LocalProject) -> Value {
    project_json_with_artifacts_dir(p, local::files::files_dir_display(p))
}

fn project_json_with_artifacts_dir(p: &local::model::LocalProject, artifacts_dir: String) -> Value {
    let mut v = serde_json::to_value(p).expect("LocalProject serializes");
    if let Value::Object(map) = &mut v {
        let dir = Value::String(artifacts_dir);
        map.insert("artifactsDir".into(), dir.clone());
        map.insert("filesDir".into(), dir);
        map.insert("path".into(), Value::String(p.repo_path.clone()));
        map.insert("githubEnabled".into(), Value::Bool(p.github_enabled()));
        map.insert("scratch".into(), Value::Bool(p.is_scratch()));
        map.insert("unnamed".into(), Value::Bool(p.is_unnamed_scratch()));
        map.insert(
            "githubUrl".into(),
            p.github_url().map(Value::String).unwrap_or(Value::Null),
        );
    }
    v
}

async fn list_projects() -> ApiResult {
    let projects = Store::open()?.list_local_projects()?;
    let projects: Vec<Value> = projects.iter().map(project_json).collect();
    Ok(Json(json!({ "projects": projects })))
}

async fn list_project_activity(State(state): State<AppState>) -> ApiResult {
    let busy: HashSet<String> = state.chat.busy_sessions().await.into_iter().collect();
    tokio::task::spawn_blocking(move || -> Result<Json<Value>> {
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
            .map(|summary| {
                let active_agents = active_agents.get(&summary.project_id).copied().unwrap_or(0);
                json!({
                    "projectId": summary.project_id,
                    "activeAgents": active_agents,
                    "totalAgents": summary.total_agents,
                    "runningExperiments": summary.running_experiments,
                    "totalExperiments": summary.total_experiments,
                    "lastMessageAt": summary.last_message_at,
                    "lastActivityAt": summary.last_activity_at,
                })
            })
            .collect::<Vec<_>>();
        Ok(Json(json!({ "activity": activity })))
    })
    .await
    .map_err(|error| ApiError::from(anyhow!("project activity task failed: {error}")))?
    .map_err(ApiError::from)
}

#[derive(Deserialize)]
struct ProjectPathStatusQ {
    path: Option<String>,
}

async fn install_git() -> ApiResult {
    tokio::spawn(local::portable_git::install())
        .await
        .map_err(|error| ApiError::from(anyhow!("Git install task failed: {error}")))?
        .map_err(|error| {
            eprintln!("orx up: Git install failed: {error:#}");
            ApiError(StatusCode::INTERNAL_SERVER_ERROR, format!("{error:#}"))
        })?;
    Ok(Json(json!({})))
}

async fn project_path_status(Query(q): Query<ProjectPathStatusQ>) -> ApiResult {
    tokio::task::spawn_blocking(move || -> Result<Json<Value>> {
        let git_version = local::git::version();
        let Some(path) = q.path.filter(|path| !path.trim().is_empty()) else {
            return Ok(Json(json!({
                "gitVersion": git_version,
                "gitInstallable": cfg!(windows) && git_version.is_none(),
                "resolvedPath": null,
                "exists": null,
                "directory": null,
                "empty": null,
                "initialized": null,
                "gitState": null,
            })));
        };
        let resolved = local::projects::expand_path(&path)?;
        let exists = resolved.exists();
        let directory = resolved.is_dir();
        let empty = if directory {
            Some(std::fs::read_dir(&resolved)?.next().is_none())
        } else {
            None
        };
        let git_state =
            (git_version.is_some() && directory).then(|| local::git::repository_state(&resolved));
        let initialized = git_state.is_some_and(local::git::RepositoryState::is_initialized);
        let github_publication = initialized
            .then(|| local::git::github_publication(&resolved))
            .flatten();
        Ok(Json(json!({
            "gitVersion": git_version,
            "resolvedPath": resolved.to_string_lossy(),
            "exists": exists,
            "directory": directory,
            "empty": empty,
            "initialized": initialized,
            "gitState": git_state.map(local::git::RepositoryState::as_str),
            "githubOwner": github_publication.as_ref().map(|(owner, _)| owner),
            "githubRepo": github_publication.as_ref().map(|(_, repo)| repo),
        })))
    })
    .await
    .map_err(|error| ApiError::from(anyhow!("project path task failed: {error}")))?
    .map_err(bad_request)
}

async fn pick_project_folder() -> ApiResult {
    let path = tokio::task::spawn_blocking(crate::folder_picker::pick_folder)
        .await
        .map_err(|error| ApiError::from(anyhow!("folder picker task failed: {error}")))?
        .map_err(bad_request)?;
    Ok(Json(json!({
        "path": path.map(|path| path.to_string_lossy().into_owned()),
    })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateProjectReq {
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

async fn create_project(
    State(state): State<AppState>,
    Json(req): Json<CreateProjectReq>,
) -> ApiResult {
    reject_if_moving(&state)?;
    let create_admission = state
        .project_lifecycle
        .admit("__project_create__")
        .ok_or_else(|| bad_request("project creation is unavailable"))?;
    reject_if_moving(&state)?;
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
    let _project_admission = state
        .project_lifecycle
        .admit(&project.id)
        .ok_or_else(|| bad_request("project deletion is in progress"))?;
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
    Ok(Json(json!({
        "project": project_json(&project),
        "githubPublicationError": github_publication_error,
    })))
}

async fn get_project(Path(id): Path<String>) -> ApiResult {
    let project = Store::open()?
        .get_local_project(&id)?
        .ok_or_else(|| not_found("project"))?;
    Ok(Json(json!({ "project": project_json(&project) })))
}

async fn create_scratch_project(State(state): State<AppState>) -> ApiResult {
    reject_if_moving(&state)?;
    let _admission = state
        .project_lifecycle
        .admit("__project_create__")
        .ok_or_else(|| bad_request("project creation is unavailable"))?;
    let creation_guard = state.project_creation_lock.clone().lock_owned().await;
    let project = tokio::task::spawn_blocking(move || {
        let _creation_guard = creation_guard;
        local::projects::scratch_project(&Store::open()?)
    })
    .await
    .map_err(|error| anyhow!("project task failed: {error}"))??;
    Ok(Json(json!({ "project": project_json(&project) })))
}

async fn open_project(Path(id): Path<String>) -> ApiResult {
    let store = Store::open()?;
    store.touch_local_project(&id)?;
    let project = store
        .get_local_project(&id)?
        .ok_or_else(|| not_found("project"))?;
    Ok(Json(json!({ "project": project_json(&project) })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateProjectReq {
    name: Option<String>,
    #[serde(default, deserialize_with = "double_option")]
    run_command: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_option")]
    icon: Option<Option<Value>>,
}

fn validate_project_icon(icon: &Value) -> std::result::Result<(), ApiError> {
    let Some(file) = icon.get("file") else {
        return local::agent_profiles::validate_icon(icon).map_err(bad_request);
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
    let fields = icon.as_object().map_or(0, |object| object.len());
    if !image || fields != 1 + usize::from(icon.get("color").is_some()) {
        return Err(bad_request(
            "Choose a PNG, JPEG, GIF, WebP, SVG or ICO image in the project",
        ));
    }
    Ok(())
}

async fn update_project(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<UpdateProjectReq>,
) -> ApiResult {
    reject_if_moving(&state)?;
    let _admission = state
        .project_lifecycle
        .admit(&id)
        .ok_or_else(|| bad_request("project deletion is in progress"))?;
    reject_if_moving(&state)?;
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
    let store = Store::open()?;
    if store.get_local_project(&id)?.is_none() {
        return Err(not_found("project"));
    }
    store.edit_local_project(
        &id,
        name,
        run_command,
        req.icon.as_ref().map(Option::as_ref),
    )?;
    let project = store
        .get_local_project(&id)?
        .ok_or_else(|| not_found("project"))?;
    Ok(Json(json!({ "project": project_json(&project) })))
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct DeleteProjectQuery {
    #[serde(default)]
    pub(super) delete_artifacts: bool,
    #[serde(skip)]
    pub(super) only_unused_scratch: bool,
}

async fn delete_project(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<DeleteProjectQuery>,
) -> ApiResult {
    tokio::spawn(delete_project_inner(state, id, query))
        .await
        .map_err(|error| ApiError::from(anyhow!("project deletion task failed: {error}")))?
}

pub(super) async fn delete_project_inner(
    state: AppState,
    id: String,
    query: DeleteProjectQuery,
) -> ApiResult {
    reject_if_moving(&state)?;
    let _deleting_project = state
        .project_lifecycle
        .begin_delete(&id)
        .ok_or_else(|| bad_request("project has an operation or deletion in progress"))?;
    reject_if_moving(&state)?;
    let store = Store::open()?;
    let project = store
        .get_local_project(&id)?
        .ok_or_else(|| not_found("project"))?;
    if query.only_unused_scratch
        && (!project.is_unnamed_scratch() || !store.list_chat_sessions_by_project(&id)?.is_empty())
    {
        return Ok(Json(json!({ "ok": false })));
    }
    let in_flight: Vec<_> = store
        .list_runs_by_project(&id)?
        .into_iter()
        .filter(|r| !is_terminal(&r.status))
        .collect();
    if !in_flight.is_empty() {
        let mut failures = Vec::new();
        for run in &in_flight {
            if let Err(err) = api_v2::cancel_run(
                run,
                "Cancel requested because the project is being deleted.",
                None,
            )
            .await
            {
                failures.push(format!("{}: {err}", run.id));
            }
        }
        if !failures.is_empty() {
            let requested = in_flight.len() - failures.len();
            return Err(bad_request(format!(
                "{requested} run(s) cancellation requested; cancellation failed for {}",
                failures.join(", ")
            )));
        }
        return Err(bad_request(format!(
            "{} run(s) still in flight — cancellation requested; retry once they stop",
            in_flight.len()
        )));
    }
    let sessions = store.list_chat_sessions_by_project(&id)?;
    let mut _session_deletions = Vec::with_capacity(sessions.len());
    for session in &sessions {
        _session_deletions.push(
            state
                .chat
                .begin_session_delete(&session.id)
                .ok_or_else(|| bad_request("a chat session deletion is already in progress"))?,
        );
    }
    state
        .terminals
        .close_where(|project, _| project == id)
        .await;
    for session in &sessions {
        state.chat.clear_queue(&session.id)?;
        let _ = state.chat.interrupt(&session.id).await;
        state.chat.opencode.kill_session(&session.id).await;
        state.chat.codex.kill_session(&session.id).await;
        state.chat.claude.kill_session(&session.id).await;
        state.chat.acp.stop(&session.id).await;
    }
    let projects = store.list_local_projects()?;
    let artifacts =
        local::files::plan_project_artifact_cleanup(&project, query.delete_artifacts, &projects)?;
    let session_ids = sessions
        .iter()
        .map(|session| session.id.clone())
        .collect::<Vec<_>>();
    let project_id = id.clone();
    tokio::task::spawn_blocking(move || {
        let native_purge = (!session_ids.is_empty()).then_some(|| {
            local::chat::ChatHost::purge_native_history_blocking(&store, &session_ids)
        });
        store.delete_local_project_with(&project_id, native_purge)
    })
    .await
    .map_err(|error| anyhow!("project row deletion task failed: {error}"))??;
    for session in &sessions {
        state.chat.claude.forget_session(&session.id).await;
        local::chat::cleanup_session_transcript_artifacts(&session.id);
        local::chat::cleanup_session_worktree(&project, &session.id);
    }
    let _ = std::fs::remove_dir(local::git::worktrees_root(&id));
    let artifacts_error = match tokio::task::spawn_blocking(move || artifacts.apply()).await {
        Ok(Ok(())) => None,
        Ok(Err(error)) => Some(format!("The project was deleted. {error}")),
        Err(error) => Some(format!(
            "The project was deleted. Artifact cleanup failed: {error}"
        )),
    };
    Ok(Json(
        json!({ "ok": true, "artifactsError": artifacts_error }),
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PrewarmStarterPromptsReq {
    name: String,
    paper_id: Option<String>,
    path: Option<String>,
    locale: Option<String>,
    starter_agent: Option<local::starter::Agent>,
}

async fn prewarm_starter_prompts(Json(req): Json<PrewarmStarterPromptsReq>) -> ApiResult {
    let name = req.name.trim().to_string();
    if name.is_empty() {
        return Err(bad_request("name is required"));
    }
    let paper_id = req
        .paper_id
        .as_deref()
        .map(super::paper::parse_paper_id)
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
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct StarterPromptsQuery {
    profile: Option<String>,
    harness: Option<String>,
    model: Option<String>,
    locale: Option<String>,
}

async fn project_starter_prompts(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<StarterPromptsQuery>,
) -> ApiResult {
    let (project, experiment_count) = tokio::task::spawn_blocking(move || {
        let store = Store::open()?;
        let project = store
            .get_local_project(&id)?
            .ok_or_else(|| not_found("project"))?;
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
        return Ok(Json(json!({ "prompts": [], "blank": false })));
    };
    let locale = q.locale.as_deref().unwrap_or("en");
    let model = selected_chat_model(&state, harness, q.profile.as_deref(), q.model.as_deref())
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
    Ok(Json(json!({ "prompts": prompts, "blank": blank })))
}
