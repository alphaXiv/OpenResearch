use super::*;
use crate::db::AppDb;
use chats::db::ChatsDb;
use projects::db::ProjectsDb;
use runs::db::RunsDb;

#[derive(Default, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct DeleteProjectQuery {
    #[serde(default)]
    pub(super) delete_artifacts: bool,
    #[serde(skip)]
    pub(super) only_unused_scratch: bool,
}

pub(super) struct DeleteProject;

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProjectDeleted {
    pub(super) ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) artifacts_error: Option<Option<String>>,
}

impl command::Command for DeleteProject {
    const NAME: &'static str = "projects.delete";
    const METHOD: Option<Method> = Some(Method::DELETE);
    const PATH: &'static str = "/api/projects/{id}";
    type Path = ProjectIdPath;
    type Input = DeleteProjectQuery;
    type Output = ProjectDeleted;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        cx: command::Cx,
        ProjectIdPath { id }: ProjectIdPath,
        query: DeleteProjectQuery,
    ) -> std::result::Result<ProjectDeleted, ApiError> {
        tokio::spawn(delete_project_inner(cx.state, id, query))
            .await
            .map_err(|error| ApiError::from(anyhow!("project deletion task failed: {error}")))?
    }
}

pub(super) async fn delete_project_inner(
    state: AppState,
    id: String,
    query: DeleteProjectQuery,
) -> std::result::Result<ProjectDeleted, ApiError> {
    reject_if_moving(&state)?;
    let _deleting_project = state
        .project_lifecycle
        .begin_delete(&id)
        .ok_or_else(|| bad_request("project has an operation or deletion in progress"))?;
    reject_if_moving(&state)?;
    let store = Store::open()?;
    let project = ::runs::resolve::resolve_project(&store, &id)?;
    if query.only_unused_scratch
        && (!project.is_unnamed_scratch() || !store.list_chat_sessions_by_project(&id)?.is_empty())
    {
        return Ok(ProjectDeleted {
            ok: false,
            artifacts_error: None,
        });
    }
    let in_flight: Vec<_> = RunsDb(&store)
        .list_runs_by_project(&id)?
        .into_iter()
        .filter(|r| !is_terminal_status(&r.status))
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
        agents::end_session(&session.id, agents::contract::EndReason::Deleted).await;
    }
    let projects = ProjectsDb(&store).list_local_projects()?;
    let artifacts = projects::artifacts::plan_cleanup(&project, query.delete_artifacts, &projects)?;
    let session_ids = sessions
        .iter()
        .map(|session| session.id.clone())
        .collect::<Vec<_>>();
    let swarm_dispatch = chats::swarm::lock_swarm_dispatch().await;
    let mut ending_swarms = Vec::new();
    for swarm in ChatsDb(&store).list_project_swarms(&id)? {
        if matches!(swarm.status.as_str(), "running" | "paused") {
            let members = ChatsDb(&store).list_swarm_members(&swarm.id)?.len();
            ending_swarms.push((swarm.started_at, members));
        }
    }
    let project_id = id.clone();
    tokio::task::spawn_blocking(move || {
        let native_purge = (!session_ids.is_empty())
            .then_some(|| chats::ChatHost::purge_native_history_blocking(&store, &session_ids));
        AppDb(&store).delete_local_project_with(&project_id, native_purge)
    })
    .await
    .map_err(|error| anyhow!("project row deletion task failed: {error}"))??;
    drop(swarm_dispatch);
    for (started_at, members) in ending_swarms {
        account::telemetry::capture(account::telemetry::Event::SwarmEnded {
            reason: "deleted",
            duration_ms: system::now_ms().saturating_sub(started_at),
            members,
        });
    }
    for session in &sessions {
        agents::end_session(&session.id, agents::contract::EndReason::Deleted).await;
        turns::transcript::cleanup_session_transcript_artifacts(&session.id);
        chats::cleanup_session_worktree(&project, &session.id);
    }
    let _ = std::fs::remove_dir(projects::git::worktrees_root(&id));
    let artifacts_error = match tokio::task::spawn_blocking(move || artifacts.apply()).await {
        Ok(Ok(())) => None,
        Ok(Err(error)) => Some(format!("The project was deleted. {error}")),
        Err(error) => Some(format!(
            "The project was deleted. Artifact cleanup failed: {error}"
        )),
    };
    Ok(ProjectDeleted {
        ok: true,
        artifacts_error: Some(artifacts_error),
    })
}
