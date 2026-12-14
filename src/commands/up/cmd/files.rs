use super::{Command, Cx, Method};
use crate::commands::up::{not_found, ApiError};
use crate::error::Result;
pub(crate) use orx_projects::commands::files::*;

commands!(
    WorkingTree,
    CodeTree,
    Get,
    Write,
    Manage,
    Open,
    Reveal,
    CompileLatex,
    LatexEngine,
    OverleafLink,
    LinkOverleaf,
    UnlinkOverleaf,
    SyncOverleaf,
    OverleafStatus,
    OverleafSettings,
    SetOverleafToken,
    DeleteOverleafToken,
    SetOverleafSession,
    DeleteOverleafSession,
    ImportOverleafSession,
    StartOverleafLive,
    StopOverleafLive,
    Absolute,
    ListArtifacts,
    ManageArtifact,
    DeleteArtifact,
    RevealArtifact,
    CloseTerminal,
);

pub(crate) struct CloseTerminal;

impl Command for CloseTerminal {
    const NAME: &'static str = "terminals.close";
    const METHOD: Method = Method::Delete;
    const PATH: &'static str = "/api/projects/{id}/terminals/{terminal_id}";
    type Cx = Cx;
    type Path = (String, String);
    type Input = ();
    type Output = Done;
    type Error = ApiError;

    async fn handle(
        cx: Cx,
        (project_id, terminal_id): (String, String),
        (): (),
    ) -> Result<Done, ApiError> {
        if !cx.app().terminals.close(&project_id, &terminal_id).await {
            return Err(not_found("terminal"));
        }
        Ok(Done { ok: true })
    }
}

