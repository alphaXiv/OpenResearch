use axum::extract::{FromRequest, Path, Query, Request, State};
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{on, MethodFilter};
use axum::{Json, Router};
use futures::future::BoxFuture;
use schemars::generate::SchemaSettings;
use schemars::{Schema, SchemaGenerator};
use serde::de::value::{Error as ValueError, UnitDeserializer};
use serde::{Deserialize, Serialize};

use super::AppState;
pub(crate) use api::{
    error_response, Agent, Command, ErrorBody, ErrorDetail, FileChangedCode, SwarmToolAccess,
};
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
}

impl From<Cx> for chats::commands::Cx {
    fn from(cx: Cx) -> Self {
        Self {
            chat: cx.state.chat.clone(),
            swarm_coordinator: cx.state.swarm_coordinator.clone(),
            agent: cx.agent,
            app: std::sync::Arc::new(cx.state),
        }
    }
}

#[async_trait::async_trait]
impl chats::commands::App for AppState {
    async fn catalog(&self) -> serde_json::Value {
        super::harnesses_payload(self, &super::HarnessQuery::default()).await
    }

    fn reject_if_moving(&self) -> Result<(), super::ApiError> {
        super::reject_if_moving(self)
    }

    fn reject_if_stopping(&self) -> Result<(), super::ApiError> {
        super::reject_if_stopping(self)
    }

    fn admit_project(&self, project_id: &str) -> Result<Box<dyn Send>, super::ApiError> {
        Ok(Box::new(AppState::admit_project(self, project_id)?))
    }

    async fn scratch_lock(&self) -> tokio::sync::OwnedMutexGuard<()> {
        self.project_creation_lock.clone().lock_owned().await
    }

    async fn delete_unused_scratch(&self, project: store::LocalProject) {
        let query = super::DeleteProjectQuery {
            delete_artifacts: true,
            only_unused_scratch: true,
        };
        match super::delete_project_inner(self.clone(), project.id.clone(), query).await {
            Ok(deleted) if !deleted.ok => {}
            Ok(deleted) => {
                if let Some(Some(error)) = &deleted.artifacts_error {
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
    }

    fn lit_sources(&self, names: Vec<String>) -> system::error::Result<Vec<String>> {
        super::project_settings::lit_sources(names)
    }
}

impl From<Cx> for agents::commands::Cx {
    fn from(cx: Cx) -> Self {
        Self {
            agent: cx.state.agent.clone(),
            opencode_signins: cx.state.opencode_signins.clone(),
            app: std::sync::Arc::new(cx.state),
        }
    }
}

#[async_trait::async_trait]
impl agents::commands::App for AppState {
    async fn catalog(&self, query: &agents::commands::HarnessQuery) -> serde_json::Value {
        super::harnesses_payload(self, query).await
    }

    async fn cached_catalog(&self) -> Option<serde_json::Value> {
        self.harnesses
            .lock()
            .await
            .as_ref()
            .map(|(_, payload)| payload.clone())
    }

    async fn forget_catalog(&self) {
        *self.harnesses.lock().await = None;
    }

    fn catalog_changed(&self) {
        self.events
            .emit(crate::ui_event::UiEvent::HarnessCatalog {});
    }

    async fn recheck_opencode(&self) {
        super::recheck_opencode(self).await
    }

    fn reject_if_moving(&self) -> Result<(), super::ApiError> {
        super::reject_if_moving(self)
    }

    fn hidden_agents(&self) -> system::error::Result<Vec<String>> {
        Ok(store::Store::open()?.ui_state()?.hidden_agents)
    }

    fn chat_agents_used(&self) -> system::error::Result<Vec<(String, Option<String>)>> {
        store::Store::open()?.chat_agents_used()
    }

    async fn remove_harness_install(&self, id: String) -> Result<(), super::ApiError> {
        super::remove_harness_install(self.clone(), id).await
    }

    fn model_feed(&self) -> system::error::Result<agents::commands::model_feed::ModelFeed> {
        super::model_feed::FEED.read()
    }

    fn usage_changed(&self) {
        self.events.emit(crate::ui_event::UiEvent::UsageChanged {});
    }

    fn lift_usage_limit(&self, harness: &str, profile: Option<&str>) {
        self.chat.lift_usage_limit((harness, profile));
    }

    fn record_antigravity_invocation(
        &self,
        payload: &serde_json::Value,
        execution_id: Option<&str>,
    ) -> system::error::Result<()> {
        crate::commands::mcp::record_post_invocation(&store::Store::open()?, payload, execution_id)
    }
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

fn route<C: Command>(router: Router<AppState>) -> Router<AppState>
where
    C::Cx: From<Cx>,
{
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

async fn serve<C: Command>(cx: Cx, path: C::Path, request: Request) -> Response
where
    C::Cx: From<Cx>,
{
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
    match C::handle(cx.into(), path, input).await {
        Ok(output) => match C::status(&output) {
            StatusCode::NO_CONTENT => StatusCode::NO_CONTENT.into_response(),
            status => (status, Json(output)).into_response(),
        },
        Err(error) => error_response(error.status(), error.detail()),
    }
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

fn call<C: Command>(cx: Cx, args: serde_json::Value) -> BoxFuture<'static, Result<String, String>>
where
    C::Cx: From<Cx>,
{
    Box::pin(answer::<C>(cx, args))
}

async fn answer<C: Command>(cx: Cx, args: serde_json::Value) -> Result<String, String>
where
    C::Cx: From<Cx>,
{
    let path = C::Path::deserialize(UnitDeserializer::<ValueError>::new())
        .map_err(|error| error.to_string())?;
    let input = serde_json::from_value::<C::Input>(args).map_err(|error| error.to_string())?;
    match C::handle(cx.into(), path, input).await {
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
    agents::commands::RemoveHarnessInstall,
    super::EffectiveLitSources,
    super::MoveDataDir,
    super::CloseProjectTerminal,
    super::api_v2::Abandon,
    super::compute_settings::AddComputeHost,
    agents::commands::opencode::AddOpenCodeProvider,
    super::compute_settings::AddOpenResearchSshKey,
    super::compute_settings::AddRemoteHost,
    agents::commands::AgentStatus,
    agents::commands::AllowClaudeRootFullAccess,
    super::AlphaXivFolders,
    super::AlphaXivMe,
    super::AlphaXivPapers,
    chats::commands::swarm::AnswerSwarmQuestion,
    super::ApplyUpdate,
    super::runs::ArchiveExperiment,
    chats::commands::CancelChatProjectMove,
    agents::commands::opencode::CancelOpenCodeSignIn,
    chats::commands::CancelQueuedChat,
    super::runs::CancelRun,
    chats::commands::ChatActiveRuns,
    chats::commands::ChatMessagesList,
    chats::commands::ChatReport,
    chats::commands::ChatReportModels,
    chats::commands::ChatSessionExperiments,
    chats::commands::ChatShownRuns,
    chats::commands::ChatSubagent,
    chats::commands::ChatSubmission,
    chats::commands::ChatWorktree,
    agents::commands::models::CheckLocalModel,
    super::api_v2::ChooseFlag,
    chats::commands::CitedChatMessage,
    super::api_v2::Cleanup,
    super::usage::ClearUsageLimit,
    chats::commands::CompactChatSession,
    super::CompileProjectLatex,
    super::CompleteOnboarding,
    super::api_v2::Compute,
    super::runs::ComputeBackends,
    super::compute_settings::ConfigureBackend,
    agents::commands::models::ConnectLocalModel,
    chats::commands::swarm::ControlSwarm,
    chats::commands::swarm::ControlSwarmCheckin,
    agents::commands::acp::CreateAcpHarness,
    agents::commands::profiles::CreateAgentProfile,
    chats::commands::CreateChatSession,
    super::runs::CreateExperiment,
    super::CreateProject,
    super::compute_settings::CreateRemoteSession,
    super::api_v2::CreateRun,
    super::CreateScratchProject,
    chats::commands::swarm::CreateSwarm,
    agents::commands::acp::DeleteAcpHarness,
    agents::commands::profiles::DeleteAgentProfile,
    super::DeleteArtifact,
    chats::commands::DeleteChatSession,
    super::DeleteEnvVar,
    super::runs::DeleteExperiment,
    super::DeleteLatexTemplate,
    super::DeleteOverleafSession,
    super::DeleteOverleafToken,
    super::DeleteProject,
    super::DeleteUserSkill,
    super::DisableProjectGithub,
    super::compute_settings::DisconnectRemoteSession,
    agents::commands::models::DiscoverLocalModels,
    super::announcement::DismissAnnouncement,
    chats::commands::DismissShownRun,
    agents::commands::profiles::EditAgent,
    super::EnableProjectGithub,
    super::api_v2::Estimate,
    super::runs::ExperimentCommitDiff,
    super::runs::ExperimentCommits,
    super::runs::ExperimentDiff,
    super::api_v2::ExperimentStatus,
    super::FileManager,
    chats::commands::ForkChatTurn,
    super::GetAbsoluteFile,
    super::announcement::GetAnnouncement,
    super::GetBugReportSettings,
    super::GetBuildNotes,
    chats::commands::GetChatLitSources,
    chats::commands::GetChatSession,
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
    agents::commands::model_feed::GetModelFeed,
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
    chats::commands::swarm::GetSessionSwarm,
    super::GetSkill,
    super::compute_settings::GetSlurmSettings,
    super::compute_settings::GetSshConfig,
    super::compute_settings::GetSshSettings,
    chats::commands::swarm::GetSwarm,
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
    agents::commands::HarnessSnapshot,
    super::Health,
    super::api_v2::Hosts,
    chats::commands::ImportNativeChat,
    super::ImportOverleafSession,
    super::InitializeProjectGit,
    super::InstallCli,
    super::InstallGit,
    chats::commands::InterruptChat,
    super::LatexEngine,
    super::LinkOverleaf,
    agents::commands::acp::ListAcpHarnesses,
    agents::commands::acp::ListAcpPresets,
    super::ListArtifacts,
    chats::commands::ListChatSessions,
    super::runs::ListExperiments,
    agents::commands::ListHarnesses,
    super::runs::ListInstances,
    super::ListLatexTemplates,
    agents::commands::models::ListLocalModels,
    chats::commands::ListNativeChats,
    agents::commands::opencode::ListOpenCodeIntegrations,
    agents::commands::opencode::ListOpenCodeProviders,
    super::ListProjectActivity,
    super::runs::ListProjectRuns,
    chats::commands::swarm::ListProjectSwarms,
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
    chats::commands::MarkChatReportRead,
    chats::commands::swarm::MarkSwarmRead,
    super::api_v2::Milestone,
    chats::commands::MoveChatToProject,
    agents::commands::opencode::OpenCodeSignInStatus,
    super::OpenProject,
    super::OpenProjectFile,
    chats::commands::OpenSideChat,
    super::OverleafRemoteStatus,
    super::PickProjectFolder,
    chats::commands::swarm::PostSwarmMessage,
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
    agents::commands::usage::RecordAntigravityInvocation,
    super::RecordUiEvent,
    chats::commands::RecoverChatTurn,
    chats::commands::RefreshChatReport,
    super::usage::RefreshUsage,
    super::compute_settings::RemoveComputeHost,
    agents::commands::opencode::RemoveFoundProvider,
    agents::commands::models::RemoveLocalModel,
    agents::commands::opencode::RemoveOpenCodeProvider,
    super::compute_settings::RemoveRemoteHost,
    agents::commands::opencode::ReplaceOpenCodeKey,
    agents::commands::usage::ResetUsage,
    super::ResolvePaper,
    chats::commands::RespondChat,
    super::RestartAfterUpdate,
    super::api_v2::RetryHost,
    chats::commands::RetryQueuedChat,
    super::RevealArtifactFile,
    super::RevealProjectFile,
    super::api_v2::Revise,
    super::runs::RunDiff,
    super::runs::RunEngineSettings,
    super::api_v2::RunLog,
    super::runs::RunLogs,
    chats::commands::RunShellCommand,
    super::runs::RunTensorboard,
    super::compute_settings::SaveSshConfig,
    super::compute_settings::SaveSshDefault,
    super::compute_settings::SaveSshSettings,
    super::search::Search,
    super::SearchPapers,
    chats::commands::SelectChatBranch,
    chats::commands::SendChatMessage,
    agents::commands::opencode::SendOpenCodeSignInCode,
    super::SetAutoUpdate,
    super::SetBugReportSettings,
    chats::commands::SetChatConfiguration,
    chats::commands::SetChatLimitTimer,
    chats::commands::SetChatLitSources,
    chats::commands::SetChatReportEnabled,
    chats::commands::SetChatReportModel,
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
    agents::commands::setup::SetupCommands,
    super::compute_settings::SlurmPreflightCheck,
    super::compute_settings::SshMasterStatus,
    super::compute_settings::SshPreflightCheck,
    super::runs::SshServiceActiveRuns,
    agents::commands::opencode::StartOpenCodeSignIn,
    super::StartOverleafLive,
    chats::commands::SteerQueuedChat,
    chats::commands::StopAndArchiveChat,
    chats::commands::StopBackgroundTask,
    super::StopOverleafLive,
    chats::commands::swarm::SwitchMemberAgent,
    super::SyncOverleaf,
    chats::commands::TakeOverChat,
    agents::commands::acp::TestAcpHarness,
    super::compute_settings::TrackioMetrics,
    super::compute_settings::TrackioPreflight,
    super::compute_settings::TrackioProjectRuns,
    super::compute_settings::TrackioRunMetrics,
    super::UnlinkOverleaf,
    agents::commands::acp::UpdateAcpHarness,
    chats::commands::UpdateChatSession,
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
    chats::commands::tools::Models,
    chats::commands::tools::Delegate,
    chats::commands::tools::Subscribe,
    chats::commands::tools::Unsubscribe,
    chats::commands::tools::Wait,
    chats::commands::tools::Status,
    chats::commands::tools::Read,
    chats::commands::tools::Chats,
    chats::commands::tools::Send,
    chats::commands::tools::Answer,
    chats::commands::tools::RequestEnv,
    chats::commands::tools::Cancel,
    chats::commands::tools::MemberSwarmRead,
    chats::commands::tools::SwarmPost,
    chats::commands::tools::SwarmReply,
    chats::commands::tools::SwarmStatus,
    chats::commands::tools::MemberSwarmWho,
    chats::commands::tools::MemberSwarmAsk,
    chats::commands::tools::MemberQuestionDedupe,
    chats::commands::tools::CompanionSwarmRead,
    chats::commands::tools::CompanionSwarmWho,
    chats::commands::tools::SwarmSteer,
    chats::commands::tools::SwarmSwapModel,
    chats::commands::tools::CompanionSwarmAsk,
    chats::commands::tools::QuestionDismiss,
    chats::commands::tools::MemberSwarmQuestions,
    chats::commands::tools::CompanionSwarmQuestions,
    chats::commands::tools::TriageQuestion,
    chats::commands::tools::CompanionQuestionDedupe,
    chats::commands::tools::ObserverSwarmRead,
    chats::commands::tools::ObserverSwarmWho,
    chats::commands::tools::ObserverSwarmQuestions,
    chats::commands::tools::ProposeSwarm,
    chats::commands::tools::ProposeInstructions,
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
