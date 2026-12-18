use std::borrow::Cow;
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

use serde_json::{json, Value};

use agents_contract::options::{
    HarnessOptions, OptionChoice, PermissionMode, PlanActivation, REASONING_DEFAULT_ID,
};
use agents_contract::{AgentCaps, AgentSpec, FailureCause, Harness, OrxTools};
use agents_shared::accounts::installs::ManagedCopy;
use agents_shared::detect::read_json;
use agents_shared::native_store::{home_dir, user_env, user_env_path, NativeStore};
use system::error::{anyhow, Result};
use system::shell_env::installs;

const CLAUDE_EFFORT_LEVELS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];
const CLAUDE_SKILLS_DIR: &str = ".claude/skills";

pub(crate) static SPEC: AgentSpec = AgentSpec {
    id: Harness::ClaudeCode,
    name: Cow::Borrowed("Claude Code"),
    caps: AgentCaps {
        steering: true,
        resume: true,
        compaction: true,
        one_shot_without_tools: true,
        one_shot_honours_model: false,
        forks_at_message: true,
        fresh_branches: false,
        requires_model: false,
        service_tiers: false,
        plan_reset: false,
        native_permissions: false,
        spells_variants: false,
        context_suffix: true,
        model_in_thread: false,
        watcher_catalog: false,
        skill_name_from_dir: false,
        skills_ignore_config_dir: false,
        reports_own_cost: true,
        flagship: Some(agents_contract::Family::Opus),
    },
    options: claude_options,
    session_skills_dir: CLAUDE_SKILLS_DIR,
    skill_shim: Some(agents_contract::playbook::CLAUDE_SKILL),
    login: Some(("claude auth login", &["auth", "login"])),
    update: Some(("claude update", &["update"])),
    plan_provider: Some("Claude"),
    profile_prefix: Some("claude"),
    model_maker: Some("anthropic"),
    aliases: &["claude"],
    sign_in_hosts: &["claude.ai", "claude.com", "anthropic.com"],
    wait_limit_secs: None,
    origin_env: Some("CLAUDECODE"),
    placeholder_model: Some("<synthetic>"),
    routing_model: None,
    first_party: Some(agents_contract::FirstParty {
        prefix: "claude-",
        cheap: "haiku",
    }),
    own_watcher: Some(agents_contract::OwnWatcher::Fixed {
        label: "Claude Haiku",
    }),
    sign_in_env: &SIGN_IN_VARS,
    failure_kind_prefix: Some("claude_"),
    failure_kinds: &[
        ("claude_signed_out", FailureCause::SignIn),
        ("claude_model_credits", FailureCause::ModelUnavailable),
        ("claude_usage_limit", FailureCause::UsageLimit),
        ("claude_model_limit", FailureCause::UsageLimit),
    ],
};

fn claude_options() -> HarnessOptions {
    HarnessOptions::none()
        .with_permission_choices(
            vec![
                OptionChoice::described("manual", "Manual", "Always ask before making changes"),
                OptionChoice::described(
                    "acceptEdits",
                    "Accept edits",
                    "Automatically accept all file edits",
                ),
                OptionChoice::described("plan", "Plan", "Create a plan before making changes"),
                OptionChoice::described("auto", "Auto", "Claude handles permission decisions"),
                OptionChoice::described(
                    "bypassPermissions",
                    "Bypass permissions",
                    "Accepts all permissions",
                ),
            ],
            "auto",
            PlanActivation::Permission,
        )
        .with_reasoning_levels(&CLAUDE_EFFORT_LEVELS)
}

pub static COPY: ManagedCopy = ManagedCopy {
    key: "claude-code",
    source: "downloads.claude.ai",
    package: None,
    executable: Some(|release| release.join(format!("claude{}", std::env::consts::EXE_SUFFIX))),
    major: None,
    runtime: None,
    install: Some(&crate::install::Installer),
};

pub(crate) const CLAUDE_ULTRACODE: &str = "ultracode";

pub(crate) const MIN_CLAUDE_VERSION: (u64, u64, u64) = (2, 1, 211);

pub const CLAUDE_ENTRYPOINT: &str = "openresearch";

const SIGN_IN_VARS: [&str; 8] = [
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_BASE_URL",
    "ANTHROPIC_CUSTOM_HEADERS",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_USE_FOUNDRY",
];

pub(crate) const CLAUDE_CREDENTIAL_VARS: [&str; 2] = [SIGN_IN_VARS[0], SIGN_IN_VARS[1]];

pub(crate) fn launch_settings(profile: bool) -> Value {
    if !profile {
        return json!({});
    }

    let mut settings = json!({"apiKeyHelper": "", "env": {}});
    for key in sign_in_vars() {
        settings["env"][key] = json!("");
    }
    settings
}

pub fn sign_in_vars() -> impl Iterator<Item = &'static str> {
    SIGN_IN_VARS.into_iter()
}

pub fn profile_args() -> [String; 2] {
    ["--settings".into(), launch_settings(true).to_string()]
}

pub(crate) fn configured_model(home: &Path) -> Option<String> {
    system::shell_env::var("ANTHROPIC_MODEL")
        .and_then(|model| model.into_string().ok())
        .or_else(|| {
            read_json(home.join("settings.json"))
                .and_then(|settings| settings["model"].as_str().map(str::to_owned))
        })
        .filter(|model| agents_shared::models::selection::concrete_model(model))
}

pub(crate) fn claude_candidates() -> Vec<PathBuf> {
    let own = system::paths::home_dir().map(|home| home.join(".claude").join("local"));
    installs("claude", own)
}

pub fn find_claude() -> Option<PathBuf> {
    agents_shared::detect::selected_bin("claude-code", Some(&COPY), claude_candidates())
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
    } else {
        match system::settings::read() {
            Ok(settings) if settings.claude_root_full_access == Some(true) => {
                FullAccess::RootConsented
            }
            Ok(_) => FullAccess::NeedsRootConsent,
            Err(error) => {
                eprintln!("orx: could not read the root full access confirmation: {error:#}");
                FullAccess::NeedsRootConsent
            }
        }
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

pub(crate) fn chat_settings(plan: bool, tools: &OrxTools, profile: bool) -> Result<String> {
    let orx = system::paths::spawnable_exe()
        .map_err(|e| anyhow!("cannot resolve orx binary path for native hooks: {e}"))?;
    let hook = serde_json::json!([{
        "type": "command",
        "command": format!(
            "{} plan-gate",
            system::process::sh_quote(&orx.to_string_lossy())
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
    system::paths::atomic_write_with_mode(
        &path,
        &serde_json::to_vec_pretty(&config).unwrap(),
        Some(0o600),
    )
    .map_err(|e| anyhow!("cannot protect {}: {e}", path.display()))?;
    Ok(path)
}

pub(crate) fn claude_effort(level: Option<&str>) -> Option<&str> {
    level.filter(|l| *l != REASONING_DEFAULT_ID)
}

pub(crate) fn config_home() -> PathBuf {
    claude_home(NativeStore::Legacy)
}

pub fn claude_home(store: NativeStore) -> PathBuf {
    match store {
        NativeStore::Isolated => system::paths::data_dir().join("agents/claude"),
        NativeStore::Legacy => system::paths::test_contained(
            user_env_path("CLAUDE_CONFIG_DIR").unwrap_or_else(|| home_dir().join(".claude")),
        ),
    }
}

pub fn claude_secure_storage_config_dir() -> OsString {
    let namespace =
        user_env("CLAUDE_SECURESTORAGE_CONFIG_DIR").or_else(|| user_env("CLAUDE_CONFIG_DIR"));
    // Empty intentionally selects Claude's unsuffixed default Keychain namespace.
    namespace.unwrap_or_default()
}

pub fn claude_config_file() -> PathBuf {
    if user_env_path("CLAUDE_CONFIG_DIR").is_some() {
        claude_home(NativeStore::Legacy).join(".claude.json")
    } else {
        home_dir().join(".claude.json")
    }
}

pub(crate) fn installed_plugin_skills_dirs(config_home: &Path) -> Vec<(String, PathBuf)> {
    let manifest = config_home.join("plugins").join("installed_plugins.json");
    let Ok(text) = std::fs::read_to_string(&manifest) else {
        return Vec::new();
    };
    let Ok(json) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };
    let Some(plugins) = json.get("plugins").and_then(|v| v.as_object()) else {
        return Vec::new();
    };
    let mut out: Vec<(String, PathBuf)> = Vec::new();
    for (key, installs) in plugins {
        let label = key.rsplit_once('@').map_or(key.as_str(), |(name, _)| name);
        let Some(installs) = installs.as_array() else {
            continue;
        };
        for install in installs {
            let Some(path) = install.get("installPath").and_then(|v| v.as_str()) else {
                continue;
            };
            let root = PathBuf::from(path);
            if !root.is_absolute() {
                continue;
            }
            for dir in plugin_skill_roots(&root) {
                if !out.iter().any(|(_, existing)| *existing == dir) {
                    out.push((label.to_string(), dir));
                }
            }
        }
    }
    out.sort();
    out
}

fn plugin_skill_roots(root: &Path) -> Vec<PathBuf> {
    let Ok(real_root) = root.canonicalize() else {
        return Vec::new();
    };
    let manifest = root.join(".claude-plugin/plugin.json");
    let declared = if manifest.exists() {
        let paths = std::fs::read_to_string(&manifest)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .and_then(|manifest| manifest_skill_paths(&manifest));
        let Some(paths) = paths else {
            return Vec::new();
        };
        paths
    } else {
        Vec::new()
    };
    if declared.is_empty() && !root.join("skills").is_dir() && root.join("SKILL.md").is_file() {
        return vec![root.to_path_buf()];
    }
    let mut dirs = Vec::new();
    let skills = root.join("skills");
    if skills.is_dir() {
        dirs.push(skills);
    }
    for dir in declared.into_iter().map(|path| root.join(path)) {
        let inside = dir
            .canonicalize()
            .is_ok_and(|real| real.starts_with(&real_root));
        if inside && dir.is_dir() && !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    dirs
}

fn manifest_skill_paths(manifest: &Value) -> Option<Vec<PathBuf>> {
    let paths = match manifest.get("skills") {
        None => return Some(Vec::new()),
        Some(Value::String(path)) => vec![path.as_str()],
        Some(Value::Array(paths)) => paths.iter().map(Value::as_str).collect::<Option<_>>()?,
        Some(_) => return None,
    };
    paths
        .into_iter()
        .map(|path| {
            let mut normal = PathBuf::new();
            let inside = Path::new(path).components().all(|part| match part {
                Component::CurDir => true,
                Component::Normal(part) => {
                    normal.push(part);
                    true
                }
                Component::ParentDir => normal.pop(),
                _ => false,
            });
            ((path == "." || path.starts_with("./")) && inside).then_some(normal)
        })
        .collect()
}
