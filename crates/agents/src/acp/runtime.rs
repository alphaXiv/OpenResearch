use serde::Serialize;

use system::error::{bail, Result};
pub use system::settings::AcpDefinition as Definition;

mod client;
mod delegated;
pub mod host;
mod launch;
mod one_shot;
pub mod wire;

pub(super) use launch::conclusive_launch_failure;
pub use one_shot::{one_shot, stop_one_shots};

fn initialization() -> agent_client_protocol::schema::v1::InitializeRequest {
    use agent_client_protocol::schema::{
        v1::{ClientCapabilities, FileSystemCapabilities, InitializeRequest},
        ProtocolVersion,
    };
    InitializeRequest::new(ProtocolVersion::V1).client_capabilities(
        ClientCapabilities::new()
            .fs(FileSystemCapabilities::new()
                .read_text_file(true)
                .write_text_file(true))
            .terminal(true),
    )
}

pub fn definitions() -> Vec<Definition> {
    system::settings::load_settings()
        .map(|settings| settings.acp_harnesses)
        .unwrap_or_default()
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Preset {
    #[serde(flatten)]
    pub launch: Definition,
    pub setup_url: &'static str,
    pub needs_connection_adapter: bool,
}

struct Builtin {
    id: &'static str,
    /// The label telemetry sends in place of `id`; analytics rows group by it, so it never changes.
    telemetry: &'static str,
    name: &'static str,
    executable: &'static str,
    arguments: &'static [&'static str],
    setup_url: &'static str,
}

const BUILTINS: &[Builtin] = &[
    Builtin {
        id: "acp:dee4a440-fd64-4217-a4a7-1d4c148c0dd1",
        telemetry: "acp:deepseek-harness",
        name: "DeepSeek Harness",
        executable: "dsh",
        arguments: &["--profile", "acp"],
        setup_url: "https://github.com/deepseek-ai/deepseek-harness",
    },
    Builtin {
        id: "acp:a8b48911-e95c-42cb-bc35-bab3aa83e5e2",
        telemetry: "acp:kimi",
        name: "Kimi Code",
        executable: "kimi",
        arguments: &["acp"],
        setup_url: "https://www.kimi.com/code/docs/en/kimi-code-cli/",
    },
    Builtin {
        id: "acp:1dba9897-707b-4cd8-b595-c8c26115f563",
        telemetry: "acp:minimax",
        name: "MiniMax Code",
        executable: "mcode",
        arguments: &["acp"],
        setup_url: "https://github.com/MiniMax-AI/minimax-code",
    },
    Builtin {
        id: "acp:2f1639e0-3f0f-4594-bb5b-a4078c36d5a4",
        telemetry: "acp:zcode",
        name: "ZCode",
        executable: "zcode-acp-server",
        arguments: &[],
        setup_url: "https://github.com/william0wang/zcode-acp#install",
    },
    Builtin {
        id: "acp:467b1900-c3c3-47c1-8b87-09389e1c44b5",
        telemetry: "acp:pi",
        name: "Pi",
        executable: "pi-acp",
        arguments: &[],
        setup_url: "https://github.com/svkozak/pi-acp#install",
    },
    Builtin {
        id: "acp:3d392186-692e-4b90-93b4-bb398f40007a",
        telemetry: "acp:oh-my-pi",
        name: "oh-my-pi",
        executable: "omp",
        arguments: &["acp"],
        setup_url: "https://github.com/can1357/oh-my-pi#install",
    },
    Builtin {
        id: "acp:565e351e-62c7-488f-a58a-914d30cc5776",
        telemetry: "acp:devin",
        name: "Devin CLI",
        executable: "devin",
        arguments: &["acp"],
        setup_url: "https://docs.devin.ai/cli",
    },
    Builtin {
        id: "acp:ac7f713b-b520-40d2-9b56-75deca1574c7",
        telemetry: "acp:grok",
        name: "Grok Build",
        executable: "grok",
        arguments: &["agent", "stdio"],
        setup_url: "https://github.com/xai-org/grok-build",
    },
    Builtin {
        id: "acp:c33b22bc-6d2e-44c6-a5d6-117dd6722f7f",
        telemetry: "acp:fx",
        name: "fx",
        executable: "fx",
        arguments: &["acp"],
        setup_url: "https://fx.sh/docs/using-fx/acp",
    },
];

pub fn telemetry_id(id: &str) -> Option<&'static str> {
    BUILTINS
        .iter()
        .find(|builtin| id == builtin.id || id == builtin.telemetry)
        .map(|builtin| builtin.telemetry)
}

pub fn presets() -> Vec<Preset> {
    BUILTINS
        .iter()
        .filter(|builtin| !(cfg!(windows) && builtin.executable == "fx"))
        .map(|builtin| Preset {
            needs_connection_adapter: matches!(builtin.executable, "pi-acp" | "zcode-acp-server"),
            launch: Definition {
                id: builtin.id.into(),
                name: builtin.name.into(),
                executable: builtin.executable.into(),
                arguments: builtin
                    .arguments
                    .iter()
                    .map(|argument| (*argument).into())
                    .collect(),
                unknown: Default::default(),
            },
            setup_url: builtin.setup_url,
        })
        .collect()
}

pub fn registered_definitions() -> Vec<Definition> {
    let mut saved = definitions();
    saved.extend(presets().into_iter().map(|preset| preset.launch));
    saved
}

pub fn catalog_definitions() -> Vec<Definition> {
    let mut saved = definitions();
    let presets: Vec<Definition> = presets()
        .into_iter()
        .map(|preset| preset.launch)
        .filter(|launch| !saved.iter().any(|saved| same_launch(saved, launch)))
        .collect();
    saved.extend(presets);
    saved
}

pub fn same_launch(a: &Definition, b: &Definition) -> bool {
    let executable = |definition: &Definition| {
        executable_path(&definition.executable)
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_else(|| definition.executable.clone())
    };
    a.arguments == b.arguments && executable(a) == executable(b)
}

pub fn executable_path(executable: &str) -> Option<std::path::PathBuf> {
    let own = user_executable_path(executable);
    if std::path::Path::new(executable).is_absolute() {
        return own;
    }
    crate::managed::preferred(executable, own)
}

pub fn user_executable_path(executable: &str) -> Option<std::path::PathBuf> {
    let path = std::path::Path::new(executable);
    if path.is_absolute() {
        return path.is_file().then(|| path.to_path_buf());
    }
    let own = system::config::home_dir().into_iter().flat_map(|home| {
        [
            ".grok/bin",
            ".devin/bin",
            ".minimax-code/bin",
            ".zcode/runtime/bin",
        ]
        .map(|directory| home.join(directory))
    });
    system::shell_env::installs(executable, own)
        .into_iter()
        .next()
}

pub fn save(definition: Definition, create: bool) -> Result<()> {
    definition.validate()?;
    if presets()
        .iter()
        .any(|preset| preset.launch.id == definition.id)
    {
        bail!("Built-in coding agents cannot be edited; add a custom configuration instead");
    }
    let mut found = false;
    system::settings::mutate_settings(|settings| {
        if let Some(saved) = settings
            .acp_harnesses
            .iter_mut()
            .find(|saved| saved.id == definition.id)
        {
            found = true;
            if !create {
                let unknown = std::mem::take(&mut saved.unknown);
                *saved = Definition {
                    unknown,
                    ..definition.clone()
                };
            }
        } else if create {
            settings.acp_harnesses.push(definition);
        }
    })?;
    if create && found {
        bail!("An ACP agent with this ID already exists");
    }
    if !create && !found {
        bail!("This ACP agent no longer exists");
    }
    Ok(())
}

pub fn remove(id: &str) -> Result<()> {
    system::settings::mutate_settings(|settings| {
        settings.acp_harnesses.retain(|saved| saved.id != id)
    })?;
    Ok(())
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum TestStatus {
    Connected,
}

pub enum AgentInfo {}

impl schemars::JsonSchema for AgentInfo {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "AcpAgentInfo".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "object",
            "properties": {
                "name": { "type": "string" },
                "title": { "type": ["string", "null"] },
                "version": { "type": "string" },
            },
        })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TestResult {
    pub status: TestStatus,
    #[schemars(with = "Option<AgentInfo>")]
    pub agent_info: serde_json::Value,
    #[schemars(with = "Option<serde_json::Map<String, serde_json::Value>>")]
    pub capabilities: serde_json::Value,
    #[schemars(with = "Option<String>", regex(pattern = "^acp:"))]
    pub harness_id: Option<String>,
}

pub async fn test_connection(definition: &Definition) -> Result<TestResult> {
    definition.validate()?;
    let cwd = std::env::current_dir().map_err(|error| {
        system::error::anyhow!(
            "Could not read the working directory for {}: {error}",
            definition.name
        )
    })?;
    let client = launch::spawn_here(definition, &cwd, &definition.id).await?;
    let result = TestResult {
        status: TestStatus::Connected,
        agent_info: client.initialized["agentInfo"].clone(),
        capabilities: client.initialized["agentCapabilities"].clone(),
        harness_id: None,
    };
    client.shutdown().await;
    Ok(result)
}

struct Directory(std::path::PathBuf);

impl Directory {
    fn create(id: &str) -> Result<Self> {
        let cwd = std::env::temp_dir().join(id);
        #[cfg(unix)]
        let created = {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new().mode(0o700).create(&cwd)
        };
        #[cfg(not(unix))]
        let created = std::fs::create_dir(&cwd);
        created.map_err(|error| {
            system::error::anyhow!(
                "Could not create a working directory at {}: {error}",
                cwd.display()
            )
        })?;
        Ok(Self(cwd))
    }

    /// Removes the directory once its child has exited. Windows can hold the
    /// child's working directory for a moment after the exit, so this retries for
    /// about three seconds.
    async fn remove(self) {
        let mut delay = std::time::Duration::from_millis(100);
        for _ in 0..5 {
            if std::fs::remove_dir_all(&self.0).is_ok() || !self.0.exists() {
                return;
            }
            tokio::time::sleep(delay).await;
            delay *= 2;
        }
        if let Err(error) = std::fs::remove_dir_all(&self.0) {
            if self.0.exists() {
                eprintln!(
                    "orx up: could not remove the agent's directory {}: {error}",
                    self.0.display()
                );
            }
        }
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub async fn discover_models(definition: &Definition) -> Result<serde_json::Value> {
    let id = format!("acp-catalog-{}", uuid::Uuid::new_v4());
    let directory = Directory::create(&id)?;
    let models = async {
        let cwd = &directory.0;
        let client = launch::spawn_here(definition, cwd, &id).await?;
        let response = tokio::time::timeout(
            std::time::Duration::from_secs(20),
            client.request(
                "session/new",
                agent_client_protocol::schema::v1::NewSessionRequest::new(cwd),
            ),
        )
        .await;
        client.shutdown().await;
        response.map_err(|_| system::error::anyhow!("Loading the agent's models timed out"))?
    }
    .await;
    directory.remove().await;
    models
}

pub fn alphaxiv_mcp_servers(
) -> system::error::Result<Vec<agent_client_protocol::schema::v1::McpServer>> {
    use agent_client_protocol::schema::v1::{McpServer, McpServerStdio};
    Ok(vec![McpServer::Stdio(
        McpServerStdio::new("alphaxiv", system::paths::spawnable_exe()?)
            .args(vec!["alphaxiv-mcp".to_owned()]),
    )])
}
