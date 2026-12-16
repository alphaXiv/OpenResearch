use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;

use crate::api::{AgentCaps, AgentSpec};
use crate::detect::{bin_version, parse_version, resolve_symlinks};
use crate::options::{HarnessOptions, OptionChoice, PlanActivation};
use system::error::{anyhow, Result};
use system::shell_env::installs;

pub(super) static SPEC: AgentSpec = AgentSpec {
    id: Cow::Borrowed("codex"),
    name: Cow::Borrowed("OpenAI Codex"),
    caps: AgentCaps {
        steering: true,
        resume: true,
        compaction: true,
        one_shot_without_tools: true,
        one_shot_honours_model: true,
        forks_at_message: false,
        requires_model: false,
        fresh_branches: false,
        service_tiers: true,
        plan_reset: true,
        spells_variants: false,
    },
    options,
    session_skills_dir: SESSION_SKILLS_DIR,
    skill_shim: Some(crate::kit::CLAUDE_SKILL),
    login: Some(("codex login", &["login"])),
    update: Some(("codex update", &["update"])),
    plan_provider: Some("ChatGPT"),
    profile_prefix: Some("codex"),
    model_maker: Some("openai"),
    aliases: &[],
    sign_in_hosts: &["auth.openai.com"],
    wait_limit_secs: None,
};

pub(super) const CODEX_REASONING_LEVELS: [&str; 4] = ["low", "medium", "high", "xhigh"];

pub(super) const SESSION_SKILLS_DIR: &str = ".agents/skills";

#[derive(Deserialize)]
pub(super) struct CodexConfig {
    model: Option<String>,
    profile: Option<String>,
    #[serde(default)]
    profiles: HashMap<String, CodexProfile>,
    model_provider: Option<String>,
    model_reasoning_effort: Option<String>,
    model_catalog_json: Option<String>,
    #[serde(default)]
    model_providers: HashMap<String, CodexProvider>,
}

#[derive(Deserialize)]
struct CodexProfile {
    model: Option<String>,
}

pub(super) fn codex_default_model(raw: Option<&str>, catalog: Option<&Value>) -> Option<String> {
    raw.and_then(|raw| toml::from_str::<CodexConfig>(raw).ok())
        .and_then(|c| {
            c.profile
                .as_ref()
                .and_then(|profile| c.profiles.get(profile))
                .and_then(|profile| profile.model.clone())
                .or(c.model)
        })
        .or_else(|| {
            catalog?["data"]
                .as_array()?
                .iter()
                .find(|m| m["isDefault"] == true)
                .and_then(|m| m["model"].as_str().or_else(|| m["id"].as_str()))
                .map(str::to_owned)
        })
}

pub(super) fn parse_configured_effort(raw: &str) -> Option<String> {
    toml::from_str::<CodexConfig>(raw)
        .ok()?
        .model_reasoning_effort
}

#[derive(Deserialize)]
struct CodexProvider {
    env_key: Option<String>,
    #[serde(default)]
    requires_openai_auth: bool,
}

pub(super) struct CustomProvider {
    pub(super) id: String,
    pub(super) env_key: Option<String>,
    pub(super) has_model_catalog: bool,
}

impl CustomProvider {
    pub(super) fn is_ready(&self) -> bool {
        match self.env_key.as_deref() {
            Some(key) => crate::detect::api_key(key).is_some(),
            None => true,
        }
    }
}

pub(crate) fn provider_env_key(config: &Path) -> Option<String> {
    parse_custom_provider(&std::fs::read_to_string(config).ok()?)?.env_key
}

pub(super) fn parse_custom_provider(raw: &str) -> Option<CustomProvider> {
    let cfg: CodexConfig = toml::from_str(raw).ok()?;
    let id = cfg.model_provider.as_deref()?;
    let provider = cfg.model_providers.get(id)?;
    if provider.requires_openai_auth {
        return None;
    }
    Some(CustomProvider {
        id: id.to_string(),
        env_key: provider.env_key.clone(),
        has_model_catalog: cfg
            .model_catalog_json
            .is_some_and(|path| !path.trim().is_empty()),
    })
}

pub(crate) fn codex_candidates() -> Vec<PathBuf> {
    installs(
        "codex",
        codex_install_dirs(system::config::home_dir().as_deref()),
    )
    .into_iter()
    .map(resolve_symlinks)
    .collect()
}

fn codex_install_dirs(home: Option<&Path>) -> Vec<PathBuf> {
    let chatgpt_apps = [
        Some(PathBuf::from("/Applications")),
        home.map(|home| home.join("Applications")),
    ];
    cfg!(windows)
        .then(system::config::data_local_dir)
        .flatten()
        .map(|dir| dir.join("Programs/OpenAI/Codex/bin"))
        .into_iter()
        .chain(
            chatgpt_apps
                .into_iter()
                .flatten()
                .filter(|_| cfg!(target_os = "macos"))
                .map(|apps| apps.join("ChatGPT.app/Contents/Resources/codex-cli/bin")),
        )
        .collect()
}

pub fn find_codex() -> Option<PathBuf> {
    crate::detect::selected_bin("codex", codex_candidates())
}

pub(crate) async fn find_codex_working() -> Option<(PathBuf, crate::detect::BinProbe)> {
    crate::detect::select_working("codex", codex_candidates(), None).await
}

pub fn find_codex_required() -> Result<PathBuf> {
    find_codex().ok_or_else(|| {
        anyhow!("codex not found on PATH — install Codex and run `codex login` first")
    })
}

pub(super) const MIN_APP_SERVER_VERSION: (u64, u64, u64) = (0, 144, 0);

pub(super) async fn app_server_supported() -> bool {
    static SUPPORTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if SUPPORTED.load(std::sync::atomic::Ordering::Relaxed) {
        return true;
    }
    let supported = match find_codex() {
        Some(bin) => bin_version(&bin)
            .await
            .as_deref()
            .and_then(parse_version)
            .is_some_and(|v| v >= MIN_APP_SERVER_VERSION),
        None => false,
    };
    if supported {
        SUPPORTED.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    supported
}

fn options() -> HarnessOptions {
    HarnessOptions::none()
        .with_permission_choices(
            vec![
                OptionChoice::described(
                    "ask",
                    "Ask for approval",
                    "Ask before commands that need elevated access",
                ),
                OptionChoice::described(
                    "approve-for-me",
                    "Approve for me",
                    "Codex reviews approval requests automatically",
                ),
                OptionChoice::described(
                    "full-access",
                    "Full access",
                    "Run without sandbox or approval prompts",
                ),
            ],
            "approve-for-me",
            PlanActivation::Command,
        )
        .with_reasoning_levels(&CODEX_REASONING_LEVELS)
}
