use api::{bad_request, Agent, ApiError, Command, Empty, Method, OkReply, OK};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use system::error::anyhow;

use super::{CreatedId, Cx, EntryPath};

#[derive(Deserialize, schemars::JsonSchema)]
pub struct CreateAgentProfileReq {
    harness: String,
    name: String,
    icon: Option<Value>,
}

pub struct CreateAgentProfile;

impl Command for CreateAgentProfile {
    const NAME: &'static str = "agentProfiles.create";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/agent-profiles";
    type Path = ();
    type Input = CreateAgentProfileReq;
    type Output = CreatedId;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        (): (),
        req: CreateAgentProfileReq,
    ) -> std::result::Result<CreatedId, ApiError> {
        cx.app.reject_if_moving()?;
        let id = tokio::task::spawn_blocking(move || {
            crate::profiles::create(&req.harness, &req.name, req.icon)
        })
        .await
        .map_err(|e| anyhow!("Agent account creation failed: {e}"))?
        .map_err(bad_request)?;
        cx.app.catalog_changed();
        Ok(CreatedId { id })
    }
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
pub struct AgentKeyPath {
    pub key: String,
}

pub struct EditAgent;

impl Command for EditAgent {
    const NAME: &'static str = "agents.edit";
    const METHOD: Option<Method> = Some(Method::PATCH);
    const PATH: &'static str = "/api/agents/{key}";
    const AGENT: Agent = Agent::CLI;
    type Path = AgentKeyPath;
    type Input = crate::profiles::Edit;
    type Output = Empty;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        AgentKeyPath { key }: AgentKeyPath,
        edit: crate::profiles::Edit,
    ) -> std::result::Result<Empty, ApiError> {
        let state = cx;
        state.app.reject_if_moving()?;
        let relabels = tokio::task::spawn_blocking(move || crate::profiles::edit(&key, &edit))
            .await
            .map_err(|e| anyhow!("Agent update failed: {e}"))?
            .map_err(bad_request)?;
        if relabels {
            state.app.recheck_opencode().await;
        } else {
            state.app.catalog_changed();
        }
        Ok(Empty {})
    }
}

pub struct DeleteAgentProfile;

impl Command for DeleteAgentProfile {
    const NAME: &'static str = "agentProfiles.delete";
    const METHOD: Option<Method> = Some(Method::DELETE);
    const PATH: &'static str = "/api/agent-profiles/{id}";
    type Path = EntryPath;
    type Input = ();
    type Output = OkReply;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        EntryPath { id }: EntryPath,
        (): (),
    ) -> std::result::Result<OkReply, ApiError> {
        cx.app.reject_if_moving()?;
        let harness = crate::profiles::harness_of(&id)
            .ok_or_else(|| bad_request("Choose an existing agent account"))?;
        if let Ok(env) = crate::profiles::login_env(&id) {
            let bin = if harness == "claude-code" {
                crate::claude::find_claude()
            } else {
                crate::codex::find_codex()
            };
            if let Some(bin) = bin {
                let mut command = system::process::tokio_command(bin);
                if harness == "claude-code" {
                    command
                        .args(crate::claude::profile_args())
                        .args(["auth", "logout"]);
                } else {
                    command.arg("logout");
                }
                crate::kit::prepare_env(&mut command);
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
        tokio::task::spawn_blocking(move || crate::profiles::remove(&id))
            .await
            .map_err(|e| anyhow!("Agent account removal failed: {e}"))?
            .map_err(bad_request)?;
        cx.app.catalog_changed();
        crate::usage::PLANS.accounts_changed();
        cx.app.usage_changed();
        Ok(OK)
    }
}
