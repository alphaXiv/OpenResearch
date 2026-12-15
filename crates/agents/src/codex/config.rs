use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;

use super::account::{codex_model_list, parse_model_list};
use super::turn::MIN_APP_SERVER_VERSION;
use crate::detect::{
    jwt_payload, nonempty_str, parse_version, read_json, resolve_symlinks, title_case, HarnessInfo,
};
use system::error::{anyhow, Result};
use system::shell_env::installs;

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

fn codex_default_model(raw: Option<&str>, catalog: Option<&Value>) -> Option<String> {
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

fn parse_configured_effort(raw: &str) -> Option<String> {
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

pub(super) fn read_auth(home: &Path, info: &mut HarnessInfo) {
    if let Some(auth) = read_json(home.join("auth.json")) {
        if nonempty_str(&auth, "OPENAI_API_KEY").is_some() {
            info.authenticated = true;
            info.auth_method = Some("apiKey");
        }
        if let Some(claims) = auth
            .get("tokens")
            .and_then(|t| t.get("id_token"))
            .and_then(Value::as_str)
            .and_then(jwt_payload)
        {
            info.authenticated = true;
            info.auth_method = Some("oauth");
            info.account = nonempty_str(&claims, "email");
            info.account_name = nonempty_str(&claims, "name");
            if let Some(oa) = claims.get("https://api.openai.com/auth") {
                info.plan = nonempty_str(oa, "chatgpt_plan_type").map(|p| codex_plan_label(&p));
            }
        }
    }
}

pub(crate) fn read_profile_auth(home: &Path, info: &mut HarnessInfo) {
    read_auth(home, info);
    info.auth_state = if info.authenticated {
        crate::HarnessAuthState::Ready
    } else if home.join("auth.json").exists() && read_json(home.join("auth.json")).is_none() {
        crate::HarnessAuthState::Unknown
    } else {
        crate::HarnessAuthState::NeedsLogin
    };
}

pub(super) fn apply_codex_catalog(
    info: &mut HarnessInfo,
    config_raw: Option<&str>,
    catalog: Option<&Value>,
    want_catalog: bool,
    snapshot: bool,
) {
    let effort = config_raw.and_then(parse_configured_effort);
    info.configured_model = codex_default_model(config_raw, catalog);
    let valid_catalog = catalog
        .and_then(|c| c.get("data"))
        .and_then(Value::as_array)
        .is_some();
    info.models = catalog
        .map(|c| parse_model_list(c, effort.as_deref()))
        .unwrap_or_default();
    if want_catalog && !valid_catalog {
        info.models_failed = true;
        info.agent_note =
            Some("Could not load Codex models. Re-check this agent or update Codex.".to_string());
    } else if want_catalog && info.models.is_empty() {
        info.catalog_empty = true;
    }
    let parsed = info.version.as_deref().and_then(parse_version);
    if parsed.is_some_and(|v| v < MIN_APP_SERVER_VERSION) {
        info.agent_ready = false;
        info.auth_state = crate::HarnessAuthState::Unsupported;
        info.agent_note = Some(
            "OpenResearch needs Codex 0.144 or newer. Update Codex, then check it again."
                .to_string(),
        );
    } else {
        info.supports_steering =
            !snapshot && (catalog.is_some() || parsed.is_some_and(|v| v >= MIN_APP_SERVER_VERSION));
    }
}

pub async fn detect_profile(
    base: &HarnessInfo,
    home: &Path,
    identity: crate::profiles::ProfileIdentity,
) -> HarnessInfo {
    let mut info = crate::profiles::profile_base(base, identity);
    if !info.installed || info.install_broken {
        return info;
    }
    read_profile_auth(home, &mut info);
    info.agent_ready = info.ready();
    if !info.agent_ready {
        return info;
    }
    let catalog = match info.bin_path.as_deref().map(Path::new) {
        Some(bin) => codex_model_list(bin, Some(home)).await,
        None => None,
    };
    let raw = std::fs::read_to_string(home.join("config.toml")).ok();
    apply_codex_catalog(&mut info, raw.as_deref(), catalog.as_ref(), true, false);
    let configured = info.configured_model.take();
    crate::resolve_model(&mut info, configured.as_deref());
    info
}

pub(super) fn codex_plan_label(plan: &str) -> String {
    match plan {
        "prolite" => "Pro 100".into(),
        "pro" => "Pro 200".into(),
        "promax" => "Pro 500".into(),
        _ => title_case(plan),
    }
}
