use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use tokio::process::Command;

use crate::api::OrxTools;
use crate::detect::read_json;
use crate::options::{PermissionMode, REASONING_DEFAULT_ID};
use crate::prepare_env;
use system::error::{anyhow, Result};
use system::shell_env::installs;

pub(super) const MIN_CLAUDE_VERSION: (u64, u64, u64) = (2, 1, 211);

pub const CLAUDE_ENTRYPOINT: &str = "openresearch";

pub(crate) const CLAUDE_CREDENTIAL_VARS: [&str; 2] = ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"];

pub(super) fn launch_settings(profile: bool) -> Value {
    if !profile {
        return json!({});
    }

    let mut settings = json!({"apiKeyHelper": "", "env": {}});
    for key in CLAUDE_CREDENTIAL_VARS.into_iter().chain([
        "ANTHROPIC_BASE_URL",
        "ANTHROPIC_CUSTOM_HEADERS",
        "CLAUDE_CODE_OAUTH_TOKEN",
        "CLAUDE_CODE_USE_BEDROCK",
        "CLAUDE_CODE_USE_VERTEX",
        "CLAUDE_CODE_USE_FOUNDRY",
    ]) {
        settings["env"][key] = json!("");
    }
    settings
}

pub fn profile_args() -> [String; 2] {
    ["--settings".into(), launch_settings(true).to_string()]
}

pub(super) fn probe_command(bin: &Path, home: Option<&Path>) -> Command {
    let mut cmd = system::process::tokio_command(bin);
    prepare_env(&mut cmd);
    if let Some(home) = home {
        cmd.args(profile_args())
            .env("CLAUDE_CONFIG_DIR", home)
            .env("CLAUDE_SECURESTORAGE_CONFIG_DIR", home);
    }
    cmd
}

pub(super) fn configured_model(home: &Path) -> Option<String> {
    system::shell_env::var("ANTHROPIC_MODEL")
        .and_then(|model| model.into_string().ok())
        .or_else(|| {
            read_json(home.join("settings.json"))
                .and_then(|settings| settings["model"].as_str().map(str::to_owned))
        })
        .filter(|model| crate::concrete_model(model))
}

pub(crate) fn claude_candidates() -> Vec<PathBuf> {
    let own = system::config::home_dir().map(|home| home.join(".claude").join("local"));
    installs("claude", own)
}

pub fn find_claude() -> Option<PathBuf> {
    crate::detect::selected_bin("claude-code", claude_candidates())
}

pub(super) async fn find_claude_working() -> Option<(PathBuf, crate::detect::BinProbe)> {
    crate::detect::select_working("claude-code", claude_candidates(), Some(MIN_CLAUDE_VERSION))
        .await
}

pub fn claude_permission_mode(mode: Option<PermissionMode>) -> &'static str {
    match mode.unwrap_or(PermissionMode::Auto) {
        PermissionMode::Ask => "manual",
        PermissionMode::AcceptEdits => "acceptEdits",
        PermissionMode::Plan => "plan",
        PermissionMode::Auto => "auto",
        PermissionMode::Bypass => "bypassPermissions",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FullAccess {
    Allowed,
    NeedsRootConsent,
    RootConsented,
}

pub fn full_access() -> FullAccess {
    if !runs_as_root() {
        FullAccess::Allowed
    } else if system::settings::claude_root_full_access() {
        FullAccess::RootConsented
    } else {
        FullAccess::NeedsRootConsent
    }
}

#[derive(Debug)]
pub struct RootBypassUnconfirmed;

impl std::fmt::Display for RootBypassUnconfirmed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            "Bypass permissions needs your confirmation on this machine because OpenResearch \
             runs as root. Choose Bypass permissions in the permissions menu to confirm, or pick \
             another mode.",
        )
    }
}

impl std::error::Error for RootBypassUnconfirmed {}

pub fn check_full_access(mode: Option<PermissionMode>) -> Result<()> {
    if mode == Some(PermissionMode::Bypass) && full_access() == FullAccess::NeedsRootConsent {
        return Err(RootBypassUnconfirmed.into());
    }
    Ok(())
}

fn runs_as_root() -> bool {
    // SAFETY: getuid has no failure mode. Claude checks the real uid too.
    #[cfg(unix)]
    return unsafe { libc::getuid() } == 0;
    #[cfg(not(unix))]
    false
}

pub fn uses_permission_bridge(mode: Option<PermissionMode>) -> bool {
    matches!(
        mode.unwrap_or(PermissionMode::Auto),
        PermissionMode::Ask
            | PermissionMode::AcceptEdits
            | PermissionMode::Plan
            | PermissionMode::Auto
            | PermissionMode::Bypass
    )
}

const MCP_CONFIG_DIR_REL: &str = ".openresearch/agent";

const UNRENDERED_SKILLS: &[&str] = &[
    "artifact-design",
    "artifact-diagramming",
    "artifact-capabilities",
    "anthropic-skills:morning",
];

pub(super) fn chat_settings(plan: bool, tools: &OrxTools, profile: bool) -> Result<String> {
    let orx = system::paths::spawnable_exe()
        .map_err(|e| anyhow!("cannot resolve orx binary path for native hooks: {e}"))?;
    let hook = serde_json::json!([{
        "type": "command",
        "command": format!(
            "{} plan-gate",
            remote::ssh::sh_quote(&orx.to_string_lossy())
        ),
    }]);
    let mut hooks = Vec::new();
    if plan {
        hooks.push(serde_json::json!({"matcher":"Bash","hooks":hook}));
        hooks.push(serde_json::json!({"matcher":"ExitPlanMode","hooks":hook}));
    }
    let allow: Vec<_> = tools
        .alphaxiv_read_tools
        .iter()
        .map(|name| format!("mcp__alphaxiv__{name}"))
        .collect();
    let ask: Vec<_> = tools
        .alphaxiv_write_tools
        .iter()
        .map(|name| format!("mcp__alphaxiv__{name}"))
        .collect();
    let mut settings = launch_settings(profile);
    settings["hooks"] = json!({"PreToolUse": hooks});
    settings["permissions"] = json!({"allow": allow, "ask": ask});
    settings["skillOverrides"] = UNRENDERED_SKILLS
        .iter()
        .map(|name| ((*name).to_owned(), json!("off")))
        .collect::<serde_json::Map<_, _>>()
        .into();
    if cfg!(debug_assertions) {
        if let Ok(checkout) =
            system::paths::canonicalize(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        {
            let checkout = checkout.to_string_lossy();
            settings["claudeMdExcludes"] =
                serde_json::json!([format!("{checkout}/*"), format!("{checkout}/.claude/**")]);
        }
    }
    Ok(settings.to_string())
}

pub fn write_mcp_config(
    repo: &std::path::Path,
    session_id: &str,
    agent_token: &str,
    gate: Option<(u16, &str)>,
) -> Result<PathBuf> {
    let orx = system::paths::spawnable_exe()
        .map_err(|e| anyhow!("cannot resolve orx binary path for the mcp bridge: {e}"))?;
    let orx = orx.to_string_lossy();
    let mut config = serde_json::json!({"mcpServers": {
        "alphaxiv": {"type":"stdio", "command":orx, "args":["alphaxiv-mcp"]}
    }});
    if let Some((up_port, token)) = gate {
        config["mcpServers"]["orx"] = serde_json::json!({
            "type": "stdio",
            "command": orx,
            "args": ["mcp"],
            "alwaysLoad": true,
            "env": {
                "ORX_UP_PORT": up_port.to_string(),
                "ORX_SESSION_ID": session_id,
                "ORX_GATE_TOKEN": token,
                "ORX_AGENT_TOKEN": agent_token,
            },
        });
    }
    let path = repo
        .join(MCP_CONFIG_DIR_REL)
        .join(format!("claude-mcp-{session_id}.json"));
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| anyhow!("cannot create {}: {e}", parent.display()))?;
    }
    system::atomic_write_with_mode(
        &path,
        &serde_json::to_vec_pretty(&config).unwrap(),
        Some(0o600),
    )
    .map_err(|e| anyhow!("cannot protect {}: {e}", path.display()))?;
    Ok(path)
}

pub(super) fn claude_effort(level: Option<&str>) -> Option<&str> {
    level.filter(|l| *l != REASONING_DEFAULT_ID)
}
