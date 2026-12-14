use axum::extract::{FromRequest, Path, Query, Request, State};
use axum::http::{header, Method, StatusCode};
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
    const QUERY: bool = false;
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
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    query: bool,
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
            query: C::QUERY,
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
    let unit = || C::Input::deserialize(UnitDeserializer::<ValueError>::new());
    let input = if C::QUERY || matches!(C::METHOD, Some(Method::GET | Method::DELETE)) {
        match Query::<C::Input>::try_from_uri(request.uri()) {
            Ok(Query(input)) => input,
            Err(rejection) => match unit() {
                Ok(unit) => unit,
                Err(_) => return rejection.into_response(),
            },
        }
    } else {
        let bodiless = std::any::type_name::<C::Input>() == "()"
            || !request.headers().contains_key(header::CONTENT_TYPE);
        match unit().ok().filter(|_| bodiless) {
            Some(unit) => unit,
            None => match Json::<C::Input>::from_request(request, &()).await {
                Ok(Json(input)) => input,
                Err(rejection) => return rejection.into_response(),
            },
        }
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
    super::AlphaXivFolders,
    super::AlphaXivMe,
    super::AlphaXivPapers,
    super::ApplyUpdate,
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
    super::CompileProjectLatex,
    super::CompleteOnboarding,
    super::ConnectLocalModel,
    super::CreateAcpHarness,
    super::CreateAgentProfile,
    super::CreateChatSession,
    super::CreateProject,
    super::CreateScratchProject,
    super::DeleteAcpHarness,
    super::DeleteAgentProfile,
    super::DeleteArtifact,
    super::DeleteChatSession,
    super::DeleteEnvVar,
    super::DeleteLatexTemplate,
    super::DeleteOverleafSession,
    super::DeleteOverleafToken,
    super::DeleteProject,
    super::DeleteUserSkill,
    super::DisableProjectGithub,
    super::DiscoverLocalModels,
    super::DismissShownRun,
    super::EditAgent,
    super::EnableProjectGithub,
    super::FileManager,
    super::ForkChatTurn,
    super::GetAbsoluteFile,
    super::GetBugReportSettings,
    super::GetBuildNotes,
    super::GetChatSession,
    super::GetDataDir,
    super::GetEnvSettings,
    super::GetGitSettings,
    super::GetLitSources,
    super::GetOperation,
    super::GetOverleafLink,
    super::GetOverleafSettings,
    super::GetProfile,
    super::GetProject,
    super::GetProjectDefaults,
    super::GetProjectFile,
    super::GetProjectLink,
    super::GetProjectUiState,
    super::GetPublishedProject,
    super::GetSkill,
    super::GetTelemetrySettings,
    super::GetUiState,
    super::GetUpdateStatus,
    super::GetUserSkill,
    super::GithubAccount,
    super::GithubOrganizations,
    super::GithubProjectRepoPreview,
    super::GithubRepoAccess,
    super::HarnessSnapshot,
    super::Health,
    super::ImportNativeChat,
    super::ImportOverleafSession,
    super::InitializeProjectGit,
    super::InstallCli,
    super::InstallGit,
    super::InterruptChat,
    super::LatexEngine,
    super::LinkOverleaf,
    super::ListAcpHarnesses,
    super::ListAcpPresets,
    super::ListArtifacts,
    super::ListChatSessions,
    super::ListHarnesses,
    super::ListLatexTemplates,
    super::ListLocalModels,
    super::ListNativeChats,
    super::ListOpenCodeIntegrations,
    super::ListOpenCodeProviders,
    super::ListProjectActivity,
    super::ListProjects,
    super::ListSkills,
    super::ListUserSkills,
    super::ManageArtifactFile,
    super::ManageProjectFile,
    super::MarkChatReportRead,
    super::MoveChatToProject,
    super::OpenCodeSignInStatus,
    super::OpenProject,
    super::OpenProjectFile,
    super::OpenSideChat,
    super::OverleafRemoteStatus,
    super::PickProjectFolder,
    super::PrewarmStarterPrompts,
    super::ProjectCodeTree,
    super::ProjectGitStatus,
    super::ProjectPathStatus,
    super::ProjectStarterPrompts,
    super::ProjectWorkingTree,
    super::PushProjectGithub,
    super::RecordUiEvent,
    super::RecoverChatTurn,
    super::RefreshChatReport,
    super::RemoveFoundProvider,
    super::RemoveLocalModel,
    super::RemoveOpenCodeProvider,
    super::ReplaceOpenCodeKey,
    super::ResolvePaper,
    super::RespondChat,
    super::RestartAfterUpdate,
    super::RetryQueuedChat,
    super::RevealArtifactFile,
    super::RevealProjectFile,
    super::RunShellCommand,
    super::SearchPapers,
    super::SelectChatBranch,
    super::SendChatMessage,
    super::SendOpenCodeSignInCode,
    super::SetAutoUpdate,
    super::SetBugReportSettings,
    super::SetChatConfiguration,
    super::SetChatLimitTimer,
    super::SetChatReportEnabled,
    super::SetChatReportModel,
    super::SetDashboardLocale,
    super::SetDataDir,
    super::SetEnvVar,
    super::SetGitSettings,
    super::SetLitSources,
    super::SetOverleafSession,
    super::SetOverleafToken,
    super::SetProfile,
    super::SetProjectDefaults,
    super::SetProjectUiState,
    super::SetTelemetrySettings,
    super::SetUiState,
    super::SetUpdateChannel,
    super::StartOpenCodeSignIn,
    super::StartOverleafLive,
    super::SteerQueuedChat,
    super::StopAndArchiveChat,
    super::StopBackgroundTask,
    super::StopOverleafLive,
    super::SyncOverleaf,
    super::TakeOverChat,
    super::TestAcpHarness,
    super::UnlinkOverleaf,
    super::UpdateAcpHarness,
    super::UpdateChatSession,
    super::UpdateProject,
    super::UpdateUserSkill,
    super::UploadLatexTemplate,
    super::UploadUserSkill,
    super::ValidateDataDir,
    super::WriteProjectFile,
    super::announcement::DismissAnnouncement,
    super::announcement::GetAnnouncement,
    super::compute_settings::GetOpenResearchAccount,
    super::compute_settings::LogoutOpenResearch,
    super::compute_settings::TrackioMetrics,
    super::compute_settings::TrackioPreflight,
    super::compute_settings::TrackioProjectRuns,
    super::compute_settings::TrackioRunMetrics,
    super::harness_setup::SetupCommands,
    super::model_feed::GetModelFeed,
    super::network::GetPublicNetwork,
    super::project_settings::GetChatLitSources,
    super::project_settings::GetProjectSettings,
    super::project_settings::SetChatLitSources,
    super::project_settings::UpdateProjectSettings,
    super::search::Search,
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
    super::usage::ClearUsageLimit,
    super::usage::GetUsage,
    super::usage::RecordAntigravityInvocation,
    super::usage::RefreshUsage,
    super::usage::ResetUsage,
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
