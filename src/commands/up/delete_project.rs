use super::*;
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
    state: Server,
    id: String,
    query: DeleteProjectQuery,
) -> std::result::Result<ProjectDeleted, ApiError> {
    state.lifecycle.reject_if_moving()?;
    let _deleting_project = state
        .lifecycle
        .projects
        .begin_delete(&id)
        .ok_or_else(|| bad_request("project has an operation or deletion in progress"))?;
    state.lifecycle.reject_if_moving()?;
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
            if let Err(err) = state
                .runs
                .runs
                .cancel(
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
    let projects = ProjectsDb(&store).list_local_projects()?;
    let artifacts = projects::artifacts::plan_cleanup(&project, query.delete_artifacts, &projects)?;
    let terminals = state.terminals.clone();
    let closing = id.clone();
    let leases = state.lifecycle.leases.clone();
    state
        .chat
        .delete_project_chats(
            store,
            &project,
            async move {
                terminals.close_where(|project, _| project == closing).await;
            },
            move |store, project_id, native_purge| {
                chats::db::ChatsDb(store).delete_local_project_with(
                    &leases,
                    project_id,
                    native_purge,
                )
            },
        )
        .await?;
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
