use api::{bad_request, Agent, ApiError, Command, Empty, Method, OkReply, OK};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use system::error::anyhow;

use super::{CreatedId, Cx, EntryPath};
use agents_contract::Harness;

#[derive(Deserialize, schemars::JsonSchema)]
pub struct CreateAgentProfileReq {
    #[schemars(with = "String")]
    harness: Harness,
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
        cx.host.admit(api::Admit::DataDir)?;
        let id = tokio::task::spawn_blocking(move || {
            crate::profiles::create(&req.harness, &req.name, req.icon)
        })
        .await
        .map_err(|e| anyhow!("Agent account creation failed: {e}"))?
        .map_err(bad_request)?;
        cx.catalog.changed();
        Ok(CreatedId { id })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SetAgentProfileKeyReq {
    pub api_key: String,
}

pub struct SetAgentProfileKey;

impl Command for SetAgentProfileKey {
    const NAME: &'static str = "agentProfiles.setKey";
    const METHOD: Option<Method> = Some(Method::PUT);
    const PATH: &'static str = "/api/agent-profiles/{id}/key";
    type Path = EntryPath;
    type Input = SetAgentProfileKeyReq;
    type Output = OkReply;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        EntryPath { id }: EntryPath,
        req: SetAgentProfileKeyReq,
    ) -> std::result::Result<OkReply, ApiError> {
        use tokio::io::AsyncWriteExt;

        cx.host.admit(api::Admit::DataDir)?;
        let profile = (id != Harness::Codex.to_string()).then_some(id.as_str());
        if profile.is_some_and(|id| crate::profiles::harness_of(id) != Some(Harness::Codex)) {
            return Err(bad_request("Choose an existing OpenAI Codex account"));
        }
        let key = req.api_key.trim();
        if key.is_empty() {
            return Err(bad_request("Enter your OpenAI API key."));
        }
        let bin = agents_codex::find_codex()
            .ok_or_else(|| bad_request("Install OpenAI Codex before adding an OpenAI API key."))?;
        let agent = crate::registry::require(&Harness::Codex)?;
        let env = match profile {
            Some(id) => crate::profiles::login_env(id).map_err(bad_request)?,
            None => agent.login_env(None)?,
        };
        if env.is_empty() {
            return Err(bad_request(
                "This Codex account uses your own Codex sign-in. To use an API key here, add another Codex account.",
            ));
        }

        let mut command = system::process::tokio_command(&bin);
        command.args(["login", "--with-api-key"]);
        agents_shared::prepare_env(&mut command);
        command
            .envs(env)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        let mut child = command
            .spawn()
            .map_err(|e| anyhow!("Could not run {} login: {e}", bin.display()))?;
        let mut stdin = child.stdin.take().expect("stdin is piped");
        stdin
            .write_all(key.as_bytes())
            .await
            .map_err(|e| anyhow!("Could not pass the API key to codex login: {e}"))?;
        drop(stdin);
        let output =
            tokio::time::timeout(std::time::Duration::from_secs(30), child.wait_with_output())
                .await
                .map_err(|_| {
                    anyhow!("codex login --with-api-key did not finish within 30 seconds")
                })?
                .map_err(|e| anyhow!("codex login --with-api-key failed: {e}"))?;
        if !output.status.success() {
            let said = String::from_utf8_lossy(&output.stderr);
            let said = said.trim();
            return Err(anyhow!(
                "Codex couldn't save the API key ({}): {}",
                output.status,
                if said.is_empty() {
                    "it printed no error"
                } else {
                    said
                }
            )
            .into());
        }

        agent.sign_in_finished(profile).await;
        cx.catalog.refresh(&Harness::Codex, false).await;
        crate::usage::PLANS.accounts_changed();
        cx.host.usage_changed();
        Ok(OK)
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
        state.host.admit(api::Admit::DataDir)?;
        let relabels = tokio::task::spawn_blocking(move || crate::profiles::edit(&key, &edit))
            .await
            .map_err(|e| anyhow!("Agent update failed: {e}"))?
            .map_err(bad_request)?;
        if relabels {
            state.catalog.recheck_local_models().await;
        } else {
            state.catalog.changed();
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
        cx.host.admit(api::Admit::DataDir)?;
        let harness = crate::profiles::harness_of(&id)
            .ok_or_else(|| bad_request("Choose an existing agent account"))?;
        if let Ok(env) = crate::profiles::login_env(&id) {
            let bin = if harness == Harness::ClaudeCode {
                agents_claude::find_claude()
            } else {
                agents_codex::find_codex()
            };
            if let Some(bin) = bin {
                let mut command = system::process::tokio_command(bin);
                if harness == Harness::ClaudeCode {
                    command
                        .args(agents_claude::profile_args())
                        .args(["auth", "logout"]);
                } else {
                    command.arg("logout");
                }
                agents_shared::prepare_env(&mut command);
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
        cx.catalog.changed();
        crate::usage::PLANS.accounts_changed();
        cx.host.usage_changed();
        Ok(OK)
    }
}
