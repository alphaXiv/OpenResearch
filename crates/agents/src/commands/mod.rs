pub mod acp;
pub mod model_feed;
pub mod models;
pub mod opencode;
pub mod profiles;
pub mod setup;
pub mod usage;

use std::sync::Arc;

use api::{
    not_found, Agent, ApiError, Command, Empty, ErrorBody, ErrorDetail, Host, Method,
    ProjectIdPath, StatusCode, UnlistedCode,
};
use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use system::error::{Context, Result};

use crate::catalog::Catalog;
use agents_contract::Harness;
use agents_opencode::signin::SignIns;

type RemoveInstall =
    dyn Fn(String) -> BoxFuture<'static, std::result::Result<(), ApiError>> + Send + Sync;
type AgentsUsed = Vec<(Harness, Option<String>)>;
type LiftUsageLimit = dyn Fn(&Harness, Option<&str>) + Send + Sync;

pub struct Wiring {
    pub remove_install: Box<RemoveInstall>,
    pub lift_usage_limit: Box<LiftUsageLimit>,
    pub record_antigravity_invocation: fn(&Value, Option<&str>) -> Result<()>,
    pub chat_agents_used: fn() -> Result<AgentsUsed>,
}

#[derive(Clone)]
pub struct Cx {
    pub catalog: Arc<Catalog>,
    pub sign_ins: Arc<SignIns>,
    pub host: Arc<dyn Host>,
    pub wiring: Arc<Wiring>,
}

pub enum OpenCodeError {
    Unlisted(UnlistedCode, String),
    Api(ApiError),
}

impl ErrorBody for OpenCodeError {
    fn status(&self) -> StatusCode {
        match self {
            Self::Unlisted(..) => StatusCode::BAD_REQUEST,
            Self::Api(error) => error.status(),
        }
    }

    fn detail(self) -> ErrorDetail {
        match self {
            Self::Unlisted(code, error) => ErrorDetail::Unlisted { error, code },
            Self::Api(error) => error.detail(),
        }
    }
}

impl From<system::error::Error> for OpenCodeError {
    fn from(error: system::error::Error) -> Self {
        Self::Api(error.into())
    }
}

impl From<ApiError> for OpenCodeError {
    fn from(error: ApiError) -> Self {
        Self::Api(error)
    }
}

impl schemars::JsonSchema for OpenCodeError {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "OpenCodeError".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "anyOf": [
                {
                    "type": "object",
                    "properties": {
                        "error": { "type": "string" },
                        "code": generator.subschema_for::<UnlistedCode>(),
                    },
                    "required": ["error", "code"],
                },
                generator.subschema_for::<ApiError>(),
            ],
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct EntryPath {
    id: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct CreatedId {
    pub id: String,
}

#[derive(Serialize, Deserialize, Default, schemars::JsonSchema)]
pub struct HarnessQuery {
    pub refresh: Option<u8>,
    pub retry: Option<u8>,
    #[schemars(with = "Option<String>")]
    pub harness: Option<Harness>,
}

#[derive(Serialize, Deserialize)]
#[serde(transparent)]
pub struct HarnessEntry(Value);

impl schemars::JsonSchema for HarnessEntry {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Harness".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let label = generator.subschema_for::<agents_shared::accounts::profiles::LabelView>();
        let strings = schemars::json_schema!({ "type": "array", "items": { "type": "string" } });
        let found = schemars::json_schema!({
            "type": "array",
            "items": {
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "name": { "type": "string" },
                    "baseUrl": { "type": "string" },
                    "npm": { "type": "string" },
                    "env": strings,
                    "sources": {
                        "type": "array",
                        "items": { "enum": ["auth", "config", "env", "catalog"] },
                    },
                    "configPath": { "type": "string" },
                    "removable": { "type": "boolean" },
                    "label": label,
                },
                "required": ["id", "sources", "removable"],
            },
        });
        let mut properties = serde_json::json!({
            "id": generator.subschema_for::<Harness>(),
            "profile": generator.subschema_for::<agents_shared::accounts::profiles::ProfileView>(),
            "label": label,
            "off": { "type": "boolean" },
            "hasChats": { "type": "boolean" },
            "foundProviders": found,
            "offProviders": strings,
            "name": { "type": "string" },
            "installed": { "type": "boolean" },
            "installBroken": { "type": "boolean" },
            "binPath": { "type": "string" },
            "managed": { "type": "boolean" },
            "version": { "type": "string" },
            "authenticated": { "type": "boolean" },
            "authState": generator.subschema_for::<agents_contract::HarnessAuthState>(),
            "authMethod": { "enum": ["oauth", "apiKey", "thirdParty", "local"] },
            "authProvider": { "type": "string" },
            "loginEligible": { "type": "boolean" },
            "authCheckFailed": { "type": "boolean" },
            "accountLoading": { "type": "boolean" },
            "account": { "type": "string" },
            "accountName": { "type": "string" },
        });
        let rest = serde_json::json!({
            "org": { "type": "string" },
            "plan": { "type": "string" },
            "agentReady": { "type": "boolean" },
            "agentNote": { "type": "string" },
            "setupUrl": { "type": "string" },
            "authEnvKey": { "type": "string" },
            "needsConnectionAdapter": { "type": "boolean" },
            "adapterMissing": { "type": "boolean" },
            "logo": { "type": "string" },
            "needsConfigRepair": { "type": "boolean" },
            "supportsSteering": { "type": "boolean" },
            "supportsCompaction": { "type": "boolean" },
            "catalogPending": { "type": "boolean" },
            "catalogEmpty": { "type": "boolean" },
            "fullAccessNeedsRootConsent": { "type": "boolean" },
            "models": {
                "type": "array",
                "items": generator.subschema_for::<agents_shared::detect::ModelView>(),
            },
            "defaultModel": { "type": "string" },
            "options": generator.subschema_for::<agents_contract::options::HarnessOptions>(),
        });
        if let (Some(properties), Value::Object(rest)) = (properties.as_object_mut(), rest) {
            properties.extend(rest);
        }
        schemars::json_schema!({
            "type": "object",
            "properties": properties,
            "required": [
                "id",
                "name",
                "installed",
                "installBroken",
                "authenticated",
                "authState",
                "agentReady",
                "supportsSteering",
                "supportsCompaction",
                "models",
            ],
        })
    }
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
pub struct HarnessList {
    harnesses: Vec<HarnessEntry>,
}

pub struct HarnessSnapshot;

impl Command for HarnessSnapshot {
    const NAME: &'static str = "harnesses.snapshot";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/harnesses/{id}/snapshot";
    type Path = EntryPath;
    type Input = ();
    type Output = HarnessEntry;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        _: Cx,
        EntryPath { id }: EntryPath,
        (): (),
    ) -> std::result::Result<HarnessEntry, ApiError> {
        let harness: Harness = id.parse().map_err(|_| not_found("harness"))?;
        let info = crate::registry::detect(&harness, crate::registry::Depth::Snapshot)
            .await
            .ok_or_else(|| not_found("harness"))?;
        Ok(HarnessEntry(json!(info)))
    }
}

pub struct ListHarnesses;

impl Command for ListHarnesses {
    const NAME: &'static str = "harnesses.list";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/harnesses";
    const AGENT: Agent = Agent::CLI;
    type Path = ();
    type Input = HarnessQuery;
    type Output = HarnessList;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(cx: Cx, (): (), q: HarnessQuery) -> std::result::Result<HarnessList, ApiError> {
        let mut payload = cx.catalog.payload(&q).await;
        let hidden = account::ui_state(&store::Store::open()?)?.hidden_agents;
        let used = (cx.wiring.chat_agents_used)()?;
        for entry in payload["harnesses"].as_array_mut().into_iter().flatten() {
            entry["off"] = json!(crate::models::routes::turned_off(entry, &hidden));
            let profile = entry["profile"]["id"].as_str();
            let Some(harness) = entry["id"]
                .as_str()
                .and_then(|id| id.parse::<Harness>().ok())
            else {
                continue;
            };
            entry["hasChats"] =
                json!(used
                    .iter()
                    .any(|(used_harness, used)| *used_harness == harness
                        && used.as_deref() == profile));
            if harness == Harness::OpenCode && entry["profile"].is_null() {
                entry["offProviders"] = json!(crate::models::routes::off_providers(entry, &hidden));
            }
            crate::models::routes::name_models(&harness, &mut entry["models"]);
            if harness == Harness::ClaudeCode {
                entry["fullAccessNeedsRootConsent"] = json!(
                    agents_claude::full_access() == agents_claude::FullAccess::NeedsRootConsent
                );
            }
        }
        if let Some(entries) = payload["harnesses"].as_array_mut() {
            entries.retain(|entry| {
                let is_grok_build = entry["id"] == "cursor"
                    && entry["version"]
                        .as_str()
                        .is_some_and(|version| version.starts_with("grok "));
                !is_grok_build || entry["hasChats"] == true
            });
        }
        Ok(serde_json::from_value(payload).map_err(system::error::Error::from)?)
    }
}

pub struct AllowClaudeRootFullAccess;

impl Command for AllowClaudeRootFullAccess {
    const NAME: &'static str = "harnesses.claude.allowRootFullAccess";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/harnesses/claude-code/root-full-access";
    type Path = ();
    type Input = ();
    type Output = Empty;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(cx: Cx, (): (), (): ()) -> std::result::Result<Empty, ApiError> {
        system::settings::update(|settings| settings.claude_root_full_access = Some(true))
            .context("could not save the full access confirmation")?;
        cx.catalog.changed();
        Ok(Empty {})
    }
}

pub struct RemoveHarnessInstall;

impl Command for RemoveHarnessInstall {
    const NAME: &'static str = "harnesses.install.remove";
    const METHOD: Option<Method> = Some(Method::DELETE);
    const PATH: &'static str = "/api/harnesses/{id}/install";
    type Path = ProjectIdPath;
    type Input = ();
    type Output = ();
    type Error = ApiError;
    type Cx = Cx;

    fn status(_: &()) -> StatusCode {
        StatusCode::NO_CONTENT
    }

    async fn handle(
        cx: Cx,
        ProjectIdPath { id }: ProjectIdPath,
        (): (),
    ) -> std::result::Result<(), ApiError> {
        (cx.wiring.remove_install)(id).await
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct AgentStatusReply {
    running: bool,
    agents: Vec<agents_opencode::AgentStatus>,
}

pub struct AgentStatus;

impl Command for AgentStatus {
    const NAME: &'static str = "agent.status";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/agent/status";
    type Path = ();
    type Input = ();
    type Output = AgentStatusReply;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(_: Cx, (): (), (): ()) -> std::result::Result<AgentStatusReply, ApiError> {
        let agents = agents_opencode::host().status().await;
        Ok(AgentStatusReply {
            running: !agents.is_empty(),
            agents,
        })
    }
}
