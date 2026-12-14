use std::collections::HashSet;

use base64::Engine as _;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::harnesses::{harnesses_payload, recheck_opencode, HarnessQuery, OpenCodeError};
use super::Cx;
use crate::error::{anyhow, Result};
use crate::event::UiEvent;
use crate::store::{Store, TurnStoreExt};
use orx_store::api_error::{bad_request, not_found, ApiError};
use orx_system::command::{
    Acknowledged, Command, ErrorBody, FileChanged, IntoErrorBody, Method, StatusCode,
};

pub const OK: Acknowledged = Acknowledged { ok: true };

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct Done {}

pub struct Harnesses;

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
        let mut payload = harnesses_payload(&cx.harnesses, &q).await;
        let store = Store::open()?;
        let hidden = store.ui_state_raw()?.hidden_agents;
        let used = store.chat_agents_used()?;
        for entry in payload["harnesses"].as_array_mut().into_iter().flatten() {
            entry["off"] = json!(crate::model_routes::turned_off(entry, &hidden));
            let profile = entry["profile"]["id"].as_str();
            entry["hasChats"] = json!(used.iter().any(|(harness, used)| entry["id"]
                == harness.as_str()
                && used.as_deref() == profile));
            if entry["id"] == "opencode" && entry["profile"].is_null() {
                entry["offProviders"] = json!(crate::model_routes::off_providers(entry, &hidden));
            }
            let harness = entry["id"].as_str().unwrap_or_default().to_string();
            crate::model_routes::name_models(&harness, &mut entry["models"]);
            if harness == "claude-code" {
                entry["fullAccessNeedsRootConsent"] = json!(
                    crate::harness::claude::full_access()
                        == crate::harness::claude::FullAccess::NeedsRootConsent
                );
            }
        }
        Ok(payload)
    }
}

pub struct HarnessSnapshot;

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
        let info = crate::harness::detect_harness_snapshot(&id)
            .await
            .ok_or_else(|| not_found("harness"))?;
        Ok(json!(info))
    }
}

pub struct AllowClaudeRootFullAccess;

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
        orx_system::settings::set_claude_root_full_access(true)
            .map_err(|e| anyhow!("could not save the full access confirmation: {e}"))?;
        cx.harnesses.turns.emit_event(UiEvent::HarnessCatalog {});
        Ok(Done {})
    }
}

pub struct RemoveHarnessInstall;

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
        let state = &cx;
        crate::harness::managed::removable_key(&id).map_err(bad_request)?;
        let _data = state.gates.data_dir.lock().await;
        state.gates.reject_if_moving()?;
        let _setup = crate::harness::managed::lock_installations()
            .map_err(|error| ApiError(StatusCode::CONFLICT, error.to_string()))?;
        if !state
            .harnesses
            .turns
            .remove_harness_install(Store::open()?, &id, async {
                let result = crate::harness::managed::uninstall(&id).await;

                *state.harnesses.turns.harnesses.lock().await = None;
                state.harnesses.turns.emit_event(UiEvent::HarnessCatalog {});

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

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AcpHarnessInput {
    pub name: String,
    pub executable: String,
    #[serde(default)]
    pub arguments: Vec<String>,
}

impl AcpHarnessInput {
    pub fn definition(self, id: String) -> crate::acp::Definition {
        crate::acp::Definition {
            id,
            name: self.name,
            executable: self.executable,
            arguments: self.arguments,
            unknown: Default::default(),
        }
    }
}

pub struct AcpHarnesses;

impl Command for AcpHarnesses {
    const NAME: &'static str = "harnesses.acp";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/harnesses/acp";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = Vec<crate::acp::Definition>;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<Vec<crate::acp::Definition>, ApiError> {
        Ok(crate::acp::definitions())
    }
}

pub struct CreateAcpHarness;

impl Command for CreateAcpHarness {
    const NAME: &'static str = "harnesses.createAcp";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/harnesses/acp";
    type Cx = Cx;
    type Path = ();
    type Input = AcpHarnessInput;
    type Output = crate::acp::Definition;
    type Error = ApiError;

    async fn handle(
        cx: Cx,
        (): (),
        input: AcpHarnessInput,
    ) -> Result<crate::acp::Definition, ApiError> {
        let definition = input.definition(format!("acp:{}", uuid::Uuid::new_v4()));
        crate::acp::save(definition.clone(), true).map_err(bad_request)?;
        *cx.harnesses.turns.harnesses.lock().await = None;
        Ok(definition)
    }
}

pub struct TestAcpHarness;

impl Command for TestAcpHarness {
    const NAME: &'static str = "harnesses.testAcp";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/harnesses/acp/test";
    type Cx = Cx;
    type Path = ();
    type Input = AcpHarnessInput;
    type Output = crate::acp::TestResult;
    type Error = ApiError;

    async fn handle(
        _: Cx,
        (): (),
        input: AcpHarnessInput,
    ) -> Result<crate::acp::TestResult, ApiError> {
        let definition = input.definition(format!("acp:{}", uuid::Uuid::new_v4()));
        let mut result = crate::acp::test_connection(&definition)
            .await
            .map_err(bad_request)?;
        result.harness_id = crate::acp::registered_definitions()
            .into_iter()
            .find(|registered| crate::acp::same_launch(registered, &definition))
            .map(|registered| registered.id);
        Ok(result)
    }
}

pub struct AcpPresets;

impl Command for AcpPresets {
    const NAME: &'static str = "harnesses.acpPresets";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/harnesses/acp/presets";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = Vec<crate::acp::Preset>;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<Vec<crate::acp::Preset>, ApiError> {
        Ok(crate::acp::presets())
    }
}

pub struct UpdateAcpHarness;

impl Command for UpdateAcpHarness {
    const NAME: &'static str = "harnesses.updateAcp";
    const METHOD: Method = Method::Put;
    const PATH: &'static str = "/api/harnesses/acp/{id}";
    type Cx = Cx;
    type Path = String;
    type Input = AcpHarnessInput;
    type Output = crate::acp::Definition;
    type Error = ApiError;

    async fn handle(
        cx: Cx,
        id: String,
        input: AcpHarnessInput,
    ) -> Result<crate::acp::Definition, ApiError> {
        let definition = input.definition(id);
        crate::acp::save(definition.clone(), false).map_err(bad_request)?;
        *cx.harnesses.turns.harnesses.lock().await = None;
        Ok(definition)
    }
}

pub struct DeleteAcpHarness;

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
        crate::acp::remove(&id).map_err(bad_request)?;
        *cx.harnesses.turns.harnesses.lock().await = None;
        Ok(OK)
    }
}

pub struct EditAgent;

impl Command for EditAgent {
    const NAME: &'static str = "agents.edit";
    const METHOD: Method = Method::Patch;
    const PATH: &'static str = "/api/agents/{key}";
    type Cx = Cx;
    type Path = String;
    type Input = crate::agent_profiles::Edit;
    type Output = Done;
    type Error = ApiError;

    async fn handle(
        cx: Cx,
        key: String,
        edit: crate::agent_profiles::Edit,
    ) -> Result<Done, ApiError> {
        let state = &cx;
        state.gates.reject_if_moving()?;
        let relabels =
            tokio::task::spawn_blocking(move || crate::agent_profiles::edit(&key, &edit))
                .await
                .map_err(|e| anyhow!("Agent update failed: {e}"))?
                .map_err(bad_request)?;
        if relabels {
            recheck_opencode(&state.harnesses).await;
        } else {
            state.harnesses.turns.emit_event(UiEvent::HarnessCatalog {});
        }
        Ok(Done {})
    }
}

#[derive(Deserialize, JsonSchema)]
pub struct NewAgentProfile {
    pub harness: String,
    pub name: String,
    #[serde(default)]
    #[schemars(schema_with = "crate::agent_profiles::nullable_agent_icon_schema")]
    pub icon: Option<Value>,
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct CreatedId {
    pub id: String,
}

pub struct CreateAgentProfile;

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
        let state = &cx;
        state.gates.reject_if_moving()?;
        let id = tokio::task::spawn_blocking(move || {
            crate::agent_profiles::create(&req.harness, &req.name, req.icon)
        })
        .await
        .map_err(|e| anyhow!("Agent account creation failed: {e}"))?
        .map_err(bad_request)?;
        state.harnesses.turns.emit_event(UiEvent::HarnessCatalog {});
        Ok(CreatedId { id })
    }
}

pub struct DeleteAgentProfile;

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
        let state = &cx;
        state.gates.reject_if_moving()?;
        let harness = crate::agent_profiles::harness_of(&id)
            .ok_or_else(|| bad_request("Choose an existing agent account"))?;
        if let Ok(env) = crate::agent_profiles::login_env(&id) {
            let bin = if harness == "claude-code" {
                crate::harness::claude::find_claude()
            } else {
                crate::harness::codex::find_codex()
            };
            if let Some(bin) = bin {
                let mut command = crate::process::tokio_command(bin);
                if harness == "claude-code" {
                    command.args(["auth", "logout"]);
                } else {
                    command.arg("logout");
                }
                crate::chat::prepare_env(&mut command);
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
        tokio::task::spawn_blocking(move || crate::agent_profiles::remove(&id))
            .await
            .map_err(|e| anyhow!("Agent account removal failed: {e}"))?
            .map_err(bad_request)?;
        state.harnesses.turns.emit_event(UiEvent::HarnessCatalog {});
        Ok(OK)
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct RunningAgents {
    pub running: bool,
    pub agents: Vec<Value>,
}

pub struct AgentStatus;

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
        let agents = cx.harnesses.turns.opencode.status().await;
        Ok(RunningAgents {
            running: !agents.is_empty(),
            agents: agents.iter().map(|agent| json!(agent)).collect(),
        })
    }
}

pub async fn require_opencode() -> Result<crate::opencode::ResolvedBinary, OpenCodeError> {
    Ok(crate::opencode::resolve_binary().await?)
}

pub struct LocalModels;

impl Command for LocalModels {
    const NAME: &'static str = "localModels.list";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/local-models";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = Vec<crate::local_models::Listed>;
    type Error = OpenCodeError;

    async fn handle(
        _: Cx,
        (): (),
        (): (),
    ) -> Result<Vec<crate::local_models::Listed>, OpenCodeError> {
        Ok(crate::local_models::list()?)
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ConnectedModel {
    pub model: String,
    pub created: bool,
}

pub struct ConnectLocalModel;

impl Command for ConnectLocalModel {
    const NAME: &'static str = "localModels.connect";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/local-models";
    type Cx = Cx;
    type Path = ();
    type Input = crate::local_models::Connect;
    type Output = ConnectedModel;
    type Error = OpenCodeError;

    async fn handle(
        cx: Cx,
        (): (),
        req: crate::local_models::Connect,
    ) -> Result<ConnectedModel, OpenCodeError> {
        let (model, created) = crate::local_models::connect(req)
            .await
            .map_err(|e| bad_request(e.to_string()))?;
        recheck_opencode(&cx.harnesses).await;
        Ok(ConnectedModel { model, created })
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredModels {
    pub models: Vec<String>,
    pub owned_by: Option<String>,
}

pub struct DiscoverLocalModels;

impl Command for DiscoverLocalModels {
    const NAME: &'static str = "localModels.discover";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/local-models/discover";
    type Cx = Cx;
    type Path = ();
    type Input = crate::local_models::Probe;
    type Output = DiscoveredModels;
    type Error = OpenCodeError;

    async fn handle(
        _: Cx,
        (): (),
        req: crate::local_models::Probe,
    ) -> Result<DiscoveredModels, OpenCodeError> {
        let listing = crate::local_models::listing(&req).await.map_err(|e| {
            match e.downcast_ref::<crate::local_models::Unlisted>() {
                Some(unlisted) => OpenCodeError::Unlisted(unlisted.code(), unlisted.to_string()),
                None => bad_request(e.to_string()).into(),
            }
        })?;
        Ok(DiscoveredModels {
            models: listing.models,
            owned_by: listing.owned_by,
        })
    }
}

#[derive(Serialize, JsonSchema)]
pub struct CheckedModels {
    pub models: Vec<String>,
}

pub struct CheckLocalModel;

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
        let connection = crate::local_models::read()?
            .remove(&id)
            .ok_or_else(|| not_found("model connection"))?;
        let models = crate::local_models::discover(&crate::local_models::Probe {
            base_url: connection.base_url,
            api_key: connection.api_key,
        })
        .await
        .map_err(|e| bad_request(e.to_string()))?;
        Ok(CheckedModels { models })
    }
}

#[derive(Deserialize, JsonSchema)]
pub struct RemoveLocalModelQuery {
    pub model: Option<String>,
}

pub struct RemoveLocalModel;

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
        crate::local_models::remove(&id, query.model.as_deref())?;
        recheck_opencode(&cx.harnesses).await;
        Ok(OK)
    }
}

pub struct OpenCodeProviders;

impl Command for OpenCodeProviders {
    const NAME: &'static str = "opencode.providers";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/opencode/providers";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = Vec<crate::local_models::ListedProvider>;
    type Error = OpenCodeError;

    async fn handle(
        _: Cx,
        (): (),
        (): (),
    ) -> Result<Vec<crate::local_models::ListedProvider>, OpenCodeError> {
        Ok(crate::local_models::provider_list()?)
    }
}

pub struct AddOpenCodeProvider;

impl Command for AddOpenCodeProvider {
    const NAME: &'static str = "opencode.addProvider";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/opencode/providers";
    type Cx = Cx;
    type Path = ();
    type Input = crate::local_models::AddProvider;
    type Output = CreatedId;
    type Error = OpenCodeError;

    async fn handle(
        cx: Cx,
        (): (),
        req: crate::local_models::AddProvider,
    ) -> Result<CreatedId, OpenCodeError> {
        let binary = crate::opencode::resolve_binary().await.ok();
        let id = crate::local_models::add_provider(binary.as_ref(), req)
            .await
            .map_err(|e| bad_request(e.to_string()))?;
        recheck_opencode(&cx.harnesses).await;
        Ok(CreatedId { id })
    }
}

pub struct RemoveOpenCodeProvider;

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
        let state = &cx;
        state.opencode_signins.cancel_integration(&id).await;
        if let Some(record) = crate::local_models::providers()?.get(&id) {
            if matches!(
                record.credential,
                crate::local_models::ProviderCredential::Oauth
            ) {
                crate::opencode_signin::sign_out(&require_opencode().await?, &id).await?;
            }
        }
        crate::local_models::remove_provider(&id)?;
        recheck_opencode(&state.harnesses).await;
        Ok(OK)
    }
}

pub struct RemoveFoundProvider;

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
        let state = &cx;
        state.gates.reject_if_moving()?;
        if !crate::harness::opencode::is_found_provider_id(&id) {
            return Err(bad_request("Choose a provider your OpenCode has."));
        }
        if crate::local_models::providers()?.contains_key(&id)
            || crate::local_models::read()?.contains_key(&id)
        {
            return Err(bad_request(
                "OpenResearch added this provider. Remove it from its own row in Settings → Agents.",
            ));
        }

        let env_key = state
            .harnesses
            .turns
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
            crate::harness::opencode::delete_found_provider(&id)?;
            crate::agent_profiles::forget(&key)
        })
        .await
        .map_err(|e| anyhow!("Provider removal failed: {e}"))?
        .map_err(|error| {
            let status = if error
                .downcast_ref::<crate::harness::opencode::FoundProviderGone>()
                .is_some()
            {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::BAD_REQUEST
            };
            ApiError(status, error.to_string())
        })?;
        recheck_opencode(&state.harnesses).await;
        Ok(OK)
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeKey {
    pub api_key: String,
}

pub struct ReplaceOpenCodeKey;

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
        if !crate::local_models::providers()?.contains_key(&id) {
            return Err(not_found("provider").into());
        }
        crate::local_models::replace_key(&id, &req.api_key)
            .map_err(|e| bad_request(e.to_string()))?;
        recheck_opencode(&cx.harnesses).await;
        Ok(OK)
    }
}

pub struct OpenCodeIntegrations;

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
        Ok(crate::opencode_signin::integrations(&binary).await?)
    }
}

pub struct StartOpenCodeSignIn;

impl Command for StartOpenCodeSignIn {
    const NAME: &'static str = "opencode.signIn";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/opencode/sign-in";
    type Cx = Cx;
    type Path = ();
    type Input = crate::opencode_signin::SignIn;
    type Output = crate::opencode_signin::Started;
    type Error = OpenCodeError;

    async fn handle(
        cx: Cx,
        (): (),
        req: crate::opencode_signin::SignIn,
    ) -> Result<crate::opencode_signin::Started, OpenCodeError> {
        let binary = require_opencode().await?;
        Ok(cx
            .opencode_signins
            .start(&binary, req)
            .await
            .map_err(|e| bad_request(e.to_string()))?)
    }
}

pub struct OpenCodeSignInStatus;

impl Command for OpenCodeSignInStatus {
    const NAME: &'static str = "opencode.signInStatus";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/opencode/sign-in/{attempt}";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = crate::opencode_signin::Status;
    type Error = OpenCodeError;

    async fn handle(
        cx: Cx,
        attempt: String,
        (): (),
    ) -> Result<crate::opencode_signin::Status, OpenCodeError> {
        let state = &cx;
        let status = state
            .opencode_signins
            .status(&attempt)
            .ok_or_else(|| not_found("sign-in"))?;
        if matches!(status, crate::opencode_signin::Status::Complete) {
            recheck_opencode(&state.harnesses).await;
        }
        Ok(status)
    }
}

pub struct CancelOpenCodeSignIn;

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
        cx.opencode_signins.cancel(&attempt).await;
        Ok(OK)
    }
}

#[derive(Deserialize, JsonSchema)]
pub struct SignInCode {
    pub code: String,
}

pub struct OpenCodeSignInCode;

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
        let state = &cx;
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

#[derive(Deserialize, JsonSchema)]
pub struct SkillsQuery {
    pub harness: Option<String>,
    pub project: Option<String>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum SkillSource {
    Builtin,
    User,
    Project,
}

#[derive(Serialize, JsonSchema)]
#[schemars(rename = "SkillListing")]
pub struct SkillEntry {
    pub name: String,
    pub description: String,
    pub source: SkillSource,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(extend("x-nullable" = true))]
    pub plugin: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(extend("x-nullable" = true))]
    pub harness: Option<Option<String>>,
}

#[derive(Serialize, JsonSchema)]
pub struct SkillList {
    pub skills: Vec<SkillEntry>,
}

pub struct Skills;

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
            let project = q
                .project
                .as_deref()
                .and_then(|id| Store::open().ok()?.get_local_project(id).ok().flatten());
            let project_skills = project
                .as_ref()
                .map(|project| {
                    crate::user_skills::list_project_skills(
                        std::path::Path::new(&project.repo_path),
                        q.harness.as_deref(),
                    )
                })
                .unwrap_or_default();
            let project_names: HashSet<_> =
                project_skills.iter().map(|skill| &skill.name).collect();
            let mut skills: Vec<SkillEntry> = crate::skills::CATALOG
                .iter()
                .map(|s| SkillEntry {
                    name: s.name.to_owned(),
                    description: s.description.to_owned(),
                    source: SkillSource::Builtin,
                    plugin: None,
                    harness: None,
                })
                .collect();
            for s in crate::agent_skills::skills(crate::agent_skills::SkillSet::Local) {
                skills.push(SkillEntry {
                    name: s.name.to_owned(),
                    description: s.description(),
                    source: SkillSource::Builtin,
                    plugin: None,
                    harness: None,
                });
            }
            for s in crate::user_skills::list_for_harness(q.harness.as_deref()) {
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
pub struct SkillContent {
    pub name: String,
    pub content: String,
}

pub struct Skill;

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
        if crate::user_skills::parse_selection(&name).is_none() {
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
        if let Some(content) = crate::skills::instructions(&name, false, github_enabled) {
            return Ok(SkillContent { name, content });
        }
        let bundled = crate::agent_skills::skills(crate::agent_skills::SkillSet::Local)
            .into_iter()
            .find(|skill| skill.name == name);
        if let Some(content) =
            bundled.and_then(|skill| crate::user_skills::strip_frontmatter(skill.content))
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
            crate::user_skills::content(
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
pub struct UserSkillInfo {
    pub name: String,
    pub origin: Option<String>,
    pub bytes: u64,
    pub updated_at: i64,
}

impl UserSkillInfo {
    pub fn of(s: &crate::user_skills::UserSkill) -> Self {
        Self {
            name: s.name.clone(),
            origin: s.origin.clone(),
            bytes: s.bytes,
            updated_at: s.updated_at,
        }
    }
}

#[derive(Serialize, JsonSchema)]
pub struct UserSkillList {
    pub skills: Vec<UserSkillInfo>,
    pub discovery: Vec<crate::user_skills::SkillDiscovery>,
}

pub struct UserSkills;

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
            let (skills, discovery) = crate::user_skills::list();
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
pub struct FileUpload {
    pub filename: String,
    pub content_base64: String,
}

impl FileUpload {
    pub fn bytes(&self) -> Result<Vec<u8>, ApiError> {
        base64::engine::general_purpose::STANDARD
            .decode(self.content_base64.trim())
            .map_err(|e| bad_request(format!("invalid file data: {e}")))
    }
}

#[derive(Serialize, JsonSchema)]
pub struct SavedUserSkill {
    pub skill: UserSkillInfo,
}

pub struct UploadUserSkill;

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

        let saved = crate::user_skills::save_upload(&req.filename, &bytes).map_err(bad_request)?;

        Ok(SavedUserSkill {
            skill: UserSkillInfo::of(&saved),
        })
    }
}

#[derive(Deserialize, JsonSchema)]
pub struct ByName {
    pub name: String,
}

pub struct DeleteUserSkill;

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
        tokio::task::spawn_blocking(move || crate::user_skills::delete(&q.name))
            .await
            .map_err(|e| ApiError::from(anyhow!(e)))?
            .map_err(bad_request)?;
        Ok(OK)
    }
}

pub struct UserSkill;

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
            tokio::task::spawn_blocking(move || crate::user_skills::read_markdown(&lookup))
                .await
                .map_err(|e| ApiError::from(anyhow!(e)))?
                .map_err(bad_request)?
                .ok_or_else(|| not_found("skill"))?;
        Ok(SkillContent { name, content })
    }
}

#[derive(Deserialize, JsonSchema)]
pub struct SkillMarkdown {
    pub content: String,
}

pub struct UpdateUserSkill;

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
            crate::user_skills::update_markdown(&name, &req.content)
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
pub struct InstructionsFile {
    pub content: String,
    pub version: String,
    pub path: std::path::PathBuf,
}

impl InstructionsFile {
    pub fn of(path: &std::path::Path, snapshot: crate::chat::instructions::Snapshot) -> Self {
        Self {
            content: snapshot.content,
            version: snapshot.version,
            path: path.to_path_buf(),
        }
    }
}

pub struct Instructions;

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
        use crate::chat::instructions;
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
pub struct InstructionsEdit {
    pub content: String,
    pub base_version: String,
}

pub struct SaveInstructions;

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
        use crate::chat::instructions;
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
                ErrorBody::FileChanged(FileChanged {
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
pub struct LatexTemplate {
    pub name: String,
    pub entry: String,
    pub support_files: Vec<String>,
    pub bytes: u64,
    pub updated_at: i64,
}

impl LatexTemplate {
    pub fn of(t: &crate::latex_templates::LatexTemplate) -> Self {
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
pub struct LatexTemplateList {
    pub templates: Vec<LatexTemplate>,
}

pub struct LatexTemplates;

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
            templates: crate::latex_templates::list()
                .iter()
                .map(LatexTemplate::of)
                .collect(),
        })
    }
}

#[derive(Serialize, JsonSchema)]
pub struct SavedLatexTemplate {
    pub template: LatexTemplate,
}

pub struct UploadLatexTemplate;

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
        let saved =
            crate::latex_templates::save_upload(&req.filename, &bytes).map_err(bad_request)?;
        Ok(SavedLatexTemplate {
            template: LatexTemplate::of(&saved),
        })
    }
}

pub struct DeleteLatexTemplate;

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
        crate::latex_templates::delete(&q.name).map_err(bad_request)?;
        Ok(OK)
    }
}
