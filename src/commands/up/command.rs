use axum::extract::{FromRequest, Path, Query, Request, State};
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{on, MethodFilter};
use axum::{Json, Router};
use futures::future::BoxFuture;
use schemars::generate::SchemaSettings;
use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::de::value::{Error as ValueError, UnitDeserializer};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::future::Future;

use super::agent_tools::SwarmToolAccess;
use super::AppState;
use store::StoredChatSession;

pub(crate) struct Cx {
    pub(super) state: AppState,
    headers: HeaderMap,
    agent: Option<StoredChatSession>,
}

impl Cx {
    pub(super) fn for_agent(state: AppState, agent: StoredChatSession) -> Self {
        Self {
            state,
            headers: HeaderMap::new(),
            agent: Some(agent),
        }
    }

    pub(super) fn caller(&self) -> Result<super::caller::Caller, super::ApiError> {
        super::caller::Caller::from_headers(&self.headers)
    }

    pub(super) fn agent(&self) -> Result<&StoredChatSession, super::ApiError> {
        self.agent
            .as_ref()
            .ok_or_else(|| super::ApiError(StatusCode::UNAUTHORIZED, "unknown agent token".into()))
    }
}

#[derive(Clone, Copy, Serialize)]
pub(crate) struct Agent {
    pub(super) tool: Option<Tool>,
    pub(super) cli: bool,
}

#[derive(Clone, Copy, Serialize)]
pub(crate) struct Tool {
    name: &'static str,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    aliases: &'static [&'static str],
    access: &'static [SwarmToolAccess],
}

impl Tool {
    fn answers(&self, name: &str) -> bool {
        self.name == name || self.aliases.contains(&name)
    }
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

    pub(super) const fn tool(
        name: &'static str,
        aliases: &'static [&'static str],
        access: &'static [SwarmToolAccess],
    ) -> Self {
        Self {
            tool: Some(Tool {
                name,
                aliases,
                access,
            }),
            cli: false,
        }
    }
}

pub(crate) trait Command: 'static {
    const NAME: &'static str;
    const METHOD: Option<Method>;
    const PATH: &'static str;
    const AGENT: Agent = Agent::NO;
    const QUERY: bool = false;
    type Path: DeserializeOwned + JsonSchema + Send;
    type Input: DeserializeOwned + JsonSchema + Send;
    type Output: Serialize + JsonSchema;
    type Error: ErrorBody + JsonSchema;
    fn status(_: &Self::Output) -> StatusCode {
        StatusCode::OK
    }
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
                let headers = request.headers().clone();
                let cx = Cx {
                    state,
                    headers,
                    agent: None,
                };
                serve::<C>(cx, path, request)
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
        Ok(output) => match C::status(&output) {
            StatusCode::NO_CONTENT => StatusCode::NO_CONTENT.into_response(),
            status => (status, Json(output)).into_response(),
        },
        Err(error) => error_response(error.status(), error.detail()),
    }
}

pub(crate) trait ErrorBody {
    fn status(&self) -> StatusCode;
    fn detail(self) -> ErrorDetail;
}

#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
pub(crate) enum ErrorDetail {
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
pub(crate) enum FileChangedCode {
    #[serde(rename = "fileChanged")]
    FileChanged,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) enum UnlistedCode {
    Unreachable,
    NeedsKey,
    NoModels,
}

impl ErrorDetail {
    fn message(self) -> String {
        match self {
            Self::FileChanged { error, .. }
            | Self::Unlisted { error, .. }
            | Self::Unavailable { error, .. }
            | Self::Fields { error, .. }
            | Self::TooSoon { error, .. }
            | Self::Message { error } => error,
        }
    }
}

pub(super) fn error_response(status: StatusCode, detail: ErrorDetail) -> Response {
    (status, Json(detail)).into_response()
}

fn tool_entry<C: Command>(access: SwarmToolAccess) -> Option<serde_json::Value> {
    let tool = C::AGENT.tool.filter(|tool| tool.access.contains(&access))?;
    let settings = SchemaSettings::draft2020_12().with(|settings| {
        settings.inline_subschemas = true;
        settings.meta_schema = None;
    });
    let mut schema = settings
        .into_generator()
        .into_root_schema_for::<C::Input>()
        .to_value();
    let object = schema.as_object_mut()?;
    object.remove("title");
    let description = object.remove("description").unwrap_or_default();
    agent_schema(&mut schema);
    Some(serde_json::json!({
        "name": tool.name,
        "description": description,
        "inputSchema": schema,
    }))
}

fn agent_schema(schema: &mut serde_json::Value) {
    use serde_json::Value;
    match schema {
        Value::Array(items) => items.iter_mut().for_each(agent_schema),
        Value::Object(object) => {
            if let Some(Value::String(format)) = object.remove("format") {
                if format.starts_with("uint") && object.get("minimum") == Some(&Value::from(0)) {
                    object.remove("minimum");
                }
            }
            let required: Vec<Value> = object
                .get("required")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if let Some(Value::Object(properties)) = object.get_mut("properties") {
                for (name, property) in properties.iter_mut() {
                    let nullable = property
                        .as_object_mut()
                        .and_then(|property| property.remove("x-nullable"))
                        .is_some();
                    if nullable || required.contains(&Value::from(name.as_str())) {
                        continue;
                    }
                    if let Some(Value::Array(types)) = property.get_mut("type") {
                        types.retain(|kind| kind != "null");
                        if let [only] = types.as_slice() {
                            property["type"] = only.clone();
                        }
                    }
                }
            }
            for key in ["maxItems", "maximum", "minimum", "enum", "type"] {
                if let Some(value) = object.shift_remove(key) {
                    object.shift_insert(0, key.to_owned(), value);
                }
            }
            if object
                .get("items")
                .is_some_and(|items| items.get("type") == Some(&Value::from("object")))
            {
                if let Some(items) = object.shift_remove("items") {
                    object.insert("items".to_owned(), items);
                }
            }
            object.values_mut().for_each(agent_schema);
        }
        _ => {}
    }
}

type ToolCall = fn(Cx, serde_json::Value) -> BoxFuture<'static, Result<String, String>>;

fn call<C: Command>(cx: Cx, args: serde_json::Value) -> BoxFuture<'static, Result<String, String>> {
    Box::pin(answer::<C>(cx, args))
}

async fn answer<C: Command>(cx: Cx, args: serde_json::Value) -> Result<String, String> {
    let path = C::Path::deserialize(UnitDeserializer::<ValueError>::new())
        .map_err(|error| error.to_string())?;
    let input = serde_json::from_value::<C::Input>(args).map_err(|error| error.to_string())?;
    match C::handle(cx, path, input).await {
        Ok(output) => match serde_json::to_value(output) {
            Ok(serde_json::Value::String(text)) => Ok(text),
            Ok(other) => Ok(other.to_string()),
            Err(error) => Err(error.to_string()),
        },
        Err(error) => Err(error.detail().message()),
    }
}

macro_rules! commands {
    ($($command:ty),* $(,)? ; tools: $($tool:ty),* $(,)?) => {
        pub(super) fn mount(router: Router<AppState>) -> Router<AppState> {
            $(let router = route::<$command>(router);)*
            router
        }

        pub(super) fn describe(generator: &mut SchemaGenerator) -> Vec<Descriptor> {
            let mut commands = vec![
                $(Descriptor::of::<$command>(generator),)*
            ];
            commands.sort_by_key(|command| command.name);
            commands
        }

        pub(super) fn tools(access: SwarmToolAccess) -> Vec<serde_json::Value> {
            [$(tool_entry::<$tool>(access)),*].into_iter().flatten().collect()
        }

        pub(super) async fn call_tool(
            cx: Cx,
            name: &str,
            access: SwarmToolAccess,
            args: serde_json::Value,
        ) -> Option<Result<String, String>> {
            let tools = [$(<$tool>::AGENT.tool),*];
            let calls: [ToolCall; [$(stringify!($tool)),*].len()] = [$(call::<$tool>),*];
            let answers = |exact: bool| {
                tools.iter().rposition(|tool| {
                    tool.is_some_and(|tool| tool.answers(name) && (!exact || tool.access.contains(&access)))
                })
            };
            let chosen = answers(true).or_else(|| answers(false))?;
            Some(calls[chosen](cx, args).await)
        }
    };
}

commands![
    super::system_metrics::GetSystemMetrics,
    super::gpus::ComputeGpus,
    super::api_v2::PendingWork,
    super::StopHeadlessIfIdle,
    super::QuitAppWindow,
    super::AppWindowState,
    super::SaveInstructions,
    super::GetInstructions,
    super::RemoveHarnessInstall,
    super::EffectiveLitSources,
    super::MoveDataDir,
    super::CloseProjectTerminal,
    super::api_v2::Abandon,
    super::compute_settings::AddComputeHost,
    super::AddOpenCodeProvider,
    super::compute_settings::AddOpenResearchSshKey,
    super::compute_settings::AddRemoteHost,
    super::AgentStatus,
    super::AllowClaudeRootFullAccess,
    super::AlphaXivFolders,
    super::AlphaXivMe,
    super::AlphaXivPapers,
    super::swarm::AnswerSwarmQuestion,
    super::ApplyUpdate,
    super::runs::ArchiveExperiment,
    super::CancelChatProjectMove,
    super::CancelOpenCodeSignIn,
    super::CancelQueuedChat,
    super::runs::CancelRun,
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
    super::api_v2::ChooseFlag,
    super::CitedChatMessage,
    super::api_v2::Cleanup,
    super::usage::ClearUsageLimit,
    super::CompactChatSession,
    super::CompileProjectLatex,
    super::CompleteOnboarding,
    super::api_v2::Compute,
    super::runs::ComputeBackends,
    super::compute_settings::ConfigureBackend,
    super::ConnectLocalModel,
    super::swarm::ControlSwarm,
    super::swarm::ControlSwarmCheckin,
    super::CreateAcpHarness,
    super::CreateAgentProfile,
    super::CreateChatSession,
    super::runs::CreateExperiment,
    super::CreateProject,
    super::compute_settings::CreateRemoteSession,
    super::api_v2::CreateRun,
    super::CreateScratchProject,
    super::swarm::CreateSwarm,
    super::DeleteAcpHarness,
    super::DeleteAgentProfile,
    super::DeleteArtifact,
    super::DeleteChatSession,
    super::DeleteEnvVar,
    super::runs::DeleteExperiment,
    super::DeleteLatexTemplate,
    super::DeleteOverleafSession,
    super::DeleteOverleafToken,
    super::DeleteProject,
    super::DeleteUserSkill,
    super::DisableProjectGithub,
    super::compute_settings::DisconnectRemoteSession,
    super::DiscoverLocalModels,
    super::announcement::DismissAnnouncement,
    super::DismissShownRun,
    super::EditAgent,
    super::EnableProjectGithub,
    super::api_v2::Estimate,
    super::runs::ExperimentCommitDiff,
    super::runs::ExperimentCommits,
    super::runs::ExperimentDiff,
    super::api_v2::ExperimentStatus,
    super::FileManager,
    super::ForkChatTurn,
    super::GetAbsoluteFile,
    super::announcement::GetAnnouncement,
    super::GetBugReportSettings,
    super::GetBuildNotes,
    super::project_settings::GetChatLitSources,
    super::GetChatSession,
    super::compute_settings::GetComputeSettings,
    super::GetDataDir,
    super::GetEnvSettings,
    super::runs::GetExperiment,
    super::GetGitSettings,
    super::compute_settings::GetHfSettings,
    super::compute_settings::GetK8sSettings,
    super::GetLitSources,
    super::compute_settings::GetLocalSettings,
    super::compute_settings::GetModalSettings,
    super::model_feed::GetModelFeed,
    super::compute_settings::GetOpenResearchAccount,
    super::compute_settings::GetOpenResearchSettings,
    super::GetOperation,
    super::GetOverleafLink,
    super::GetOverleafSettings,
    super::GetProfile,
    super::GetProject,
    super::GetProjectDefaults,
    super::GetProjectFile,
    super::GetProjectLink,
    super::project_settings::GetProjectSettings,
    super::GetProjectUiState,
    super::network::GetPublicNetwork,
    super::GetPublishedProject,
    super::compute_settings::GetRaySettings,
    super::compute_settings::GetRemoteSession,
    super::runs::GetRun,
    super::swarm::GetSessionSwarm,
    super::GetSkill,
    super::compute_settings::GetSlurmSettings,
    super::compute_settings::GetSshConfig,
    super::compute_settings::GetSshSettings,
    super::swarm::GetSwarm,
    super::GetTelemetrySettings,
    super::compute_settings::GetTinkerSettings,
    super::GetUiState,
    super::GetUpdateStatus,
    super::usage::GetUsage,
    super::GetUserSkill,
    super::compute_settings::GetVercelScopes,
    super::compute_settings::GetVercelSettings,
    super::GithubAccount,
    super::GithubOrganizations,
    super::GithubProjectRepoPreview,
    super::GithubRepoAccess,
    super::HarnessSnapshot,
    super::Health,
    super::api_v2::Hosts,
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
    super::runs::ListExperiments,
    super::ListHarnesses,
    super::runs::ListInstances,
    super::ListLatexTemplates,
    super::ListLocalModels,
    super::ListNativeChats,
    super::ListOpenCodeIntegrations,
    super::ListOpenCodeProviders,
    super::ListProjectActivity,
    super::runs::ListProjectRuns,
    super::swarm::ListProjectSwarms,
    super::ListProjects,
    super::compute_settings::ListRemoteHosts,
    super::compute_settings::ListRemoteSessions,
    super::api_v2::ListRuns,
    super::ListSkills,
    super::ListUserSkills,
    super::compute_settings::LogoutOpenResearch,
    super::api_v2::Look,
    super::ManageArtifactFile,
    super::ManageProjectFile,
    super::MarkChatReportRead,
    super::swarm::MarkSwarmRead,
    super::api_v2::Milestone,
    super::MoveChatToProject,
    super::OpenCodeSignInStatus,
    super::OpenProject,
    super::OpenProjectFile,
    super::OpenSideChat,
    super::OverleafRemoteStatus,
    super::PickProjectFolder,
    super::swarm::PostSwarmMessage,
    super::PrewarmStarterPrompts,
    super::ProjectCodeTree,
    super::ProjectGitStatus,
    super::ProjectPathStatus,
    super::ProjectStarterPrompts,
    super::ProjectWorkingTree,
    super::PushProjectGithub,
    super::compute_settings::RayPreflightCheck,
    super::api_v2::ReadLog,
    super::compute_settings::ReconnectRemoteSession,
    super::usage::RecordAntigravityInvocation,
    super::RecordUiEvent,
    super::RecoverChatTurn,
    super::RefreshChatReport,
    super::usage::RefreshUsage,
    super::compute_settings::RemoveComputeHost,
    super::RemoveFoundProvider,
    super::RemoveLocalModel,
    super::RemoveOpenCodeProvider,
    super::compute_settings::RemoveRemoteHost,
    super::ReplaceOpenCodeKey,
    super::usage::ResetUsage,
    super::ResolvePaper,
    super::RespondChat,
    super::RestartAfterUpdate,
    super::api_v2::RetryHost,
    super::RetryQueuedChat,
    super::RevealArtifactFile,
    super::RevealProjectFile,
    super::api_v2::Revise,
    super::runs::RunDiff,
    super::runs::RunEngineSettings,
    super::api_v2::RunLog,
    super::runs::RunLogs,
    super::RunShellCommand,
    super::runs::RunTensorboard,
    super::compute_settings::SaveSshConfig,
    super::compute_settings::SaveSshDefault,
    super::compute_settings::SaveSshSettings,
    super::search::Search,
    super::SearchPapers,
    super::SelectChatBranch,
    super::SendChatMessage,
    super::SendOpenCodeSignInCode,
    super::SetAutoUpdate,
    super::SetBugReportSettings,
    super::SetChatConfiguration,
    super::SetChatLimitTimer,
    super::project_settings::SetChatLitSources,
    super::SetChatReportEnabled,
    super::SetChatReportModel,
    super::compute_settings::SetComputeDefault,
    super::SetDashboardLocale,
    super::SetDataDir,
    super::SetEnvVar,
    super::SetGitSettings,
    super::compute_settings::SetHfNamespace,
    super::compute_settings::SetHfToken,
    super::compute_settings::SetK8sSettings,
    super::SetLitSources,
    super::compute_settings::SetModalToken,
    super::SetOverleafSession,
    super::SetOverleafToken,
    super::SetProfile,
    super::SetProjectDefaults,
    super::SetProjectUiState,
    super::compute_settings::SetRaySettings,
    super::runs::SetRunEngine,
    super::compute_settings::SetSlurmSettings,
    super::SetTelemetrySettings,
    super::compute_settings::SetTinkerKey,
    super::SetUiState,
    super::SetUpdateChannel,
    super::compute_settings::SetVercel,
    super::harness_setup::SetupCommands,
    super::compute_settings::SlurmPreflightCheck,
    super::compute_settings::SshMasterStatus,
    super::compute_settings::SshPreflightCheck,
    super::runs::SshServiceActiveRuns,
    super::StartOpenCodeSignIn,
    super::StartOverleafLive,
    super::SteerQueuedChat,
    super::StopAndArchiveChat,
    super::StopBackgroundTask,
    super::StopOverleafLive,
    super::swarm::SwitchMemberAgent,
    super::SyncOverleaf,
    super::TakeOverChat,
    super::TestAcpHarness,
    super::compute_settings::TrackioMetrics,
    super::compute_settings::TrackioPreflight,
    super::compute_settings::TrackioProjectRuns,
    super::compute_settings::TrackioRunMetrics,
    super::UnlinkOverleaf,
    super::UpdateAcpHarness,
    super::UpdateChatSession,
    super::runs::UpdateExperiment,
    super::UpdateProject,
    super::project_settings::UpdateProjectSettings,
    super::compute_settings::UpdateRemoteHost,
    super::compute_settings::UpdateRemoteSession,
    super::UpdateUserSkill,
    super::UploadLatexTemplate,
    super::UploadUserSkill,
    super::ValidateDataDir,
    super::api_v2::Wake,
    super::WriteProjectFile,
    ;
    tools:
    super::agent_tools::Models,
    super::agent_tools::Delegate,
    super::agent_tools::Subscribe,
    super::agent_tools::Unsubscribe,
    super::agent_tools::Wait,
    super::agent_tools::Status,
    super::agent_tools::Read,
    super::agent_tools::Chats,
    super::agent_tools::Send,
    super::agent_tools::Answer,
    super::agent_tools::RequestEnv,
    super::agent_tools::Cancel,
    super::agent_tools::MemberSwarmRead,
    super::agent_tools::SwarmPost,
    super::agent_tools::SwarmReply,
    super::agent_tools::SwarmStatus,
    super::agent_tools::MemberSwarmWho,
    super::agent_tools::MemberSwarmAsk,
    super::agent_tools::MemberQuestionDedupe,
    super::agent_tools::CompanionSwarmRead,
    super::agent_tools::CompanionSwarmWho,
    super::agent_tools::SwarmSteer,
    super::agent_tools::SwarmSwapModel,
    super::agent_tools::CompanionSwarmAsk,
    super::agent_tools::QuestionDismiss,
    super::agent_tools::MemberSwarmQuestions,
    super::agent_tools::CompanionSwarmQuestions,
    super::agent_tools::TriageQuestion,
    super::agent_tools::CompanionQuestionDedupe,
    super::agent_tools::ObserverSwarmRead,
    super::agent_tools::ObserverSwarmWho,
    super::agent_tools::ObserverSwarmQuestions,
    super::agent_tools::ProposeSwarm,
    super::agent_tools::ProposeInstructions,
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
