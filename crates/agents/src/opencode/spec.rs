pub mod database;
pub mod local_models;

use std::borrow::Cow;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::api::{AgentCaps, AgentSpec};
use crate::detect::{read_json, FoundProvider};
use crate::kit::copies::ManagedCopy;
use crate::native_store::{home_dir, user_env_path, NativeStore};
use crate::options::{HarnessOptions, OptionChoice, PermissionMode, PlanActivation};
use local_models::is_loopback_url;
use system::error::{anyhow, Result};

pub static COPY: ManagedCopy = ManagedCopy {
    key: "opencode",
    source: "registry.npmjs.org",
    package: None,
    executable: None,
    major: Some(2),
};

pub(super) static SPEC: AgentSpec = AgentSpec {
    id: Cow::Borrowed("opencode"),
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
        spells_variants: false,
        context_suffix: false,
        flagship: None,
    },
    options,
    session_skills_dir: SESSION_SKILLS_DIR,
    skill_shim: Some(crate::kit::CLAUDE_SKILL),
    login: Some(("opencode auth login", &["auth", "login"])),
    update: Some(("opencode upgrade", &["upgrade"])),
    plan_provider: None,
    profile_prefix: None,
    model_maker: None,
    aliases: &[],
    sign_in_hosts: &[],
    wait_limit_secs: None,
};

pub(super) const SESSION_SKILLS_DIR: &str = ".opencode/skills";

pub(super) fn options() -> HarnessOptions {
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

pub(super) fn opencode_auto_approve(mode: Option<PermissionMode>) -> bool {
    matches!(mode, Some(PermissionMode::Bypass))
}

pub(super) fn config_home() -> PathBuf {
    crate::kit::xdg_config_home().join("opencode")
}

pub fn opencode_db(store: NativeStore) -> PathBuf {
    match store {
        NativeStore::Isolated => system::data_dir::data_dir().join("agents/opencode/opencode.db"),
        NativeStore::Legacy => {
            let data = user_env_path("XDG_DATA_HOME")
                .unwrap_or_else(|| home_dir().join(".local/share"))
                .join("opencode");
            system::config::test_contained(
                data.join(
                    user_env_path("OPENCODE_DB").unwrap_or_else(|| PathBuf::from("opencode.db")),
                ),
            )
        }
    }
}

pub(super) fn native_skill_root() -> PathBuf {
    config_home().join("skills")
}

pub(super) fn opencode_candidates() -> Vec<PathBuf> {
    let own = system::config::home_dir().map(|home| home.join(".opencode").join("bin"));
    crate::detect::unique(
        system::shell_env::installs("opencode", own)
            .into_iter()
            .map(|path| system::paths::canonicalize(&path).unwrap_or(path))
            .collect(),
    )
}

pub(super) fn not_found() -> system::error::Error {
    anyhow!(
        "opencode not found (checked PATH and ~/.opencode/bin/opencode). \
         Install OpenCode from OpenResearch's coding agent settings."
    )
}

pub(super) fn find_opencode() -> Result<PathBuf> {
    crate::kit::copies::installed(&crate::opencode::spec::COPY)
        .map(|(bin, _)| bin)
        .or_else(|| opencode_candidates().into_iter().next())
        .ok_or_else(not_found)
}

pub(super) fn agent_log_path() -> PathBuf {
    system::data_dir::data_dir().join("agent-opencode.log")
}

fn opencode_auth_path() -> Option<PathBuf> {
    let base = system::shell_env::var("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| system::config::home_dir().map(|h| h.join(".local").join("share")))?;
    Some(system::config::test_contained(
        base.join("opencode").join("auth.json"),
    ))
}

struct UserConfig {
    path: Option<PathBuf>,
    value: Value,
    rewritable: bool,
}

fn user_configs() -> (Vec<UserConfig>, Vec<String>) {
    let stock = crate::kit::xdg_config_home().join("opencode");
    let custom = system::config::env_path("OPENCODE_CONFIG").map(system::config::test_contained);
    let dir = system::config::env_path("OPENCODE_CONFIG_DIR").map(system::config::test_contained);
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

pub(super) fn found_providers<'a>(
    catalog: impl IntoIterator<Item = &'a str>,
    integrations: &Value,
) -> Vec<FoundProvider> {
    let (layers, _) = user_configs();
    let records = local_models::providers().unwrap_or_default();
    let endpoints = local_models::read().unwrap_or_default();
    let owned = |id: &str| {
        id == "opencode"
            || id.starts_with(crate::kit::model_names::HOSTED_PROVIDER_PREFIX)
            || endpoints.contains_key(id)
            || records.contains_key(id)
    };
    let mut gates = json!({});
    for layer in &layers {
        for key in ["enabled_providers", "disabled_providers"] {
            if let Some(list) = layer.value.get(key) {
                gates[key] = list.clone();
            }
        }
    }

    let catalog: HashSet<&str> = catalog.into_iter().collect();
    let skip = |id: &str| owned(id) || !provider_enabled(&gates, id);
    let mut found = std::collections::BTreeMap::new();
    for id in opencode_providers() {
        if !skip(&id) {
            add_source(&mut found, &id, "auth");
        }
    }
    for layer in &layers {
        for (group, base_url, package) in CONFIG_GROUPS {
            let blocks = layer.value.get(group).and_then(Value::as_object);
            for (id, block) in blocks.into_iter().flatten().filter(|(id, _)| !skip(id)) {
                let entry = add_source(&mut found, id, "config");
                let text = |pointer| block.pointer(pointer).and_then(Value::as_str);
                if let Some(name) = text("/name") {
                    entry.name = Some(name.to_owned());
                }
                if let Some(url) = text(base_url) {
                    entry.base_url = Some(url.to_owned());
                }
                if let Some(npm) = text(package) {
                    entry.npm = Some(npm.to_owned());
                }
                if let Some(env) = block.get("env").and_then(Value::as_array) {
                    entry.env = env
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect();
                }
                if entry.config_path.is_none() {
                    entry.config_path.clone_from(&layer.path);
                }
                entry.removable &= layer.rewritable;
            }
        }
    }
    let env_keys = integrations["data"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|integration| {
            let id = integration["id"].as_str();
            let connections = integration["connections"].as_array().into_iter().flatten();
            connections
                .filter(|connection| connection["type"] == "env")
                .filter_map(move |connection| Some((id?, connection["name"].as_str()?)))
        });
    for (id, key) in env_keys {
        if !skip(id) && (found.contains_key(id) || catalog.contains(id)) {
            let entry = add_source(&mut found, id, "env");
            entry.removable = false;
            entry.env.retain(|name| name != key);
            entry.env.insert(0, key.to_owned());
        }
    }
    for id in catalog {
        if !skip(id) && !found.contains_key(id) {
            add_source(&mut found, id, "catalog").removable = false;
        }
    }
    if integrations.is_null() {
        found.values_mut().for_each(|entry| entry.removable = false);
    }
    found.into_values().collect()
}

const CONFIG_GROUPS: [(&str, &str, &str); 2] = [
    ("provider", "/options/baseURL", "/npm"),
    ("providers", "/settings/baseURL", "/package"),
];

fn add_source<'a>(
    found: &'a mut std::collections::BTreeMap<String, FoundProvider>,
    id: &str,
    source: &'static str,
) -> &'a mut FoundProvider {
    let entry = found.entry(id.to_owned()).or_insert_with(|| FoundProvider {
        id: id.to_owned(),
        name: None,
        base_url: None,
        npm: None,
        env: Vec::new(),
        sources: Vec::new(),
        config_path: None,
        removable: true,
    });
    if !entry.sources.iter().any(|existing| existing == source) {
        entry.sources.push(source.to_owned());
    }
    entry
}

pub fn delete_found_provider(id: &str) -> Result<()> {
    static REWRITE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _lock = REWRITE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (layers, unread) = user_configs();
    if let Some(problem) = unread.into_iter().next() {
        return Err(anyhow!("{problem}"));
    }
    let found = found_providers([], &Value::Null)
        .into_iter()
        .find(|found| found.id == id)
        .ok_or_else(|| FoundProviderGone(id.to_owned()))?;
    let defines = |config: &Value| {
        CONFIG_GROUPS.iter().any(|(group, ..)| {
            config
                .get(group)
                .and_then(|blocks| blocks.get(id))
                .is_some()
        })
    };
    let layers: Vec<_> = layers
        .into_iter()
        .filter(|layer| defines(&layer.value))
        .collect();
    for layer in &layers {
        if layer.rewritable {
            continue;
        }
        return Err(match &layer.path {
            Some(path) => anyhow!(
                "OpenResearch can't edit {} because it has comments. Remove the `{id}` provider there, then re-check OpenCode.",
                path.display()
            ),
            None => anyhow!(
                "`OPENCODE_CONFIG_CONTENT` in your environment sets up {id}. Remove it there, or turn this provider off."
            ),
        });
    }
    for path in layers.iter().filter_map(|layer| layer.path.as_ref()) {
        rewrite_json(path, None, |config| {
            for (group, ..) in CONFIG_GROUPS {
                if let Some(blocks) = config.get_mut(group).and_then(Value::as_object_mut) {
                    blocks.retain(|key, _| key != id);
                }
            }
        })?;
    }
    if found.sources.iter().any(|source| source == "auth") {
        database::sign_out_everywhere(
            &opencode_db(NativeStore::Isolated),
            &opencode_db(NativeStore::Legacy),
            id,
        )?;
        if let Some(path) =
            opencode_auth_path().filter(|_| auth_json_providers().iter().any(|p| p == id))
        {
            rewrite_json(&path, Some(0o600), |auth| {
                if let Some(auth) = auth.as_object_mut() {
                    auth.retain(|key, _| key != id);
                }
            })?;
        }
    }
    Ok(())
}

#[derive(Debug)]
pub struct FoundProviderGone(String);

impl std::fmt::Display for FoundProviderGone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "OpenResearch can't find where your OpenCode sets up {}. Remove it in OpenCode, or turn this provider off.",
            self.0
        )
    }
}

impl std::error::Error for FoundProviderGone {}

fn rewrite_json(path: &Path, mode: Option<u32>, change: impl FnOnce(&mut Value)) -> Result<()> {
    let path = std::fs::canonicalize(path)
        .map_err(|error| anyhow!("Could not read {}: {error}", path.display()))?;
    let text = std::fs::read_to_string(&path)
        .map_err(|error| anyhow!("Could not read {}: {error}", path.display()))?;
    let mut value: Value = serde_json::from_str(&text).map_err(|error| {
        anyhow!(
            "{} is not valid JSON ({error}). Fix it, then try again.",
            path.display()
        )
    })?;
    change(&mut value);
    let mut bytes = serde_json::to_vec_pretty(&value)?;
    bytes.push(b'\n');
    system::atomic_write_with_mode(&path, &bytes, mode)
        .map_err(|error| anyhow!("Could not write {}: {error}", path.display()))
}

pub(super) fn snapshot_config() -> (Value, bool) {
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
        let path = system::config::test_contained(PathBuf::from(custom));
        let parsed = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok());
        unresolved |= path.exists() && parsed.is_none();
        parsed.unwrap_or(Value::Null)
    } else {
        let dir = system::shell_env::var("OPENCODE_CONFIG_DIR")
            .map(|dir| system::config::test_contained(dir.into()))
            .unwrap_or_else(|| crate::kit::xdg_config_home().join("opencode"));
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

pub(super) fn opencode_providers() -> Vec<String> {
    let mut ids = auth_json_providers();
    let db = opencode_db(NativeStore::Legacy);
    match database::credential_integrations(&db) {
        Ok(found) => ids.extend(found),
        Err(error) => eprintln!(
            "orx up: could not read OpenCode's sign-ins in {}: {error:#}",
            db.display()
        ),
    }
    ids.sort();
    ids.dedup();
    ids
}

fn auth_json_providers() -> Vec<String> {
    let Some(auth) = opencode_auth_path().and_then(read_json) else {
        return Vec::new();
    };
    match auth.as_object() {
        Some(map) => map.keys().cloned().collect(),
        None => Vec::new(),
    }
}

pub(super) fn model_provider(id: &str) -> &str {
    id.split_once('/').map_or(id, |(provider, _)| provider)
}

pub(super) fn local_providers(config: &Value) -> Vec<(&str, &Value)> {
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

pub(super) fn provider_enabled(config: &Value, id: &str) -> bool {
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
