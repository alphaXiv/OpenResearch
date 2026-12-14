
use super::{Acknowledged, Command, Cx, Method};
use crate::commands::up::{delete_project_inner, reject_if_moving, ApiError, DeleteProjectQuery};
use crate::error::{anyhow, Result};
use crate::local;
use crate::store::{Store, StoreExt};
pub(crate) use orx_chats::commands::chats::*;

commands!(
    List,
    Create,
    Get,
    Update,
    Delete,
    Messages,
    Cited,
    Submission,
    Experiments,
    Subagent,
    Configure,
    Worktree,
    Send,
    TakeOver,
    Shell,
    Move,
    CancelMove,
    Compact,
    Report,
    RefreshReport,
    MarkReportRead,
    SetReportEnabled,
    ReportModels,
    SetReportModel,
    ActiveRuns,
    ShownRuns,
    DismissShownRun,
    NativeList,
    NativeImport,
    RecoverTurn,
    Side,
    Fork,
    Branch,
    Interrupt,
    LimitTimer,
    StopAndArchive,
    StopBackground,
    CancelQueued,
    RetryQueued,
    SteerQueued,
    Respond,
    LitSources,
    SetLitSources,
    Milestone,
    SessionSwarm,
    ProjectSwarms,
    CreateSwarm,
    GetSwarm,
    PostToSwarm,
    MarkSwarmRead,
    ControlSwarm,
    SwitchSwarmMemberAgent,
    SwarmCheckin,
    AnswerSwarmQuestion,
);

pub(crate) struct Delete;

impl Command for Delete {
    const NAME: &'static str = "chats.delete";
    const METHOD: Method = Method::Delete;
    const PATH: &'static str = "/api/chat/sessions/{id}";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = Acknowledged;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, (): ()) -> Result<Acknowledged, ApiError> {
        let state = cx.app().clone();
        reject_if_moving(&state)?;
        let chat = state.chat.clone();
        let store = Store::open()?;
        let scratch = store
            .get_chat_session(&id)?
            .map(|session| store.get_local_project(&session.project_id))
            .transpose()?
            .flatten()
            .filter(local::model::LocalProject::is_unnamed_scratch);
        drop(store);
        tokio::spawn(async move {
            chat.delete_session(&id).await?;
            let Some(project) = scratch else {
                return Ok(());
            };
            let query = DeleteProjectQuery {
                delete_artifacts: true,
                only_unused_scratch: true,
            };
            match delete_project_inner(state, project.id.clone(), query).await {
                Ok(deleted) if !deleted.ok => {}
                Ok(deleted) => {
                    if let Some(Some(error)) = deleted.artifacts_error {
                        eprintln!("orx up: {error}");
                    }
                    if let Err(error) = std::fs::remove_dir_all(&project.repo_path) {
                        eprintln!("orx up: could not remove {}: {error}", project.repo_path);
                    }
                }
                Err(error) => eprintln!(
                    "orx up: kept the scratch project {} after its last chat: {}",
                    project.id, error.1
                ),
            }
            Ok::<_, crate::error::Error>(())
        })
        .await
        .map_err(|error| anyhow!("chat deletion task failed: {error}"))??;
        Ok(OK)
    }
}
