use std::path::PathBuf;

use std::time::Duration;

use serde::Serialize;

use serde_json::{json, Value};

use crate::error::{anyhow, Result};

use crate::harness::PermissionMode;

use crate::native_store::NativeStore;

#[path = "opencode_runtime.rs"]
pub mod runtime;

pub use runtime::{
    resolve_binary, resolve_binary_at, start_server, user_binary, AgentEndpoint, ResolvedBinary,
    ServerChild,
};

pub const HARNESS: &str = "opencode";

pub const PLAYBOOK_REL: &str = ".openresearch/agent/autoresearch-local.md";

pub const CHAT_FORMAT_REL: &str = ".openresearch/agent/chat-format.md";

pub const HEALTH_TIMEOUT: Duration = Duration::from_secs(30);

pub const COMPACTION_TIMEOUT: Duration = Duration::from_secs(300);

pub const ADOPT_TIMEOUT: Duration = Duration::from_secs(10);

pub struct ResolvedRuntime {
    pub binary: ResolvedBinary,
    pub database: PathBuf,
    pub store: NativeStore,
}

pub fn opencode_candidates() -> Vec<PathBuf> {
    let own = crate::config::home_dir().map(|home| home.join(".opencode").join("bin"));
    crate::harness::unique_bins(
        crate::shell_env::installs("opencode", own)
            .into_iter()
            .map(|path| crate::paths::canonicalize(&path).unwrap_or(path))
            .collect(),
    )
}

pub fn steer_inbox_id(steer_id: &str) -> String {
    format!("msg_{}", steer_id.trim_start_matches("q_").replace('-', ""))
}

pub fn not_found() -> crate::error::Error {
    anyhow!(
        "opencode not found (checked PATH and ~/.opencode/bin/opencode). \
         Install OpenCode from OpenResearch's coding agent settings."
    )
}

pub fn find_opencode() -> Result<PathBuf> {
    crate::harness::managed::installed("opencode")
        .map(|(bin, _)| bin)
        .or_else(|| opencode_candidates().into_iter().next())
        .ok_or_else(not_found)
}

pub fn agent_log_path() -> PathBuf {
    crate::data_dir::data_dir().join("agent-opencode.log")
}

pub fn plural(count: usize, singular: &str, plural: &str) -> String {
    format!("{count} {}", if count == 1 { singular } else { plural })
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentStatus {
    pub running: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

pub fn asks(mode: PermissionMode) -> &'static [&'static str] {
    match mode {
        PermissionMode::Ask => &[
            "edit",
            "bash",
            "webfetch",
            "websearch",
            "external_directory",
        ],
        PermissionMode::Auto => &["bash", "external_directory"],
        _ => &[],
    }
}

pub fn launch_config(cmd: &tokio::process::Command) -> Option<String> {
    use sha2::{Digest, Sha256};
    cmd.as_std()
        .get_envs()
        .find(|(name, _)| *name == "OPENCODE_CONFIG_CONTENT")
        .and_then(|(_, value)| value)
        .map(|value| format!("{:x}", Sha256::digest(value.as_encoded_bytes())))
}

pub async fn verify_generation_models(endpoint: &AgentEndpoint, model: &str) -> Result<()> {
    verify_generation_models_with_timeout(endpoint, model, Duration::from_secs(30)).await
}

pub async fn verify_generation_models_with_timeout(
    endpoint: &AgentEndpoint,
    model: &str,
    timeout: Duration,
) -> Result<()> {
    let path = "/api/agent";
    let mut mismatch = None;
    tokio::time::timeout(timeout, async {
        loop {
            let response: Value = endpoint.client.get(format!("{}{path}", endpoint.base_url))
                .send().await?.error_for_status()?.json().await?;
            let agents = response.get("data").and_then(Value::as_array)
                .ok_or_else(|| anyhow!("OpenCode returned no effective agent configuration"))?;
            if agents.is_empty() {
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
            mismatch = None;
            for name in ["title", "compaction"] {
                let Some(agent) = agents.iter().find(|agent| agent["id"] == name) else {
                    continue;
                };
                let configured = agent.get("model");
                let actual = configured.and_then(|value| Some(format!("{}/{}",
                    value.get("providerID")?.as_str()?, value.get("id")?.as_str()?)));
                if actual.as_deref() != Some(model) {
                    mismatch = Some(name);
                    break;
                }
            }
            if mismatch.is_none() {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }).await.map_err(|_| match mismatch {
        Some(name) => anyhow!("OpenCode's effective {name} model does not match the selected model. Check managed OpenCode settings."),
        None => anyhow!("OpenCode agent configuration timed out"),
    })?
}

pub async fn compact_v2(
    endpoint: &AgentEndpoint,
    native_id: &str,
    provider: &str,
    model: &str,
) -> Result<()> {
    let base = format!("{}/api/session/{native_id}", endpoint.base_url);
    endpoint
        .client
        .post(format!("{base}/model"))
        .json(&json!({"model":{"providerID":provider,"id":model}}))
        .send()
        .await?
        .error_for_status()?;
    let admitted: Value = endpoint
        .client
        .post(format!("{base}/compact"))
        .json(&json!({}))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let id = admitted
        .pointer("/data/id")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("OpenCode compaction response has no id"))?;
    tokio::time::timeout(COMPACTION_TIMEOUT, async {
        loop {
            let response = endpoint
                .client
                .get(format!("{base}/message/{id}"))
                .send()
                .await?;
            if response.status() != reqwest::StatusCode::NOT_FOUND {
                let message: Value = response.error_for_status()?.json().await?;
                match message.pointer("/data/status").and_then(Value::as_str) {
                    Some("completed") => return Ok(()),
                    Some("failed") => {
                        return Err(anyhow!(
                            "OpenCode compaction failed: {}",
                            message
                                .pointer("/data/error/message")
                                .and_then(Value::as_str)
                                .unwrap_or("unknown error")
                        ))
                    }
                    _ => {}
                }
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    })
    .await
    .map_err(|_| anyhow!("OpenCode compaction timed out"))?
}

pub enum SummarizeOutcome {
    Compacted,
    NoServer,
    NoModel,
    ModelChanged,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct InterruptedSteers {
    pub read: Vec<String>,
    pub retained: Vec<String>,
    pub unknown: Vec<String>,
    pub unknown_reason: Option<String>,
}
