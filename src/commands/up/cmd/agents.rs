use crate::store::StoreExt;
use std::collections::HashSet;

use axum::http::StatusCode;
use base64::Engine as _;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::chats::Acknowledged;
use super::{Command, Cx, ErrorBody, IntoErrorBody, Method, Source};
use crate::commands::up::{
    bad_request, blocking_api, harness_setup, harnesses_payload, not_found, recheck_opencode, reject_if_moving, usage, ApiError, HarnessQuery, OpenCodeError,
};
use crate::error::{anyhow, Result};
use crate::local;
use crate::store::Store;
use crate::ui_event::UiEvent;

commands!(
    Harnesses,
    HarnessSnapshot,
    AllowClaudeRootFullAccess,
    RemoveHarnessInstall,
    SetupCommands,
    AcpHarnesses,
    CreateAcpHarness,
    TestAcpHarness,
    AcpPresets,
    UpdateAcpHarness,
    DeleteAcpHarness,
    EditAgent,
    CreateAgentProfile,
    DeleteAgentProfile,
    AgentStatus,
    LocalModels,
    ConnectLocalModel,
    DiscoverLocalModels,
    CheckLocalModel,
    RemoveLocalModel,
    OpenCodeProviders,
    AddOpenCodeProvider,
    RemoveOpenCodeProvider,
    RemoveFoundProvider,
    ReplaceOpenCodeKey,
    OpenCodeIntegrations,
    StartOpenCodeSignIn,
    OpenCodeSignInStatus,
    CancelOpenCodeSignIn,
    OpenCodeSignInCode,
    Usage,
    RefreshUsage,
    ResetUsage,
    ClearUsageLimit,
    RecordAntigravityInvocation,
    Skills,
    Skill,
    UserSkills,
    UploadUserSkill,
    DeleteUserSkill,
    UserSkill,
    UpdateUserSkill,
    Instructions,
    SaveInstructions,
    LatexTemplates,
    UploadLatexTemplate,
    DeleteLatexTemplate,
);

const OK: Acknowledged = Acknowledged { ok: true };

#[derive(Serialize, Deserialize, JsonSchema)]
pub(crate) struct Done {}

pub(crate) struct Harnesses;

impl Command for Harnesses {
    const NAME: &'static str = "harnesses.list";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/harnesses";
    type Cx = Cx;
    type Path = ();
    type Input = HarnessQuery;
    type Output = Value;
    type Error = ApiError;

    async fn handle(cx: Cx, (): (), q: HarnessQuery) -> Result<Value, ApiError> {
        let mut payload = harnesses_payload(&cx.app().catalog, &q).await;
        let store = Store::open()?;
        let hidden = store.ui_state()?.hidden_agents;
        let used = store.chat_agents_used()?;
        for entry in payload["harnesses"].as_array_mut().into_iter().flatten() {
            entry["off"] = json!(local::model_routes::turned_off(entry, &hidden));
            let profile = entry["profile"]["id"].as_str();
            entry["hasChats"] = json!(used.iter().any(|(harness, used)| entry["id"]
                == harness.as_str()
                && used.as_deref() == profile));
            if entry["id"] == "opencode" && entry["profile"].is_null() {
                entry["offProviders"] = json!(local::model_routes::off_providers(entry, &hidden));
            }
            let harness = entry["id"].as_str().unwrap_or_default().to_string();
            local::model_routes::name_models(&harness, &mut entry["models"]);
            if harness == "claude-code" {
                entry["fullAccessNeedsRootConsent"] = json!(
                    local::harness::claude::full_access()
                        == local::harness::claude::FullAccess::NeedsRootConsent
                );
            }
        }
        Ok(payload)
    }
}

pub(crate) struct HarnessSnapshot;

impl Command for HarnessSnapshot {
    const NAME: &'static str = "harnesses.snapshot";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/harnesses/{id}/snapshot";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = Value;
    type Error = ApiError;

    async fn handle(_: Cx, id: String, (): ()) -> Result<Value, ApiError> {
        let info = local::harness::detect_harness_snapshot(&id)
            .await
            .ok_or_else(|| not_found("harness"))?;
        Ok(json!(info))
    }
}

pub(crate) struct AllowClaudeRootFullAccess;

impl Command for AllowClaudeRootFullAccess {
    const NAME: &'static str = "harnesses.allowClaudeRootFullAccess";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/harnesses/claude-code/root-full-access";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = Done;
    type Error = ApiError;

    async fn handle(cx: Cx, (): (), (): ()) -> Result<Done, ApiError> {
        crate::telemetry::set_claude_root_full_access(true)
            .map_err(|e| anyhow!("could not save the full access confirmation: {e}"))?;
        cx.chat().emit_event(UiEvent::HarnessCatalog {});
        Ok(Done {})
    }
}

pub(crate) struct RemoveHarnessInstall;

impl Command for RemoveHarnessInstall {
    const NAME: &'static str = "harnesses.removeInstall";
    const METHOD: Method = Method::Delete;
    const PATH: &'static str = "/api/harnesses/{id}/install";
    const STATUS: StatusCode = StatusCode::NO_CONTENT;
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = ();
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, (): ()) -> Result<(), ApiError> {
        let state = cx.app();
        local::harness::managed::removable_key(&id).map_err(bad_request)?;
        let _data = state.data_dir_gate.lock().await;
        reject_if_moving(state)?;
        let _setup = local::harness::managed::lock_installations()
            .map_err(|error| ApiError(StatusCode::CONFLICT, error.to_string()))?;
        if !state
            .chat
            .remove_harness_install(Store::open()?, &id, async {
                let result = local::harness::managed::uninstall(&id).await;

                *state.harnesses.lock().await = None;
                state.chat.emit_event(UiEvent::HarnessCatalog {});

                result
            })
            .await?
        {
            return Err(ApiError(
                StatusCode::CONFLICT,
                "Wait for this agent’s running chats to finish or stop them, then remove it again."
                    .into(),
            ));
        }
        Ok(())
    }
}

pub(crate) struct SetupCommands;

impl Command for SetupCommands {
    const NAME: &'static str = "harnesses.setupCommands";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/harnesses/setup/commands";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = harness_setup::SetupCommandsByAgent;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<harness_setup::SetupCommandsByAgent, ApiError> {
        Ok(harness_setup::commands())
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AcpHarnessInput {
    name: String,
    executable: String,
    #[serde(default)]
    arguments: Vec<String>,
}

impl AcpHarnessInput {
    fn definition(self, id: String) -> local::acp::Definition {
        local::acp::Definition {
            id,
            name: self.name,
            executable: self.executable,
            arguments: self.arguments,
            unknown: Default::default(),
        }
    }
}

pub(crate) struct AcpHarnesses;

impl Command for AcpHarnesses {
    const NAME: &'static str = "harnesses.acp";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/harnesses/acp";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = Vec<local::acp::Definition>;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<Vec<local::acp::Definition>, ApiError> {
        Ok(local::acp::definitions())
    }
}

pub(crate) struct CreateAcpHarness;

impl Command for CreateAcpHarness {
    const NAME: &'static str = "harnesses.createAcp";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/harnesses/acp";
    type Cx = Cx;
    type Path = ();
    type Input = AcpHarnessInput;
    type Output = local::acp::Definition;
    type Error = ApiError;

    async fn handle(
        cx: Cx,
        (): (),
        input: AcpHarnessInput,
    ) -> Result<local::acp::Definition, ApiError> {
        let definition = input.definition(format!("acp:{}", uuid::Uuid::new_v4()));
        local::acp::save(definition.clone(), true).map_err(bad_request)?;
        *cx.app().harnesses.lock().await = None;
        Ok(definition)
    }
}

pub(crate) struct TestAcpHarness;

impl Command for TestAcpHarness {
    const NAME: &'static str = "harnesses.testAcp";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/harnesses/acp/test";
    type Cx = Cx;
    type Path = ();
    type Input = AcpHarnessInput;
    type Output = local::acp::TestResult;
    type Error = ApiError;

    async fn handle(
        _: Cx,
        (): (),
        input: AcpHarnessInput,
    ) -> Result<local::acp::TestResult, ApiError> {
        let definition = input.definition(format!("acp:{}", uuid::Uuid::new_v4()));
        let mut result = local::acp::test_connection(&definition)
            .await
            .map_err(bad_request)?;
        result.harness_id = local::acp::registered_definitions()
            .into_iter()
            .find(|registered| local::acp::same_launch(registered, &definition))
            .map(|registered| registered.id);
        Ok(result)
    }
}

pub(crate) struct AcpPresets;

impl Command for AcpPresets {
    const NAME: &'static str = "harnesses.acpPresets";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/harnesses/acp/presets";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = Vec<local::acp::Preset>;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<Vec<local::acp::Preset>, ApiError> {
        Ok(local::acp::presets())
    }
}

pub(crate) struct UpdateAcpHarness;

impl Command for UpdateAcpHarness {
    const NAME: &'static str = "harnesses.updateAcp";
    const METHOD: Method = Method::Put;
    const PATH: &'static str = "/api/harnesses/acp/{id}";
    type Cx = Cx;
    type Path = String;
    type Input = AcpHarnessInput;
    type Output = local::acp::Definition;
    type Error = ApiError;

    async fn handle(
        cx: Cx,
        id: String,
        input: AcpHarnessInput,
    ) -> Result<local::acp::Definition, ApiError> {
        let definition = input.definition(id);
        local::acp::save(definition.clone(), false).map_err(bad_request)?;
        *cx.app().harnesses.lock().await = None;
        Ok(definition)
    }
}

pub(crate) struct DeleteAcpHarness;

impl Command for DeleteAcpHarness {
    const NAME: &'static str = "harnesses.deleteAcp";
    const METHOD: Method = Method::Delete;
    const PATH: &'static str = "/api/harnesses/acp/{id}";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = Acknowledged;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, (): ()) -> Result<Acknowledged, ApiError> {
        local::acp::remove(&id).map_err(bad_request)?;
        *cx.app().harnesses.lock().await = None;
        Ok(OK)
    }
}

pub(crate) struct EditAgent;

impl Command for EditAgent {
    const NAME: &'static str = "agents.edit";
    const METHOD: Method = Method::Patch;
    const PATH: &'static str = "/api/agents/{key}";
    type Cx = Cx;
    type Path = String;
    type Input = local::agent_profiles::Edit;
    type Output = Done;
    type Error = ApiError;

    async fn handle(
        cx: Cx,
        key: String,
        edit: local::agent_profiles::Edit,
    ) -> Result<Done, ApiError> {
        let state = cx.app();
        reject_if_moving(state)?;
        let relabels =
            tokio::task::spawn_blocking(move || local::agent_profiles::edit(&key, &edit))
                .await
                .map_err(|e| anyhow!("Agent update failed: {e}"))?
                .map_err(bad_request)?;
        if relabels {
            recheck_opencode(&state.catalog).await;
        } else {
            state.chat.emit_event(UiEvent::HarnessCatalog {});
        }
        Ok(Done {})
    }
}

#[derive(Deserialize, JsonSchema)]
pub(crate) struct NewAgentProfile {
    harness: String,
    name: String,
    #[serde(default)]
    #[schemars(schema_with = "local::agent_profiles::nullable_agent_icon_schema")]
    icon: Option<Value>,
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub(crate) struct CreatedId {
    pub(crate) id: String,
}

pub(crate) struct CreateAgentProfile;

impl Command for CreateAgentProfile {
    const NAME: &'static str = "agents.createProfile";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/agent-profiles";
    type Cx = Cx;
    type Path = ();
    type Input = NewAgentProfile;
    type Output = CreatedId;
    type Error = ApiError;

    async fn handle(cx: Cx, (): (), req: NewAgentProfile) -> Result<CreatedId, ApiError> {
        let state = cx.app();
        reject_if_moving(state)?;
        let id = tokio::task::spawn_blocking(move || {
            local::agent_profiles::create(&req.harness, &req.name, req.icon)
        })
        .await
        .map_err(|e| anyhow!("Agent account creation failed: {e}"))?
        .map_err(bad_request)?;
        state.chat.emit_event(UiEvent::HarnessCatalog {});
        Ok(CreatedId { id })
    }
}

pub(crate) struct DeleteAgentProfile;

impl Command for DeleteAgentProfile {
    const NAME: &'static str = "agents.deleteProfile";
    const METHOD: Method = Method::Delete;
    const PATH: &'static str = "/api/agent-profiles/{id}";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = Acknowledged;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, (): ()) -> Result<Acknowledged, ApiError> {
        let state = cx.app();
        reject_if_moving(state)?;
        let harness = local::agent_profiles::harness_of(&id)
            .ok_or_else(|| bad_request("Choose an existing agent account"))?;
        if let Ok(env) = local::agent_profiles::login_env(&id) {
            let bin = if harness == "claude-code" {
                local::harness::claude::find_claude()
            } else {
                local::harness::codex::find_codex()
            };
            if let Some(bin) = bin {
                let mut command = crate::process::tokio_command(bin);
                if harness == "claude-code" {
                    command.args(["auth", "logout"]);
                } else {
                    command.arg("logout");
                }
                local::chat::prepare_env(&mut command);
                command
                    .envs(env)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .kill_on_drop(true);
                let _ = tokio::time::timeout(std::time::Duration::from_secs(10), command.status())
                    .await;
            }
        }
        tokio::task::spawn_blocking(move || local::agent_profiles::remove(&id))
            .await
            .map_err(|e| anyhow!("Agent account removal failed: {e}"))?
            .map_err(bad_request)?;
        state.chat.emit_event(UiEvent::HarnessCatalog {});
        Ok(OK)
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub(crate) struct RunningAgents {
    pub(crate) running: bool,
    pub(crate) agents: Vec<Value>,
}

pub(crate) struct AgentStatus;

impl Command for AgentStatus {
    const NAME: &'static str = "agents.status";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/agent/status";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = RunningAgents;
    type Error = ApiError;

    async fn handle(cx: Cx, (): (), (): ()) -> Result<RunningAgents, ApiError> {
        let agents = cx.app().agent.status().await;
        Ok(RunningAgents {
            running: !agents.is_empty(),
            agents: agents.iter().map(|agent| json!(agent)).collect(),
        })
    }
}

async fn require_opencode() -> Result<local::opencode::ResolvedBinary, OpenCodeError> {
    Ok(local::opencode::resolve_binary().await?)
}

pub(crate) struct LocalModels;

impl Command for LocalModels {
    const NAME: &'static str = "localModels.list";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/local-models";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = Vec<local::local_models::Listed>;
    type Error = OpenCodeError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<Vec<local::local_models::Listed>, OpenCodeError> {
        Ok(local::local_models::list()?)
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ConnectedModel {
    pub(crate) model: String,
    pub(crate) created: bool,
}

pub(crate) struct ConnectLocalModel;

impl Command for ConnectLocalModel {
    const NAME: &'static str = "localModels.connect";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/local-models";
    type Cx = Cx;
    type Path = ();
    type Input = local::local_models::Connect;
    type Output = ConnectedModel;
    type Error = OpenCodeError;

    async fn handle(
        cx: Cx,
        (): (),
        req: local::local_models::Connect,
    ) -> Result<ConnectedModel, OpenCodeError> {
        let (model, created) = local::local_models::connect(req)
            .await
            .map_err(|e| bad_request(e.to_string()))?;
        recheck_opencode(&cx.app().catalog).await;
        Ok(ConnectedModel { model, created })
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DiscoveredModels {
    models: Vec<String>,
    owned_by: Option<String>,
}

pub(crate) struct DiscoverLocalModels;

impl Command for DiscoverLocalModels {
    const NAME: &'static str = "localModels.discover";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/local-models/discover";
    type Cx = Cx;
    type Path = ();
    type Input = local::local_models::Probe;
    type Output = DiscoveredModels;
    type Error = OpenCodeError;

    async fn handle(
        _: Cx,
        (): (),
        req: local::local_models::Probe,
    ) -> Result<DiscoveredModels, OpenCodeError> {
        let listing =
            local::local_models::listing(&req)
                .await
                .map_err(
                    |e| match e.downcast_ref::<local::local_models::Unlisted>() {
                        Some(unlisted) => {
                            OpenCodeError::Unlisted(unlisted.code(), unlisted.to_string())
                        }
                        None => bad_request(e.to_string()).into(),
                    },
                )?;
        Ok(DiscoveredModels {
            models: listing.models,
            owned_by: listing.owned_by,
        })
    }
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct CheckedModels {
    models: Vec<String>,
}

pub(crate) struct CheckLocalModel;

impl Command for CheckLocalModel {
    const NAME: &'static str = "localModels.check";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/local-models/{id}/check";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = CheckedModels;
    type Error = OpenCodeError;

    async fn handle(_: Cx, id: String, (): ()) -> Result<CheckedModels, OpenCodeError> {
        let connection = local::local_models::read()?
            .remove(&id)
            .ok_or_else(|| not_found("model connection"))?;
        let models = local::local_models::discover(&local::local_models::Probe {
            base_url: connection.base_url,
            api_key: connection.api_key,
        })
        .await
        .map_err(|e| bad_request(e.to_string()))?;
        Ok(CheckedModels { models })
    }
}

#[derive(Deserialize, JsonSchema)]
pub(crate) struct RemoveLocalModelQuery {
    model: Option<String>,
}

pub(crate) struct RemoveLocalModel;

impl Command for RemoveLocalModel {
    const NAME: &'static str = "localModels.remove";
    const METHOD: Method = Method::Delete;
    const PATH: &'static str = "/api/local-models/{id}";
    type Cx = Cx;
    type Path = String;
    type Input = RemoveLocalModelQuery;
    type Output = Acknowledged;
    type Error = OpenCodeError;

    async fn handle(
        cx: Cx,
        id: String,
        query: RemoveLocalModelQuery,
    ) -> Result<Acknowledged, OpenCodeError> {
        local::local_models::remove(&id, query.model.as_deref())?;
        recheck_opencode(&cx.app().catalog).await;
        Ok(OK)
    }
}

pub(crate) struct OpenCodeProviders;

impl Command for OpenCodeProviders {
    const NAME: &'static str = "opencode.providers";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/opencode/providers";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = Vec<local::local_models::ListedProvider>;
    type Error = OpenCodeError;

    async fn handle(
        _: Cx,
        (): (),
        (): (),
    ) -> Result<Vec<local::local_models::ListedProvider>, OpenCodeError> {
        Ok(local::local_models::provider_list()?)
    }
}

pub(crate) struct AddOpenCodeProvider;

impl Command for AddOpenCodeProvider {
    const NAME: &'static str = "opencode.addProvider";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/opencode/providers";
    type Cx = Cx;
    type Path = ();
    type Input = local::local_models::AddProvider;
    type Output = CreatedId;
    type Error = OpenCodeError;

    async fn handle(
        cx: Cx,
        (): (),
        req: local::local_models::AddProvider,
    ) -> Result<CreatedId, OpenCodeError> {
        let binary = local::opencode::resolve_binary().await.ok();
        let id = local::local_models::add_provider(binary.as_ref(), req)
            .await
            .map_err(|e| bad_request(e.to_string()))?;
        recheck_opencode(&cx.app().catalog).await;
        Ok(CreatedId { id })
    }
}

pub(crate) struct RemoveOpenCodeProvider;

impl Command for RemoveOpenCodeProvider {
    const NAME: &'static str = "opencode.removeProvider";
    const METHOD: Method = Method::Delete;
    const PATH: &'static str = "/api/opencode/providers/{id}";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = Acknowledged;
    type Error = OpenCodeError;

    async fn handle(cx: Cx, id: String, (): ()) -> Result<Acknowledged, OpenCodeError> {
        let state = cx.app();
        state.opencode_signins.cancel_integration(&id).await;
        if let Some(record) = local::local_models::providers()?.get(&id) {
            if matches!(
                record.credential,
                local::local_models::ProviderCredential::Oauth
            ) {
                local::opencode_signin::sign_out(&require_opencode().await?, &id).await?;
            }
        }
        local::local_models::remove_provider(&id)?;
        recheck_opencode(&state.catalog).await;
        Ok(OK)
    }
}

pub(crate) struct RemoveFoundProvider;

impl Command for RemoveFoundProvider {
    const NAME: &'static str = "opencode.removeFoundProvider";
    const METHOD: Method = Method::Delete;
    const PATH: &'static str = "/api/opencode/found-providers/{id}";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = Acknowledged;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, (): ()) -> Result<Acknowledged, ApiError> {
        let state = cx.app();
        reject_if_moving(state)?;
        if !local::harness::opencode::is_found_provider_id(&id) {
            return Err(bad_request("Choose a provider your OpenCode has."));
        }
        if local::local_models::providers()?.contains_key(&id)
            || local::local_models::read()?.contains_key(&id)
        {
            return Err(bad_request(
                "OpenResearch added this provider. Remove it from its own row in Settings → Agents.",
            ));
        }

        let env_key = state
            .harnesses
            .lock()
            .await
            .as_ref()
            .and_then(|(_, payload)| {
                let opencode = payload["harnesses"]
                    .as_array()?
                    .iter()
                    .find(|h| h["id"] == "opencode")?;
                let found = opencode["foundProviders"]
                    .as_array()?
                    .iter()
                    .find(|found| found["id"] == id.as_str())?;
                let from_env = found["sources"]
                    .as_array()?
                    .iter()
                    .any(|source| source == "env");
                from_env.then(|| found["env"][0].as_str().map(str::to_owned))?
            });
        if let Some(var) = env_key {
            return Err(bad_request(format!(
                "`{var}` in your environment provides {id}. Remove it there, or turn this provider off."
            )));
        }

        let key = format!("opencode:{id}");
        tokio::task::spawn_blocking(move || {
            local::harness::opencode::delete_found_provider(&id)?;
            local::agent_profiles::forget(&key)
        })
        .await
        .map_err(|e| anyhow!("Provider removal failed: {e}"))?
        .map_err(|error| {
            let status = if error
                .downcast_ref::<local::harness::opencode::FoundProviderGone>()
                .is_some()
            {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::BAD_REQUEST
            };
            ApiError(status, error.to_string())
        })?;
        recheck_opencode(&state.catalog).await;
        Ok(OK)
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OpenCodeKey {
    api_key: String,
}

pub(crate) struct ReplaceOpenCodeKey;

impl Command for ReplaceOpenCodeKey {
    const NAME: &'static str = "opencode.replaceKey";
    const METHOD: Method = Method::Put;
    const PATH: &'static str = "/api/opencode/providers/{id}/key";
    type Cx = Cx;
    type Path = String;
    type Input = OpenCodeKey;
    type Output = Acknowledged;
    type Error = OpenCodeError;

    async fn handle(cx: Cx, id: String, req: OpenCodeKey) -> Result<Acknowledged, OpenCodeError> {
        if !local::local_models::providers()?.contains_key(&id) {
            return Err(not_found("provider").into());
        }
        local::local_models::replace_key(&id, &req.api_key)
            .map_err(|e| bad_request(e.to_string()))?;
        recheck_opencode(&cx.app().catalog).await;
        Ok(OK)
    }
}

pub(crate) struct OpenCodeIntegrations;

impl Command for OpenCodeIntegrations {
    const NAME: &'static str = "opencode.integrations";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/opencode/integrations";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = Value;
    type Error = OpenCodeError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<Value, OpenCodeError> {
        let binary = require_opencode().await?;
        Ok(local::opencode_signin::integrations(&binary).await?)
    }
}

pub(crate) struct StartOpenCodeSignIn;

impl Command for StartOpenCodeSignIn {
    const NAME: &'static str = "opencode.signIn";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/opencode/sign-in";
    type Cx = Cx;
    type Path = ();
    type Input = local::opencode_signin::SignIn;
    type Output = local::opencode_signin::Started;
    type Error = OpenCodeError;

    async fn handle(
        cx: Cx,
        (): (),
        req: local::opencode_signin::SignIn,
    ) -> Result<local::opencode_signin::Started, OpenCodeError> {
        let binary = require_opencode().await?;
        Ok(cx
            .app()
            .opencode_signins
            .start(&binary, req)
            .await
            .map_err(|e| bad_request(e.to_string()))?)
    }
}

pub(crate) struct OpenCodeSignInStatus;

impl Command for OpenCodeSignInStatus {
    const NAME: &'static str = "opencode.signInStatus";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/opencode/sign-in/{attempt}";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = local::opencode_signin::Status;
    type Error = OpenCodeError;

    async fn handle(
        cx: Cx,
        attempt: String,
        (): (),
    ) -> Result<local::opencode_signin::Status, OpenCodeError> {
        let state = cx.app();
        let status = state
            .opencode_signins
            .status(&attempt)
            .ok_or_else(|| not_found("sign-in"))?;
        if matches!(status, local::opencode_signin::Status::Complete) {
            recheck_opencode(&state.catalog).await;
        }
        Ok(status)
    }
}

pub(crate) struct CancelOpenCodeSignIn;

impl Command for CancelOpenCodeSignIn {
    const NAME: &'static str = "opencode.cancelSignIn";
    const METHOD: Method = Method::Delete;
    const PATH: &'static str = "/api/opencode/sign-in/{attempt}";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = Acknowledged;
    type Error = OpenCodeError;

    async fn handle(cx: Cx, attempt: String, (): ()) -> Result<Acknowledged, OpenCodeError> {
        cx.app().opencode_signins.cancel(&attempt).await;
        Ok(OK)
    }
}

#[derive(Deserialize, JsonSchema)]
pub(crate) struct SignInCode {
    code: String,
}

pub(crate) struct OpenCodeSignInCode;

impl Command for OpenCodeSignInCode {
    const NAME: &'static str = "opencode.signInCode";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/opencode/sign-in/{attempt}/code";
    type Cx = Cx;
    type Path = String;
    type Input = SignInCode;
    type Output = Acknowledged;
    type Error = OpenCodeError;

    async fn handle(
        cx: Cx,
        attempt: String,
        req: SignInCode,
    ) -> Result<Acknowledged, OpenCodeError> {
        let state = cx.app();
        if state.opencode_signins.status(&attempt).is_none() {
            return Err(not_found("sign-in").into());
        }
        state
            .opencode_signins
            .code(&attempt, req.code)
            .await
            .map_err(|e| bad_request(e.to_string()))?;
        Ok(OK)
    }
}

pub(crate) struct Usage;

impl Command for Usage {
    const NAME: &'static str = "usage.get";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/usage";
    type Cx = Cx;
    type Path = ();
    type Input = usage::UsageQuery;
    type Output = crate::local::usage::UsageReport;
    type Error = ApiError;

    async fn handle(
        cx: Cx,
        (): (),
        query: usage::UsageQuery,
    ) -> Result<crate::local::usage::UsageReport, ApiError> {
        usage::report(cx.app(), query, false).await
    }
}

pub(crate) struct RefreshUsage;

impl Command for RefreshUsage {
    const NAME: &'static str = "usage.refresh";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/usage/refresh";
    const SOURCE: Option<Source> = Some(Source::Query);
    type Cx = Cx;
    type Path = ();
    type Input = usage::UsageQuery;
    type Output = crate::local::usage::UsageReport;
    type Error = ApiError;

    async fn handle(
        cx: Cx,
        (): (),
        query: usage::UsageQuery,
    ) -> Result<crate::local::usage::UsageReport, ApiError> {
        usage::report(cx.app(), query, true).await
    }
}

pub(crate) struct ResetUsage;

impl Command for ResetUsage {
    const NAME: &'static str = "usage.reset";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/usage/reset";
    type Cx = Cx;
    type Path = ();
    type Input = usage::ResetRequest;
    type Output = usage::Reset;
    type Error = ApiError;

    async fn handle(cx: Cx, (): (), request: usage::ResetRequest) -> Result<usage::Reset, ApiError> {
        usage::reset(cx.app(), request).await
    }
}

pub(crate) struct ClearUsageLimit;

impl Command for ClearUsageLimit {
    const NAME: &'static str = "usage.clearLimit";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/usage/limit/clear";
    type Cx = Cx;
    type Path = ();
    type Input = usage::ClearLimitRequest;
    type Output = Acknowledged;
    type Error = ApiError;

    async fn handle(
        cx: Cx,
        (): (),
        request: usage::ClearLimitRequest,
    ) -> Result<Acknowledged, ApiError> {
        usage::clear_limit(cx.app(), request)?;
        Ok(OK)
    }
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AntigravityInvocation {
    pub(crate) payload: Value,
    pub(crate) execution_id: Option<String>,
}

pub(crate) struct RecordAntigravityInvocation;

impl Command for RecordAntigravityInvocation {
    const NAME: &'static str = "usage.recordAntigravityInvocation";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/usage/antigravity-invocations";
    type Cx = Cx;
    type Path = ();
    type Input = AntigravityInvocation;
    type Output = Done;
    type Error = ApiError;

    async fn handle(
        _: Cx,
        (): (),
        invocation: AntigravityInvocation,
    ) -> Result<Done, ApiError> {
        blocking_api(move || {
            crate::commands::mcp::record_post_invocation(
                &Store::open()?,
                &invocation.payload,
                invocation.execution_id.as_deref(),
            )?;
            Ok(Done {})
        })
        .await
    }
}

#[derive(Deserialize, JsonSchema)]
pub(crate) struct SkillsQuery {
    harness: Option<String>,
    project: Option<String>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum SkillSource {
    Builtin,
    User,
    Project,
}

#[derive(Serialize, JsonSchema)]
#[schemars(rename = "SkillListing")]
pub(crate) struct SkillEntry {
    name: String,
    description: String,
    source: SkillSource,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(extend("x-nullable" = true))]
    plugin: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(extend("x-nullable" = true))]
    harness: Option<Option<String>>,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct SkillList {
    skills: Vec<SkillEntry>,
}

pub(crate) struct Skills;

impl Command for Skills {
    const NAME: &'static str = "skills.list";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/skills";
    type Cx = Cx;
    type Path = ();
    type Input = SkillsQuery;
    type Output = SkillList;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), q: SkillsQuery) -> Result<SkillList, ApiError> {
        tokio::task::spawn_blocking(move || {
            let project = q.project.as_deref().and_then(|id| {
                Store::open().ok()?.get_local_project(id).ok().flatten()
            });
            let project_skills = project
                .as_ref()
                .map(|project| {
                    crate::local::user_skills::list_project_skills(
                        std::path::Path::new(&project.repo_path),
                        q.harness.as_deref(),
                    )
                })
                .unwrap_or_default();
            let project_names: HashSet<_> =
                project_skills.iter().map(|skill| &skill.name).collect();
            let mut skills: Vec<SkillEntry> = crate::local::skills::CATALOG
                .iter()
                .map(|s| SkillEntry {
                    name: s.name.to_owned(),
                    description: s.description.to_owned(),
                    source: SkillSource::Builtin,
                    plugin: None,
                    harness: None,
                })
                .collect();
            for s in
                crate::local::agent_skills::skills(crate::local::agent_skills::SkillSet::Local)
            {
                skills.push(SkillEntry {
                    name: s.name.to_owned(),
                    description: s.description(),
                    source: SkillSource::Builtin,
                    plugin: None,
                    harness: None,
                });
            }
            for s in crate::local::user_skills::list_for_harness(q.harness.as_deref()) {
                skills.push(SkillEntry {
                    name: if project_names.contains(&s.name) {
                        format!("{}@u", s.name)
                    } else {
                        s.name
                    },
                    description: s.description,
                    source: SkillSource::User,
                    plugin: Some(s.plugin),
                    harness: Some(q.harness.clone()),
                });
            }
            for s in project_skills {
                skills.push(SkillEntry {
                    name: format!("{}@p", s.name),
                    description: s.description,
                    source: SkillSource::Project,
                    plugin: None,
                    harness: Some(q.harness.clone()),
                });
            }
            SkillList { skills }
        })
        .await
        .map_err(|e| ApiError::from(anyhow!(e)))
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub(crate) struct SkillContent {
    pub(crate) name: String,
    pub(crate) content: String,
}

pub(crate) struct Skill;

impl Command for Skill {
    const NAME: &'static str = "skills.get";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/skills/{name}";
    type Cx = Cx;
    type Path = String;
    type Input = SkillsQuery;
    type Output = SkillContent;
    type Error = ApiError;

    async fn handle(_: Cx, name: String, q: SkillsQuery) -> Result<SkillContent, ApiError> {
        if crate::local::user_skills::parse_selection(&name).is_none() {
            return Err(bad_request("invalid skill name"));
        }
        let github_enabled = if let Some(project_id) = q.project.as_deref() {
            Store::open()
                .ok()
                .and_then(|store| store.get_local_project(project_id).ok().flatten())
                .is_some_and(|project| project.github_enabled())
        } else {
            false
        };
        if let Some(content) = crate::local::skills::instructions(&name, false, github_enabled) {
            return Ok(SkillContent { name, content });
        }
        let bundled =
            crate::local::agent_skills::skills(crate::local::agent_skills::SkillSet::Local)
                .into_iter()
                .find(|skill| skill.name == name);
        if let Some(content) =
            bundled.and_then(|skill| crate::local::user_skills::strip_frontmatter(skill.content))
        {
            return Ok(SkillContent {
                name,
                content: content.to_string(),
            });
        }
        let skill_name = name.clone();
        let project_repo = q
            .project
            .as_deref()
            .and_then(|id| Store::open().ok()?.get_local_project(id).ok().flatten())
            .map(|project| project.repo_path);
        let content = tokio::task::spawn_blocking(move || {
            crate::local::user_skills::content(
                &skill_name,
                q.harness.as_deref(),
                project_repo.as_deref().map(std::path::Path::new),
            )
        })
        .await
        .map_err(|e| ApiError::from(anyhow!(e)))?
        .ok_or_else(|| not_found("skill"))?;
        Ok(SkillContent { name, content })
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(rename = "UserSkill")]
pub(crate) struct UserSkillInfo {
    name: String,
    origin: Option<String>,
    bytes: u64,
    updated_at: i64,
}

impl UserSkillInfo {
    fn of(s: &crate::local::user_skills::UserSkill) -> Self {
        Self {
            name: s.name.clone(),
            origin: s.origin.clone(),
            bytes: s.bytes,
            updated_at: s.updated_at,
        }
    }
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct UserSkillList {
    skills: Vec<UserSkillInfo>,
    discovery: Vec<crate::local::user_skills::SkillDiscovery>,
}

pub(crate) struct UserSkills;

impl Command for UserSkills {
    const NAME: &'static str = "userSkills.list";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/user-skills";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = UserSkillList;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<UserSkillList, ApiError> {
        tokio::task::spawn_blocking(|| {
            let (skills, discovery) = crate::local::user_skills::list();
            UserSkillList {
                skills: skills.iter().map(UserSkillInfo::of).collect(),
                discovery,
            }
        })
        .await
        .map_err(|e| ApiError::from(anyhow!(e)))
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FileUpload {
    filename: String,
    content_base64: String,
}

impl FileUpload {
    fn bytes(&self) -> Result<Vec<u8>, ApiError> {
        base64::engine::general_purpose::STANDARD
            .decode(self.content_base64.trim())
            .map_err(|e| bad_request(format!("invalid file data: {e}")))
    }
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct SavedUserSkill {
    skill: UserSkillInfo,
}

pub(crate) struct UploadUserSkill;

impl Command for UploadUserSkill {
    const NAME: &'static str = "userSkills.upload";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/user-skills";
    type Cx = Cx;
    type Path = ();
    type Input = FileUpload;
    type Output = SavedUserSkill;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), req: FileUpload) -> Result<SavedUserSkill, ApiError> {
        let bytes = req.bytes()?;

        let saved =
            crate::local::user_skills::save_upload(&req.filename, &bytes).map_err(bad_request)?;

        Ok(SavedUserSkill {
            skill: UserSkillInfo::of(&saved),
        })
    }
}

#[derive(Deserialize, JsonSchema)]
pub(crate) struct ByName {
    name: String,
}

pub(crate) struct DeleteUserSkill;

impl Command for DeleteUserSkill {
    const NAME: &'static str = "userSkills.delete";
    const METHOD: Method = Method::Delete;
    const PATH: &'static str = "/api/user-skills";
    type Cx = Cx;
    type Path = ();
    type Input = ByName;
    type Output = Acknowledged;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), q: ByName) -> Result<Acknowledged, ApiError> {
        tokio::task::spawn_blocking(move || crate::local::user_skills::delete(&q.name))
            .await
            .map_err(|e| ApiError::from(anyhow!(e)))?
            .map_err(bad_request)?;
        Ok(OK)
    }
}

pub(crate) struct UserSkill;

impl Command for UserSkill {
    const NAME: &'static str = "userSkills.get";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/user-skills/{name}";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = SkillContent;
    type Error = ApiError;

    async fn handle(_: Cx, name: String, (): ()) -> Result<SkillContent, ApiError> {
        let lookup = name.clone();
        let content =
            tokio::task::spawn_blocking(move || crate::local::user_skills::read_markdown(&lookup))
                .await
                .map_err(|e| ApiError::from(anyhow!(e)))?
                .map_err(bad_request)?
                .ok_or_else(|| not_found("skill"))?;
        Ok(SkillContent { name, content })
    }
}

#[derive(Deserialize, JsonSchema)]
pub(crate) struct SkillMarkdown {
    content: String,
}

pub(crate) struct UpdateUserSkill;

impl Command for UpdateUserSkill {
    const NAME: &'static str = "userSkills.update";
    const METHOD: Method = Method::Put;
    const PATH: &'static str = "/api/user-skills/{name}";
    type Cx = Cx;
    type Path = String;
    type Input = SkillMarkdown;
    type Output = SavedUserSkill;
    type Error = ApiError;

    async fn handle(_: Cx, name: String, req: SkillMarkdown) -> Result<SavedUserSkill, ApiError> {
        let saved = tokio::task::spawn_blocking(move || {
            crate::local::user_skills::update_markdown(&name, &req.content)
        })
        .await
        .map_err(|e| ApiError::from(anyhow!(e)))?
        .map_err(bad_request)?;
        Ok(SavedUserSkill {
            skill: UserSkillInfo::of(&saved),
        })
    }
}

#[derive(Serialize, JsonSchema)]
#[schemars(rename = "Instructions")]
pub(crate) struct InstructionsFile {
    content: String,
    version: String,
    path: std::path::PathBuf,
}

impl InstructionsFile {
    fn of(
        path: &std::path::Path,
        snapshot: crate::local::chat::instructions::Snapshot,
    ) -> Self {
        Self {
            content: snapshot.content,
            version: snapshot.version,
            path: path.to_path_buf(),
        }
    }
}

pub(crate) struct Instructions;

impl Command for Instructions {
    const NAME: &'static str = "instructions.get";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/settings/instructions";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = InstructionsFile;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<InstructionsFile, ApiError> {
        use crate::local::chat::instructions;
        let path = instructions::path();
        let snapshot = tokio::task::spawn_blocking({
            let path = path.clone();
            move || instructions::read(&path)
        })
        .await
        .map_err(|e| ApiError::from(anyhow!(e)))?
        .map_err(|e| ApiError(StatusCode::UNPROCESSABLE_ENTITY, e.to_string()))?;
        Ok(InstructionsFile::of(&path, snapshot))
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InstructionsEdit {
    content: String,
    base_version: String,
}

pub(crate) struct SaveInstructions;

impl Command for SaveInstructions {
    const NAME: &'static str = "instructions.save";
    const METHOD: Method = Method::Put;
    const PATH: &'static str = "/api/settings/instructions";
    type Cx = Cx;
    type Path = ();
    type Input = InstructionsEdit;
    type Output = InstructionsFile;
    type Error = (StatusCode, ErrorBody);

    async fn handle(
        _: Cx,
        (): (),
        req: InstructionsEdit,
    ) -> Result<InstructionsFile, (StatusCode, ErrorBody)> {
        use crate::local::chat::instructions;
        let path = instructions::path();
        let written = tokio::task::spawn_blocking({
            let path = path.clone();
            move || instructions::write(&path, &req.content, &req.base_version)
        })
        .await
        .map_err(|e| ApiError::from(anyhow!(e)).into_error_body())?
        .map_err(|e| {
            ApiError(StatusCode::UNPROCESSABLE_ENTITY, format!("{e:#}")).into_error_body()
        })?;
        match written {
            Ok(saved) => Ok(InstructionsFile::of(&path, saved)),
            Err(current) => Err((
                StatusCode::CONFLICT,
                ErrorBody::FileChanged(super::FileChanged {
                    error: "Your OpenResearch instructions changed since you opened them. Your edits are kept; review the saved version before saving again.".into(),
                    code: "fileChanged",
                    current_version: Some(current.version),
                    exists: current.exists,
                }),
            )),
        }
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LatexTemplate {
    name: String,
    entry: String,
    support_files: Vec<String>,
    bytes: u64,
    updated_at: i64,
}

impl LatexTemplate {
    fn of(t: &crate::local::latex_templates::LatexTemplate) -> Self {
        Self {
            name: t.name.clone(),
            entry: t.entry.clone(),
            support_files: t.support_files.clone(),
            bytes: t.bytes,
            updated_at: t.updated_at,
        }
    }
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct LatexTemplateList {
    templates: Vec<LatexTemplate>,
}

pub(crate) struct LatexTemplates;

impl Command for LatexTemplates {
    const NAME: &'static str = "latexTemplates.list";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/latex-templates";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = LatexTemplateList;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<LatexTemplateList, ApiError> {
        Ok(LatexTemplateList {
            templates: crate::local::latex_templates::list()
                .iter()
                .map(LatexTemplate::of)
                .collect(),
        })
    }
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct SavedLatexTemplate {
    template: LatexTemplate,
}

pub(crate) struct UploadLatexTemplate;

impl Command for UploadLatexTemplate {
    const NAME: &'static str = "latexTemplates.upload";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/latex-templates";
    type Cx = Cx;
    type Path = ();
    type Input = FileUpload;
    type Output = SavedLatexTemplate;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), req: FileUpload) -> Result<SavedLatexTemplate, ApiError> {
        let bytes = req.bytes()?;
        let saved = crate::local::latex_templates::save_upload(&req.filename, &bytes)
            .map_err(bad_request)?;
        Ok(SavedLatexTemplate {
            template: LatexTemplate::of(&saved),
        })
    }
}

pub(crate) struct DeleteLatexTemplate;

impl Command for DeleteLatexTemplate {
    const NAME: &'static str = "latexTemplates.delete";
    const METHOD: Method = Method::Delete;
    const PATH: &'static str = "/api/latex-templates";
    type Cx = Cx;
    type Path = ();
    type Input = ByName;
    type Output = Acknowledged;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), q: ByName) -> Result<Acknowledged, ApiError> {
        crate::local::latex_templates::delete(&q.name).map_err(bad_request)?;
        Ok(OK)
    }
}
