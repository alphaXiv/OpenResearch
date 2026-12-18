pub mod local_models;

use std::borrow::Cow;
use std::path::PathBuf;

use serde_json::{json, Value};

use agents_contract::options::{HarnessOptions, OptionChoice, PermissionMode, PlanActivation};
use agents_contract::{AgentCaps, AgentSpec, Harness};
use agents_shared::accounts::installs::ManagedCopy;
use agents_shared::native_store::{home_dir, user_env_path, NativeStore};
use local_models::is_loopback_url;
use system::error::{anyhow, Result};

const OPENCODE_SKILLS_DIR: &str = ".opencode/skills";

pub(crate) static SPEC: AgentSpec = AgentSpec {
    id: Harness::OpenCode,
    name: Cow::Borrowed("OpenCode"),
    caps: AgentCaps {
        steering: true,
        resume: true,
        compaction: true,
        one_shot_without_tools: true,
        one_shot_honours_model: true,
        forks_at_message: false,
        requires_model: true,
        fresh_branches: false,
        service_tiers: false,
        plan_reset: false,
        native_permissions: false,
        spells_variants: false,
        context_suffix: false,
        model_in_thread: false,
        watcher_catalog: false,
        skill_name_from_dir: false,
        skills_ignore_config_dir: false,
        reports_own_cost: true,
        flagship: None,
    },
    options: opencode_options,
    session_skills_dir: OPENCODE_SKILLS_DIR,
    skill_shim: Some(agents_contract::playbook::CLAUDE_SKILL),
    login: Some(("opencode auth login", &["auth", "login"])),
    update: Some(("opencode upgrade", &["upgrade"])),
    plan_provider: None,
    profile_prefix: None,
    model_maker: None,
    aliases: &[],
    sign_in_hosts: &[],
    wait_limit_secs: None,
    origin_env: Some("OPENCODE"),
    placeholder_model: None,
    routing_model: None,
    first_party: None,
    own_watcher: None,
    sign_in_env: &[],
    failure_kind_prefix: None,
    failure_kinds: &[],
};

fn opencode_options() -> HarnessOptions {
    HarnessOptions::none().with_permission_choices(
        vec![
            OptionChoice::described("manual", "Manual", "Always ask before making changes"),
            OptionChoice::described(
                "auto",
                "Auto",
                "Uses the same model to review each command, and asks you when unsure",
            ),
            OptionChoice::described(
                "auto-approve",
                "Full access",
                "Approve every request without asking, except actions you have denied",
            ),
        ],
        "auto-approve",
        PlanActivation::Command,
    )
}

pub static COPY: ManagedCopy = ManagedCopy {
    key: "opencode",
    source: "registry.npmjs.org",
    package: None,
    executable: None,
    major: Some(2),
    runtime: None,
    install: Some(&crate::install::Installer),
};

pub(crate) fn opencode_auto_approve(mode: Option<PermissionMode>) -> bool {
    matches!(mode, Some(PermissionMode::Bypass))
}

pub(crate) fn config_home() -> PathBuf {
    agents_shared::xdg_config_home().join("opencode")
}

pub fn opencode_db(store: NativeStore) -> PathBuf {
    match store {
        NativeStore::Isolated => system::paths::data_dir().join("agents/opencode/opencode.db"),
        NativeStore::Legacy => {
            let data = user_env_path("XDG_DATA_HOME")
                .unwrap_or_else(|| home_dir().join(".local/share"))
                .join("opencode");
            system::paths::test_contained(
                data.join(
                    user_env_path("OPENCODE_DB").unwrap_or_else(|| PathBuf::from("opencode.db")),
                ),
            )
        }
    }
}

pub(crate) fn native_skill_root() -> PathBuf {
    config_home().join("skills")
}

pub(crate) fn opencode_candidates() -> Vec<PathBuf> {
    let own = system::paths::home_dir().map(|home| home.join(".opencode").join("bin"));
    agents_shared::detect::unique(
        system::shell_env::installs("opencode", own)
            .into_iter()
            .map(|path| system::paths::canonicalize(&path).unwrap_or(path))
            .collect(),
    )
}

pub(crate) fn not_found() -> system::error::Error {
    anyhow!(
        "opencode not found (checked PATH and ~/.opencode/bin/opencode). \
         Install OpenCode from OpenResearch's coding agent settings."
    )
}

pub(crate) fn find_opencode() -> Result<PathBuf> {
    agents_shared::accounts::installs::installed(&COPY)
        .map(|(bin, _)| bin)
        .or_else(|| opencode_candidates().into_iter().next())
        .ok_or_else(not_found)
}

pub(crate) fn agent_log_path() -> PathBuf {
    system::paths::data_dir().join("agent-opencode.log")
}

pub(crate) fn opencode_auth_path() -> Option<PathBuf> {
    let base = system::shell_env::var("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| system::paths::home_dir().map(|h| h.join(".local").join("share")))?;
    Some(system::paths::test_contained(
        base.join("opencode").join("auth.json"),
    ))
}

pub(crate) struct UserConfig {
    pub(crate) path: Option<PathBuf>,
    pub(crate) value: Value,
    pub(crate) rewritable: bool,
}

pub(crate) fn user_configs() -> (Vec<UserConfig>, Vec<String>) {
    let stock = agents_shared::xdg_config_home().join("opencode");
    let custom = system::paths::env_path("OPENCODE_CONFIG").map(system::paths::test_contained);
    let dir = system::paths::env_path("OPENCODE_CONFIG_DIR").map(system::paths::test_contained);
    let files = [stock.join("opencode.json"), stock.join("opencode.jsonc")]
        .into_iter()
        .chain(custom)
        .chain(
            dir.into_iter()
                .flat_map(|dir| [dir.join("opencode.json"), dir.join("opencode.jsonc")]),
        );
    let mut layers: Vec<UserConfig> = Vec::new();
    let mut unread = Vec::new();
    for path in files {
        if layers
            .iter()
            .any(|layer| layer.path.as_ref() == Some(&path))
        {
            continue;
        }
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                unread.push(format!("Could not read {}: {error}", path.display()));
                continue;
            }
        };
        let strict = serde_json::from_str::<Value>(&text).ok();
        let rewritable = strict.is_some();
        match strict.or_else(|| parse_jsonc(&text)) {
            Some(value) => layers.push(UserConfig {
                path: Some(path),
                value,
                rewritable,
            }),
            None => unread.push(format!(
                "{} is not a valid OpenCode config. Fix it, then try again.",
                path.display()
            )),
        }
    }
    if let Some(value) = system::shell_env::var("OPENCODE_CONFIG_CONTENT")
        .and_then(|content| parse_jsonc(&content.to_string_lossy()))
    {
        layers.push(UserConfig {
            path: None,
            value,
            rewritable: false,
        });
    }
    (layers, unread)
}

fn parse_jsonc(text: &str) -> Option<Value> {
    let uncommented = outside_strings(text, |c, rest, out| match c {
        '/' if rest.peek() == Some(&'/') => {
            out.extend(rest.by_ref().find(|c| *c == '\n'));
        }
        '/' if rest.peek() == Some(&'*') => {
            rest.next();
            let mut last = ' ';
            for c in rest.by_ref() {
                if last == '*' && c == '/' {
                    break;
                }
                last = c;
            }
            out.push(' ');
        }
        _ => out.push(c),
    });
    let strict = outside_strings(&uncommented, |c, rest, out| {
        let trailing =
            c == ',' && matches!(rest.clone().find(|c| !c.is_whitespace()), Some('}' | ']'));
        if !trailing {
            out.push(c);
        }
    });
    serde_json::from_str(&strict).ok().filter(Value::is_object)
}

fn outside_strings(
    text: &str,
    mut step: impl FnMut(char, &mut std::iter::Peekable<std::str::Chars>, &mut String),
) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '"' {
            step(c, &mut chars, &mut out);
            continue;
        }
        out.push(c);
        while let Some(c) = chars.next() {
            out.push(c);
            match c {
                '\\' => out.extend(chars.next()),
                '"' => break,
                _ => {}
            }
        }
    }
    out
}

pub(crate) const CONFIG_GROUPS: [(&str, &str, &str); 2] = [
    ("provider", "/options/baseURL", "/npm"),
    ("providers", "/settings/baseURL", "/package"),
];

pub(crate) fn snapshot_config() -> (Value, bool) {
    let (connections, connections_err) = match local_models::read() {
        Ok(connections) => (connections, false),
        Err(_) => (Default::default(), true),
    };
    let mut unresolved = connections_err;
    let mut config = if let Some(content) = system::shell_env::var("OPENCODE_CONFIG_CONTENT") {
        let parsed = serde_json::from_str::<Value>(&content.to_string_lossy());
        unresolved |= parsed.is_err();
        parsed.unwrap_or(Value::Null)
    } else if !connections.is_empty() {
        json!({})
    } else if let Some(custom) = system::shell_env::var("OPENCODE_CONFIG") {
        let path = system::paths::test_contained(PathBuf::from(custom));
        let parsed = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok());
        unresolved |= path.exists() && parsed.is_none();
        parsed.unwrap_or(Value::Null)
    } else {
        let dir = system::shell_env::var("OPENCODE_CONFIG_DIR")
            .map(|dir| system::paths::test_contained(dir.into()))
            .unwrap_or_else(|| agents_shared::xdg_config_home().join("opencode"));
        let json = dir.join("opencode.json");
        let parsed = std::fs::read_to_string(&json)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok());
        unresolved |= dir.join("opencode.jsonc").exists() || (json.exists() && parsed.is_none());
        parsed.unwrap_or(Value::Null)
    };
    if !connections.is_empty() && config.is_object() {
        let _ = local_models::merge_config(&mut config, &connections, None);
    }
    (config, unresolved)
}

pub(crate) fn model_provider(id: &str) -> &str {
    id.split_once('/').map_or(id, |(provider, _)| provider)
}

pub(crate) fn local_providers(config: &Value) -> Vec<(&str, &Value)> {
    config
        .get("provider")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(id, provider)| {
            provider_enabled(config, id)
                && provider
                    .pointer("/options/baseURL")
                    .and_then(Value::as_str)
                    .is_some_and(is_loopback_url)
        })
        .map(|(id, provider)| (id.as_str(), provider))
        .collect()
}

pub(crate) fn provider_enabled(config: &Value, id: &str) -> bool {
    let contains = |key| {
        config.get(key).and_then(Value::as_array).map(|providers| {
            providers
                .iter()
                .any(|provider| provider.as_str() == Some(id))
        })
    };
    contains("enabled_providers").unwrap_or(true)
        && !contains("disabled_providers").unwrap_or(false)
}
