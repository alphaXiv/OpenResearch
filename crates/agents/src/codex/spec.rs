use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;

use crate::accounts::installs::ManagedCopy;
use crate::contract::{AgentCaps, AgentSpec, FailureCause};
use crate::native_store::{home_dir, user_env_path, NativeStore};
use crate::options::{HarnessOptions, OptionChoice, PlanActivation};
use crate::shared::detect::resolve_symlinks;
use system::error::{anyhow, Result};
use system::shell_env::installs;

pub static COPY: ManagedCopy = ManagedCopy {
    key: "codex",
    source: "releases.openai.com",
    package: None,
    executable: Some(|release| {
        release
            .join("bin")
            .join(format!("codex{}", std::env::consts::EXE_SUFFIX))
    }),
    major: None,
};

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
        native_permissions: false,
        spells_variants: false,
        context_suffix: false,
        model_in_thread: true,
        watcher_catalog: true,
        skill_name_from_dir: false,
        skills_ignore_config_dir: false,
        flagship: Some(crate::contract::Family::Sol),
    },
    options,
    session_skills_dir: SESSION_SKILLS_DIR,
    skill_shim: Some(crate::shared::CLAUDE_SKILL),
    login: Some(("codex login", &["login"])),
    update: Some(("codex update", &["update"])),
    plan_provider: Some("ChatGPT"),
    profile_prefix: Some("codex"),
    model_maker: Some("openai"),
    aliases: &[],
    sign_in_hosts: &["auth.openai.com"],
    wait_limit_secs: None,
    failure_kind_prefix: Some("codex_"),
    failure_kinds: &[("server_overloaded", FailureCause::Overloaded)],
};

pub(super) const CODEX_REASONING_LEVELS: [&str; 4] = ["low", "medium", "high", "xhigh"];

pub(super) const SESSION_SKILLS_DIR: &str = ".agents/skills";

pub(super) const UNRENDERED_SKILLS: &[&str] = &["visualize:visualize"];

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
            Some(key) => crate::shared::detect::api_key(key).is_some(),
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
        codex_install_dirs(system::paths::home_dir().as_deref()),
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
        .then(system::paths::data_local_dir)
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
    crate::shared::detect::selected_bin("codex", Some(&COPY), codex_candidates())
}

pub fn find_codex_required() -> Result<PathBuf> {
    find_codex().ok_or_else(|| {
        anyhow!("codex not found on PATH — install Codex and run `codex login` first")
    })
}

pub(super) fn config_home() -> PathBuf {
    codex_home(NativeStore::Legacy)
}

pub fn codex_home(store: NativeStore) -> PathBuf {
    match store {
        NativeStore::Isolated => system::paths::data_dir().join("agents/codex"),
        NativeStore::Legacy => system::paths::test_contained(
            user_env_path("CODEX_HOME").unwrap_or_else(|| home_dir().join(".codex")),
        ),
    }
}

pub(super) fn native_skill_roots() -> Vec<PathBuf> {
    [
        system::paths::home_dir().map(|home| home.join(".agents/skills")),
        Some(config_home().join("skills")),
    ]
    .into_iter()
    .flatten()
    .collect()
}

pub(super) fn skill_target() -> Option<PathBuf> {
    Some(
        system::paths::home_dir()?
            .join(".agents")
            .join("skills")
            .join("orx")
            .join("SKILL.md"),
    )
}

pub(super) fn extra_skill_targets() -> Vec<(PathBuf, &'static str)> {
    vec![(
        config_home().join("prompts").join("orx.md"),
        crate::shared::CODEX_PROMPT,
    )]
}

pub(super) const MIN_APP_SERVER_VERSION: (u64, u64, u64) = (0, 144, 0);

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
