use super::*;

#[derive(Serialize, schemars::JsonSchema)]
pub(super) struct Instructions {
    content: String,
    version: String,
    path: std::path::PathBuf,
}

impl Instructions {
    fn of(path: std::path::PathBuf, snapshot: chats::instructions::Snapshot) -> Self {
        Self {
            content: snapshot.content,
            version: snapshot.version,
            path,
        }
    }
}

pub(super) struct GetInstructions;

impl command::Command for GetInstructions {
    const NAME: &'static str = "settings.instructions.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/settings/instructions";
    type Path = ();
    type Input = ();
    type Output = Instructions;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(_: command::Cx, (): (), (): ()) -> std::result::Result<Instructions, ApiError> {
        use chats::instructions;
        let path = instructions::path();
        let snapshot = tokio::task::spawn_blocking({
            let path = path.clone();
            move || instructions::read(&path)
        })
        .await
        .map_err(|e| ApiError::from(anyhow!(e)))?
        .map_err(|e| ApiError(StatusCode::UNPROCESSABLE_ENTITY, e.to_string()))?;
        Ok(Instructions::of(path, snapshot))
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct SaveInstructionsReq {
    content: String,
    base_version: String,
}

pub(super) struct SaveInstructions;

impl command::Command for SaveInstructions {
    const NAME: &'static str = "settings.instructions.save";
    const METHOD: Option<Method> = Some(Method::PUT);
    const PATH: &'static str = "/api/settings/instructions";
    type Path = ();
    type Input = SaveInstructionsReq;
    type Output = Instructions;
    type Error = SaveFileError;
    type Cx = command::Cx;

    async fn handle(
        _: command::Cx,
        (): (),
        req: SaveInstructionsReq,
    ) -> std::result::Result<Instructions, SaveFileError> {
        use chats::instructions;
        let path = instructions::path();
        let written = tokio::task::spawn_blocking({
            let path = path.clone();
            move || instructions::write(&path, &req.content, &req.base_version)
        })
        .await
        .map_err(|e| ApiError::from(anyhow!(e)))?
        .map_err(|e| ApiError(StatusCode::UNPROCESSABLE_ENTITY, format!("{e:#}")))?;
        match written {
            Ok(saved) => Ok(Instructions::of(path, saved)),
            Err(current) => Err(SaveFileError::Changed {
                error: "Your OpenResearch instructions changed since you opened them. Your edits are kept; review the saved version before saving again.",
                current_version: Some(current.version),
                exists: current.exists,
            }),
        }
    }
}
