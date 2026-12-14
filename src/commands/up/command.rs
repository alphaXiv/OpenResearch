use axum::extract::{FromRequest, Path, Query, Request, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{on, MethodFilter};
use axum::{Json, Router};
use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::de::value::{Error as ValueError, UnitDeserializer};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::future::Future;

use super::AppState;

pub(super) struct Cx {
    pub(super) state: AppState,
}

#[derive(Clone, Copy, Serialize)]
pub(super) struct Agent {
    pub(super) tool: Option<&'static [&'static str]>,
    pub(super) cli: bool,
}

impl Agent {
    pub(super) const NO: Self = Self {
        tool: None,
        cli: false,
    };
    pub(super) const CLI: Self = Self {
        tool: None,
        cli: true,
    };
}

pub(super) trait Command: 'static {
    const NAME: &'static str;
    const METHOD: Option<Method>;
    const PATH: &'static str;
    const AGENT: Agent = Agent::NO;
    type Path: DeserializeOwned + JsonSchema + Send;
    type Input: DeserializeOwned + JsonSchema + Send;
    type Output: Serialize + JsonSchema;
    type Error: ErrorBody + JsonSchema;
    fn handle(
        cx: Cx,
        path: Self::Path,
        input: Self::Input,
    ) -> impl Future<Output = Result<Self::Output, Self::Error>> + Send;
}

#[derive(Serialize)]
pub(super) struct Descriptor {
    name: &'static str,
    method: Option<String>,
    path: &'static str,
    agent: Agent,
    params: Schema,
    input: Schema,
    output: Schema,
    error: Schema,
}

impl Descriptor {
    fn of<C: Command>(generator: &mut SchemaGenerator) -> Self {
        Self {
            name: C::NAME,
            method: C::METHOD.map(|method| method.to_string()),
            path: C::PATH,
            agent: C::AGENT,
            params: generator.subschema_for::<C::Path>(),
            input: generator.subschema_for::<C::Input>(),
            output: generator.subschema_for::<C::Output>(),
            error: generator.subschema_for::<C::Error>(),
        }
    }
}

fn route<C: Command>(router: Router<AppState>) -> Router<AppState> {
    let Some(filter) = C::METHOD.and_then(|method| MethodFilter::try_from(method).ok()) else {
        return router;
    };
    router.route(
        C::PATH,
        on(
            filter,
            |State(state): State<AppState>, Path(path): Path<C::Path>, request: Request| {
                serve::<C>(Cx { state }, path, request)
            },
        ),
    )
}

async fn serve<C: Command>(cx: Cx, path: C::Path, request: Request) -> Response {
    let read = if matches!(C::METHOD, Some(Method::GET | Method::DELETE)) {
        Query::<C::Input>::try_from_uri(request.uri())
            .map(|Query(input)| input)
            .map_err(IntoResponse::into_response)
    } else {
        Json::<C::Input>::from_request(request, &())
            .await
            .map(|Json(input)| input)
            .map_err(IntoResponse::into_response)
    };
    let input = match read {
        Ok(input) => input,
        Err(rejection) => match C::Input::deserialize(UnitDeserializer::<ValueError>::new()) {
            Ok(unit) => unit,
            Err(_) => return rejection,
        },
    };
    match C::handle(cx, path, input).await {
        Ok(output) => Json(output).into_response(),
        Err(error) => error_response(error.status(), error.detail()),
    }
}

pub(super) trait ErrorBody {
    fn status(&self) -> StatusCode;
    fn detail(self) -> ErrorDetail;
}

#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
pub(super) enum ErrorDetail {
    FileChanged {
        error: String,
        code: FileChangedCode,
        #[serde(rename = "currentVersion")]
        current_version: Option<String>,
        exists: bool,
    },
    Unlisted {
        error: String,
        code: UnlistedCode,
    },
    Unavailable {
        error: String,
        host: Option<String>,
        since: i64,
        contact: &'static str,
    },
    Fields {
        error: String,
        fields: BTreeMap<&'static str, Vec<String>>,
    },
    TooSoon {
        error: String,
        #[serde(rename = "notBefore")]
        not_before: i64,
    },
    Message {
        error: String,
    },
}

#[derive(Serialize, JsonSchema)]
pub(super) enum FileChangedCode {
    #[serde(rename = "fileChanged")]
    FileChanged,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) enum UnlistedCode {
    Unreachable,
    NeedsKey,
    NoModels,
}

pub(super) fn error_response(status: StatusCode, detail: ErrorDetail) -> Response {
    (status, Json(detail)).into_response()
}

macro_rules! commands {
    ($($command:ty),* $(,)?) => {
        pub(super) fn mount(router: Router<AppState>) -> Router<AppState> {
            $(let router = route::<$command>(router);)*
            router
        }

        pub(super) fn describe(generator: &mut SchemaGenerator) -> Vec<Descriptor> {
            let mut commands = vec![$(Descriptor::of::<$command>(generator)),*];
            commands.sort_by_key(|command| command.name);
            commands
        }
    };
}

commands![
    super::AddOpenCodeProvider,
    super::AgentStatus,
    super::AllowClaudeRootFullAccess,
    super::CancelChatProjectMove,
    super::CancelOpenCodeSignIn,
    super::CancelQueuedChat,
    super::ChatActiveRuns,
    super::ChatMessagesList,
    super::ChatReport,
    super::ChatReportModels,
    super::ChatSessionExperiments,
    super::ChatShownRuns,
    super::ChatSubagent,
    super::ChatSubmission,
    super::ChatWorktree,
    super::CheckLocalModel,
    super::CitedChatMessage,
    super::CompactChatSession,
    super::ConnectLocalModel,
    super::CreateAcpHarness,
    super::CreateAgentProfile,
    super::CreateChatSession,
    super::DeleteAcpHarness,
    super::DeleteAgentProfile,
    super::DeleteChatSession,
    super::DiscoverLocalModels,
    super::DismissShownRun,
    super::EditAgent,
    super::ForkChatTurn,
    super::GetChatSession,
    super::HarnessSnapshot,
    super::Health,
    super::ImportNativeChat,
    super::InterruptChat,
    super::ListAcpHarnesses,
    super::ListAcpPresets,
    super::ListChatSessions,
    super::ListHarnesses,
    super::ListLocalModels,
    super::ListNativeChats,
    super::ListOpenCodeIntegrations,
    super::ListOpenCodeProviders,
    super::ListProjects,
    super::MarkChatReportRead,
    super::MoveChatToProject,
    super::OpenCodeSignInStatus,
    super::OpenSideChat,
    super::RecoverChatTurn,
    super::RefreshChatReport,
    super::RemoveFoundProvider,
    super::RemoveLocalModel,
    super::RemoveOpenCodeProvider,
    super::ReplaceOpenCodeKey,
    super::RespondChat,
    super::RetryQueuedChat,
    super::RunShellCommand,
    super::SelectChatBranch,
    super::SendChatMessage,
    super::SendOpenCodeSignInCode,
    super::SetChatConfiguration,
    super::SetChatLimitTimer,
    super::SetChatReportEnabled,
    super::SetChatReportModel,
    super::StartOpenCodeSignIn,
    super::SteerQueuedChat,
    super::StopAndArchiveChat,
    super::StopBackgroundTask,
    super::TakeOverChat,
    super::TestAcpHarness,
    super::UpdateAcpHarness,
    super::UpdateChatSession,
    super::harness_setup::SetupCommands,
    super::model_feed::GetModelFeed,
    super::project_settings::GetChatLitSources,
    super::project_settings::SetChatLitSources,
    super::swarm::AnswerSwarmQuestion,
    super::swarm::ControlSwarm,
    super::swarm::ControlSwarmCheckin,
    super::swarm::CreateSwarm,
    super::swarm::GetSessionSwarm,
    super::swarm::GetSwarm,
    super::swarm::ListProjectSwarms,
    super::swarm::MarkSwarmRead,
    super::swarm::PostSwarmMessage,
    super::swarm::SwitchMemberAgent,
];

fn schema() -> serde_json::Value {
    let mut generator = SchemaGenerator::default();
    let commands = describe(&mut generator);
    let errors = generator.subschema_for::<ErrorDetail>();
    let events = generator.subschema_for::<crate::ui_event::UiEvent>();
    let mut definitions = generator.take_definitions(true);
    definitions.sort_keys();
    serde_json::json!({
        "commands": commands,
        "errors": errors,
        "events": events,
        "$defs": definitions,
    })
}

pub(crate) fn print_schema() -> system::error::Result<()> {
    println!("{}", serde_json::to_string_pretty(&schema())?);
    Ok(())
}
