use crate::ui_event::{UiEvent, UiEvents};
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

use std::sync::Arc;

use super::Server;
pub(crate) use api::{error_response, Agent, Command, ErrorBody, ErrorDetail, SwarmToolAccess};
use remote::events::frames::{ClientFrame, ServerFrame};
use store::StoredChatSession;

pub(crate) struct Cx {
    pub(super) state: Server,
    headers: HeaderMap,
    agent: Option<StoredChatSession>,
}

impl Cx {
    pub(super) fn for_agent(state: Server, agent: StoredChatSession) -> Self {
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
        let state = cx.state;
        let wiring = Arc::new(chats_wiring(state.clone()));
        let chat = state.chat.clone();
        let catalog = state.harnesses.clone();
        Self::new(chat, Arc::new(state), catalog, wiring, cx.agent)
    }
}

impl From<Cx> for account::commands::Cx {
    fn from(_: Cx) -> Self {
        Self
    }
}

impl From<Cx> for projects::routes::Cx {
    fn from(cx: Cx) -> Self {
        let state = cx.state;
        Self {
            catalog: state.harnesses.clone(),
            wiring: Arc::new(projects_wiring(
                state.chat.clone(),
                state.turns.clone(),
                state.events.clone(),
            )),
            creation: state.lifecycle.project_creation_lock.clone(),
            publications: state.lifecycle.publication_locks.clone(),
            host: Arc::new(state),
        }
    }
}

impl From<Cx> for agents::commands::Cx {
    fn from(cx: Cx) -> Self {
        let state = cx.state;
        Self {
            catalog: state.harnesses.clone(),
            sign_ins: state.sign_ins.clone(),
            wiring: Arc::new(agents_wiring(state.clone())),
            host: Arc::new(state),
        }
    }
}

impl From<Cx> for runs::commands::Cx {
    fn from(cx: Cx) -> Self {
        let chat = cx.caller().map(|caller| caller.chat_session_id);
        let state = cx.state;
        let runs = state.runs.runs.clone();
        let wiring = Arc::new(runs_wiring(
            state.chat.clone(),
            state.turns.clone(),
            state.runs.clone(),
        ));
        Self::new(runs, Arc::new(state), wiring, chat)
    }
}

impl From<Cx> for compute::commands::Cx {
    fn from(cx: Cx) -> Self {
        Self {
            wiring: cx.state.compute.clone(),
            remote_sessions: cx.state.remote_sessions.clone(),
            headers: cx.headers,
        }
    }
}

fn chats_wiring(state: Server) -> chats::commands::Wiring {
    chats::commands::Wiring {
        scratch: state.lifecycle.project_creation_lock.clone(),
        delete_unused_scratch: Box::new(move |project| {
            let state = state.clone();
            Box::pin(async move {
                let query = super::DeleteProjectQuery {
                    delete_artifacts: true,
                    only_unused_scratch: true,
                };
                match super::delete_project_inner(state, project.id.clone(), query).await {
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
            })
        }),
        lit_sources: super::lit_sources,
    }
}

fn projects_wiring(
    chat: Arc<chats::Chats>,
    turns: Arc<turns::Turns>,
    events: UiEvents,
) -> projects::routes::Wiring {
    projects::routes::Wiring {
        owners: crate::OWNERS,
        busy_sessions: Box::new(move || {
            let turns = turns.clone();
            Box::pin(async move { turns.busy().await })
        }),
        while_idle: Box::new(move |session_ids, f| {
            let chat = chat.clone();
            Box::pin(async move { chat.while_idle(session_ids, f).await })
        }),
        warm_starter: Box::new(chats::text::warm_starter),
        pick_folder: crate::folder_picker::pick_folder,
        lit_sources: super::lit_sources,
        live_events: Arc::new(move |event| {
            events.emit(match event {
                projects::paper::LiveEvent::Status { key, status } => {
                    UiEvent::OverleafLive { key, status }
                }
                projects::paper::LiveEvent::Pulled {
                    key,
                    project_id,
                    session_id,
                    paths,
                } => UiEvent::OverleafPulled {
                    key,
                    project_id,
                    session_id,
                    paths,
                },
            })
        }),
    }
}

fn agents_wiring(state: Server) -> agents::commands::Wiring {
    let chat = state.chat.clone();
    agents::commands::Wiring {
        remove_install: Box::new(move |id| {
            Box::pin(super::remove_harness_install(state.clone(), id))
        }),
        lift_usage_limit: Box::new(move |harness, profile| {
            if let Err(error) = chat.usage_limit(chats::LimitChange::Clear {
                account: (harness, profile),
                model: None,
            }) {
                eprintln!("orx up: could not clear {harness}'s usage limit: {error:#}");
            }
        }),
        record_antigravity_invocation: |payload, execution_id| {
            crate::commands::mcp::record_post_invocation(
                &store::Store::open()?,
                payload,
                execution_id,
            )
        },
        chat_agents_used: chats::Chats::agents_used,
    }
}

fn runs_wiring(
    chat: Arc<chats::Chats>,
    turns: Arc<turns::Turns>,
    api: Arc<super::api_v2::Api>,
) -> runs::commands::Wiring {
    runs::commands::Wiring::new(
        Box::new(move |experiment, args| {
            let api = api.clone();
            Box::pin(async move { api.launch(&experiment, args).await })
        }),
        Box::new(move |session| {
            let chat = chat.clone();
            Box::pin(async move {
                chat.emit_session(session).await;
            })
        }),
        Box::new(move |chats| {
            let turns = turns.clone();
            Box::pin(async move {
                for chat in &chats {
                    turns.lift_hold(chat);
                }
            })
        }),
        crate::local::demo::run_label,
        crate::commands::exp_estimate::estimate,
    )
}

pub(super) fn compute_wiring(
    runs: Arc<std::sync::OnceLock<std::sync::Weak<runs::Runs>>>,
) -> compute::commands::Wiring {
    let bound = move || {
        runs.get()
            .and_then(std::sync::Weak::upgrade)
            .ok_or_else(|| system::error::anyhow!("Run engine is not initialized"))
    };
    let states = bound.clone();
    compute::commands::Wiring {
        check_caller: |headers| super::caller::Caller::from_headers(headers).map(drop),
        project_compute: |headers, project_id| {
            super::compute_settings::requested_project_compute(
                &super::caller::Caller::from_headers(headers)?,
                project_id,
            )
        },
        set_project_compute: |headers, project_id, target| {
            super::compute_settings::set_project_compute(
                &super::caller::Caller::from_headers(headers)?,
                project_id,
                target,
            )
        },
        host_target: Box::new(move |host, slurm| bound()?.host_target(host, slurm)),
        host_states: Box::new(move |host| Ok(states()?.host_states(host))),
        openresearch_settings: || {
            Box::pin(super::openresearch_settings::openresearch_settings_value())
        },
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

fn route<C: Command>(router: Router<Server>) -> Router<Server>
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
            |State(state): State<Server>, Path(path): Path<C::Path>, request: Request| {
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
        pub(super) fn mount(router: Router<Server>) -> Router<Server> {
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
    runs::commands::usage::GetSystemMetrics,
    runs::commands::usage::GetComputeUsage,
    runs::commands::usage::GetComputeGpus,
    super::api_v2::PendingWork,
    super::app_window::StopHeadlessIfIdle,
    super::app_window::QuitAppWindow,
    super::app_window::AppWindowState,
    super::instructions::SaveInstructions,
    super::instructions::GetInstructions,
    agents::commands::RemoveHarnessInstall,
    super::lit_sources::EffectiveLitSources,
    super::data_dir::MoveDataDir,
    super::project_terminal::CloseProjectTerminal,
    runs::commands::engine::Abandon,
    compute::commands::AddComputeHost,
    agents::commands::opencode::AddOpenCodeProvider,
    super::env_vars::AddOpenCodeProviderFromEnv,
    super::openresearch_settings::AddOpenResearchSshKey,
    compute::commands::workspaces::AddRemoteHost,
    agents::commands::AgentStatus,
    agents::commands::AllowClaudeRootFullAccess,
    account::commands::alphaxiv::AlphaXivFolders,
    account::commands::alphaxiv::AlphaXivMe,
    account::commands::alphaxiv::AlphaXivPapers,
    chats::commands::swarm::AnswerSwarmQuestion,
    super::self_update::ApplyUpdate,
    runs::commands::ArchiveExperiment,
    chats::commands::CancelChatProjectMove,
    agents::commands::opencode::CancelOpenCodeSignIn,
    chats::commands::CancelQueuedChat,
    runs::commands::CancelRun,
    chats::commands::ChatActiveRuns,
    chats::commands::ChatMessagesList,
    chats::commands::ChatSessionExperiments,
    chats::commands::ChatShownRuns,
    chats::commands::ChatSubagent,
    chats::commands::ChatSubmission,
    chats::commands::ChatWorktree,
    agents::commands::models::CheckLocalModel,
    runs::commands::engine::ChooseFlag,
    chats::commands::CitedChatMessage,
    runs::commands::engine::Cleanup,
    super::usage::ClearUsageLimit,
    chats::commands::CompactChatSession,
    projects::routes::latex::CompileProjectLatex,
    super::onboarding::CompleteOnboarding,
    runs::commands::engine::Compute,
    compute::commands::ComputeBackends,
    compute::commands::ConfigureBackend,
    agents::commands::models::ConnectLocalModel,
    chats::commands::swarm::ControlSwarm,
    chats::commands::swarm::ControlSwarmCheckin,
    agents::commands::acp::CreateAcpHarness,
    agents::commands::profiles::CreateAgentProfile,
    chats::commands::CreateChatSession,
    runs::commands::CreateExperiment,
    projects::routes::CreateProject,
    compute::commands::workspaces::CreateRemoteSession,
    runs::commands::engine::CreateRun,
    projects::routes::CreateScratchProject,
    chats::commands::swarm::CreateSwarm,
    agents::commands::acp::DeleteAcpHarness,
    agents::commands::profiles::DeleteAgentProfile,
    projects::routes::files::DeleteArtifact,
    chats::commands::DeleteChatSession,
    super::env_vars::DeleteEnvVar,
    runs::commands::DeleteExperiment,
    projects::routes::skills::DeleteLatexTemplate,
    projects::routes::latex::DeleteOverleafSession,
    projects::routes::latex::DeleteOverleafToken,
    super::delete_project::DeleteProject,
    projects::routes::skills::DeleteUserSkill,
    projects::routes::git::DisableProjectGithub,
    compute::commands::workspaces::DisconnectRemoteSession,
    agents::commands::models::DiscoverLocalModels,
    account::commands::announcement::DismissAnnouncement,
    chats::commands::DismissShownRun,
    agents::commands::profiles::EditAgent,
    chats::commands::EditQueuedChat,
    projects::routes::git::EnableProjectGithub,
    runs::commands::engine::Estimate,
    runs::commands::ExperimentCommitDiff,
    runs::commands::ExperimentCommits,
    runs::commands::ExperimentDiff,
    runs::commands::engine::ExperimentStatus,
    super::app_window::FileManager,
    chats::commands::ForkChatTurn,
    projects::routes::files::GetAbsoluteFile,
    account::commands::announcement::GetAnnouncement,
    super::telemetry_settings::GetBugReportSettings,
    account::commands::GetBuildNotes,
    chats::commands::GetChatLitSources,
    chats::commands::GetChatSession,
    compute::commands::GetComputeSettings,
    super::data_dir::GetDataDir,
    super::env_vars::GetEnvSettings,
    runs::commands::GetExperiment,
    super::git_settings::GetGitSettings,
    compute::commands::GetHfSettings,
    compute::commands::GetK8sSettings,
    super::lit_sources::GetLitSources,
    compute::commands::GetLocalSettings,
    compute::commands::GetModalSettings,
    agents::commands::model_feed::GetModelFeed,
    account::commands::GetOpenResearchAccount,
    super::openresearch_settings::GetOpenResearchSettings,
    super::publish::GetOperation,
    projects::routes::latex::GetOverleafLink,
    projects::routes::latex::GetOverleafSettings,
    super::onboarding::GetProfile,
    projects::routes::GetProject,
    super::git_settings::GetProjectDefaults,
    projects::routes::files::GetProjectFile,
    super::publish::GetProjectLink,
    projects::routes::settings::GetProjectSettings,
    super::ui_state::GetProjectUiState,
    super::network::GetPublicNetwork,
    super::publish::GetPublishedProject,
    compute::commands::GetRaySettings,
    compute::commands::workspaces::GetRemoteSession,
    runs::commands::GetRun,
    chats::commands::swarm::GetSessionSwarm,
    projects::routes::skills::GetSkill,
    compute::commands::GetSlurmSettings,
    compute::commands::GetSshConfig,
    compute::commands::GetSshSettings,
    chats::commands::swarm::GetSwarm,
    super::telemetry_settings::GetTelemetrySettings,
    compute::commands::GetTinkerSettings,
    super::ui_state::GetUiState,
    super::self_update::GetUpdateStatus,
    super::usage::GetUsage,
    projects::routes::skills::GetUserSkill,
    compute::commands::GetVercelScopes,
    compute::commands::GetVercelSettings,
    projects::routes::git::GithubAccount,
    projects::routes::git::GithubOrganizations,
    projects::routes::git::GithubProjectRepoPreview,
    projects::routes::git::GithubRepoAccess,
    agents::commands::HarnessSnapshot,
    super::Health,
    runs::commands::engine::Hosts,
    chats::commands::ImportNativeChat,
    projects::routes::latex::ImportOverleafSession,
    projects::routes::git::InitializeProjectGit,
    super::install_cli::InstallCli,
    projects::routes::InstallGit,
    chats::commands::InterruptChat,
    chats::commands::ResumeChat,
    projects::routes::latex::LatexEngine,
    projects::routes::latex::LinkOverleaf,
    agents::commands::acp::ListAcpHarnesses,
    agents::commands::acp::ListAcpPresets,
    projects::routes::files::ListArtifacts,
    chats::commands::ListChatSessions,
    runs::commands::ListExperiments,
    agents::commands::ListHarnesses,
    runs::commands::ListInstances,
    projects::routes::skills::ListLatexTemplates,
    agents::commands::models::ListLocalModels,
    chats::commands::ListNativeChats,
    agents::commands::opencode::ListOpenCodeIntegrations,
    agents::commands::opencode::ListOpenCodeProviders,
    projects::routes::ListProjectActivity,
    runs::commands::ListProjectRuns,
    chats::commands::swarm::ListProjectSwarms,
    projects::routes::ListProjects,
    compute::commands::workspaces::ListRemoteHosts,
    compute::commands::workspaces::ListRemoteSessions,
    runs::commands::engine::ListRuns,
    projects::routes::skills::ListSkills,
    projects::routes::skills::ListUserSkills,
    account::commands::LogoutOpenResearch,
    runs::commands::engine::Look,
    projects::routes::files::ManageArtifactFile,
    projects::routes::files::ManageProjectFile,
    chats::commands::swarm::MarkSwarmRead,
    chats::commands::EndResearch,
    chats::commands::MoveChatToProject,
    agents::commands::opencode::OpenCodeSignInStatus,
    projects::routes::OpenProject,
    projects::routes::files::OpenProjectFile,
    chats::commands::OpenSideChat,
    projects::routes::latex::OverleafRemoteStatus,
    projects::routes::PickProjectFolder,
    chats::commands::swarm::PostSwarmMessage,
    super::starter_prompts::PrewarmStarterPrompts,
    projects::routes::files::ProjectCodeTree,
    projects::routes::git::ProjectGitStatus,
    projects::routes::ProjectPathStatus,
    super::starter_prompts::ProjectStarterPrompts,
    projects::routes::files::ProjectWorkingTree,
    projects::routes::git::PushProjectGithub,
    compute::commands::RayPreflightCheck,
    runs::commands::engine::ReadLog,
    compute::commands::workspaces::ReconnectRemoteSession,
    agents::commands::usage::RecordAntigravityInvocation,
    super::telemetry_settings::RecordUiEvent,
    chats::commands::RecoverChatTurn,
    super::usage::RefreshUsage,
    compute::commands::RemoveComputeHost,
    agents::commands::opencode::RemoveFoundProvider,
    agents::commands::models::RemoveLocalModel,
    agents::commands::opencode::RemoveOpenCodeProvider,
    compute::commands::workspaces::RemoveRemoteHost,
    agents::commands::opencode::ReplaceOpenCodeKey,
    agents::commands::usage::ResetUsage,
    account::commands::papers::ResolvePaper,
    chats::commands::RespondChat,
    super::self_update::RestartAfterUpdate,
    runs::commands::engine::RetryHost,
    chats::commands::RetryQueuedChat,
    projects::routes::files::RevealArtifactFile,
    projects::routes::files::RevealProjectFile,
    runs::commands::engine::Revise,
    runs::commands::RunDiff,
    runs::commands::RunEngineSettings,
    runs::commands::engine::RunLog,
    runs::commands::RunLogs,
    chats::commands::RunShellCommand,
    runs::commands::RunTensorboard,
    agents::commands::acp::SaveAcpKey,
    compute::commands::SaveSshConfig,
    compute::commands::SaveSshDefault,
    compute::commands::SaveSshSettings,
    chats::commands::Search,
    account::commands::papers::SearchPapers,
    chats::commands::SelectChatBranch,
    chats::commands::SendChatMessage,
    agents::commands::opencode::SendOpenCodeSignInCode,
    agents::commands::profiles::SetAgentProfileKey,
    super::env_vars::SetAgentProfileKeyFromEnv,
    super::self_update::SetAutoUpdate,
    super::telemetry_settings::SetBugReportSettings,
    chats::commands::SetChatConfiguration,
    chats::commands::SetChatLimitTimer,
    chats::commands::SetChatLitSources,
    compute::commands::SetComputeDefault,
    super::ui_state::SetDashboardLocale,
    super::data_dir::SetDataDir,
    super::env_vars::SetEnvVar,
    super::git_settings::SetGitSettings,
    compute::commands::SetHfNamespace,
    compute::commands::SetHfToken,
    compute::commands::SetK8sSettings,
    super::lit_sources::SetLitSources,
    compute::commands::SetModalToken,
    projects::routes::latex::SetOverleafSession,
    projects::routes::latex::SetOverleafToken,
    super::onboarding::SetProfile,
    super::git_settings::SetProjectDefaults,
    super::ui_state::SetProjectUiState,
    compute::commands::SetRaySettings,
    runs::commands::SetRunEngine,
    compute::commands::SetSlurmSettings,
    super::telemetry_settings::SetTelemetrySettings,
    compute::commands::SetTinkerKey,
    super::ui_state::SetUiState,
    super::self_update::SetUpdateChannel,
    compute::commands::SetVercel,
    agents::commands::setup::SetupCommands,
    compute::commands::SlurmPreflightCheck,
    compute::commands::SshMasterStatus,
    compute::commands::SshPreflightCheck,
    runs::commands::SshServiceActiveRuns,
    agents::commands::opencode::StartOpenCodeSignIn,
    projects::routes::latex::StartOverleafLive,
    chats::commands::StartResearch,
    chats::commands::SteerQueuedChat,
    chats::commands::StopAndArchiveChat,
    chats::commands::StopBackgroundTask,
    chats::commands::StopResearch,
    projects::routes::latex::StopOverleafLive,
    chats::commands::swarm::SwitchMemberAgent,
    projects::routes::latex::SyncOverleaf,
    chats::commands::TakeOverChat,
    agents::commands::acp::TestAcpHarness,
    super::trackio::TrackioMetrics,
    super::trackio::TrackioPreflight,
    super::trackio::TrackioProjectRuns,
    super::trackio::TrackioRunMetrics,
    projects::routes::latex::UnlinkOverleaf,
    agents::commands::acp::UpdateAcpHarness,
    chats::commands::UpdateChatSession,
    runs::commands::UpdateExperiment,
    projects::routes::UpdateProject,
    projects::routes::settings::UpdateProjectSettings,
    compute::commands::workspaces::UpdateRemoteHost,
    projects::routes::skills::UpdateUserSkill,
    projects::routes::skills::UploadLatexTemplate,
    projects::routes::skills::UploadUserSkill,
    super::data_dir::ValidateDataDir,
    runs::commands::engine::Wake,
    projects::routes::files::WriteArtifactFile,
    projects::routes::files::WriteProjectFile,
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

fn gateway_outputs(session: &schemars::Schema) -> [(&'static str, serde_json::Value); 7] {
    let string = serde_json::json!({ "type": "string" });
    let count = serde_json::json!({ "type": "integer" });
    let channel = serde_json::json!({ "enum": ["production", "development"] });
    let session = serde_json::json!(session);
    [
        (
            "/_orx/runtime",
            serde_json::json!({ "oneOf": [
                {
                    "type": "object",
                    "properties": {
                        "kind": { "const": "local" },
                        "version": string,
                        "buildChannel": channel,
                    },
                    "required": ["kind", "version", "buildChannel"],
                },
                {
                    "type": "object",
                    "properties": {
                        "kind": { "const": "ssh" },
                        "version": string,
                        "buildChannel": channel,
                        "session": session,
                    },
                    "required": ["kind", "version", "buildChannel", "session"],
                },
            ] }),
        ),
        ("/_orx/install", session.clone()),
        ("/_orx/update", session.clone()),
        ("/_orx/reconnect", session.clone()),
        ("/_orx/start-host", session.clone()),
        ("/_orx/disconnect", session),
        (
            "/_orx/stop-host",
            serde_json::json!({
                "type": "object",
                "properties": {
                    "instanceId": string,
                    "activeTurnCount": count,
                    "queuedMessageCount": count,
                    "pendingPermissionCount": count,
                    "activeRunCount": count,
                    "attachmentCount": count,
                },
                "required": [
                    "instanceId",
                    "activeTurnCount",
                    "queuedMessageCount",
                    "pendingPermissionCount",
                    "activeRunCount",
                    "attachmentCount",
                ],
            }),
        ),
    ]
}

fn describe_routes(
    generator: &mut SchemaGenerator,
) -> system::error::Result<Vec<serde_json::Value>> {
    let operation = super::publish::operation_schema(generator);
    let session = generator.subschema_for::<remote::gateway::RemoteSessionInfo>();
    let mut outputs = std::collections::BTreeMap::from([
        (
            "/api/chat/attachments",
            generator.subschema_for::<chats::wire::UploadedAttachment>(),
        ),
        ("/api/projects/import", operation.clone()),
        ("/api/projects/{id}/publish", operation),
    ]);
    let gateway = gateway_outputs(&session)
        .into_iter()
        .map(|(path, output)| serde_json::json!({ "path": path, "output": output }));
    let routes = super::frozen::dashboard_route_paths()?
        .into_iter()
        .map(|path| match outputs.remove(path.as_str()) {
            Some(output) => serde_json::json!({ "path": path, "output": output }),
            None => serde_json::json!({ "path": path }),
        })
        .chain(gateway)
        .collect();
    if let Some(path) = outputs.keys().next() {
        system::error::bail!("{path} has a described response but no router mounts it");
    }
    Ok(routes)
}

fn schema() -> system::error::Result<serde_json::Value> {
    let mut generator = SchemaGenerator::default();
    let commands = describe(&mut generator);
    let errors = generator.subschema_for::<ErrorDetail>();
    let events = generator.subschema_for::<crate::ui_event::UiEvent>();
    let client_frames = generator.subschema_for::<ClientFrame>();
    let server_frames = generator.subschema_for::<ServerFrame>();
    let routes = describe_routes(&mut generator)?;
    let mut definitions = generator.take_definitions(true);
    definitions.sort_keys();
    Ok(serde_json::json!({
        "protocol": remote::gateway::DASHBOARD_PROTOCOL,
        "restartRefused": remote::host::RESTART_REFUSED,
        "apiPrefix": super::frozen::API_PREFIX,
        "routes": routes,
        "commands": commands,
        "errors": errors,
        "events": events,
        "clientFrames": client_frames,
        "serverFrames": server_frames,
        "$defs": definitions,
    }))
}

pub(crate) fn print_schema() -> system::error::Result<()> {
    println!("{}", serde_json::to_string_pretty(&schema()?)?);
    Ok(())
}
