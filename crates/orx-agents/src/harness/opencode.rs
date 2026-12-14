use crate::api::{AgentSpec, Caps, SkillLayout};
use std::collections::HashSet;

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::detect::read_json;

use super::options::{
    HarnessOptions, OptionChoice, PermissionMode, PlanActivation, REASONING_DEFAULT_ID,
};

use crate::error::{anyhow, Result};

use crate::harness::api::{PromptAnswer, WirePart, WirePrompt, WireToolState};

use crate::native_store::{self, NativeStore};

use orx_system::net::is_loopback_url;

pub struct OpenCode;

impl OpenCode {
    pub fn spec(&self) -> &'static AgentSpec {
        static SPEC: std::sync::LazyLock<AgentSpec> = std::sync::LazyLock::new(|| AgentSpec {
            id: "opencode",
            name: "OpenCode",
            caps: Caps {
                chat: true,
                steering: true,
                resume: true,
                compaction: true,
                one_shot_honours_model: true,
                runs_without_tools: true,
                acp: false,
                forks_native_session: false,
                plan_by_permission: false,
                plan_exit_resets: false,
                clear_model_resets_thread: false,
                model_catalog: false,
                bypass_needs_consent: false,
                compaction_needs_model: true,
            },
            options: HarnessOptions::none().with_permission_choices(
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
            ),
            skills: SkillLayout {
                shim: Some(super::CLAUDE_SKILL),
                session_dir: Some(".opencode/skills"),
            },
        });
        &SPEC
    }
}

pub fn opencode_auth_path() -> Option<PathBuf> {
    let base = crate::shell_env::var("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| crate::config::home_dir().map(|h| h.join(".local").join("share")))?;
    Some(crate::config::test_contained(
        base.join("opencode").join("auth.json"),
    ))
}

#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FoundProvider {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub npm: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub env: Vec<String>,
    pub sources: Vec<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub config_path: Option<PathBuf>,
    pub removable: bool,
}

pub struct UserConfig {
    path: Option<PathBuf>,
    value: Value,
    rewritable: bool,
}

pub fn user_configs() -> (Vec<UserConfig>, Vec<String>) {
    let stock = super::xdg_config_home().join("opencode");
    let custom = crate::config::env_path("OPENCODE_CONFIG").map(crate::config::test_contained);
    let dir = crate::config::env_path("OPENCODE_CONFIG_DIR").map(crate::config::test_contained);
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
    if let Some(value) = crate::shell_env::var("OPENCODE_CONFIG_CONTENT")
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

pub fn parse_jsonc(text: &str) -> Option<Value> {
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

pub fn outside_strings(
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

pub fn found_providers<'a>(
    catalog: impl IntoIterator<Item = &'a str>,
    integrations: &Value,
) -> Vec<FoundProvider> {
    let (layers, _) = user_configs();
    let records = crate::local_models::providers().unwrap_or_default();
    let endpoints = crate::local_models::read().unwrap_or_default();
    let owned = |id: &str| {
        id == "opencode"
            || id.starts_with(crate::model_routes::HOSTED_PROVIDER_PREFIX)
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

pub const CONFIG_GROUPS: [(&str, &str, &str); 2] = [
    ("provider", "/options/baseURL", "/npm"),
    ("providers", "/settings/baseURL", "/package"),
];

pub fn is_found_provider_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id != "opencode"
        && !id.contains('/')
        && !id.chars().any(char::is_control)
}

pub fn add_source<'a>(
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
    if !entry.sources.contains(&source) {
        entry.sources.push(source);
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
    if found.sources.contains(&"auth") {
        native_store::opencode_database::sign_out_everywhere(
            &native_store::opencode_db(NativeStore::Isolated),
            &native_store::opencode_db(NativeStore::Legacy),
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

pub fn rewrite_json(path: &Path, mode: Option<u32>, change: impl FnOnce(&mut Value)) -> Result<()> {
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
    crate::paths::atomic_write_with_mode(&path, &bytes, mode)
        .map_err(|error| anyhow!("Could not write {}: {error}", path.display()))
}

pub fn snapshot_config() -> (Value, bool) {
    let connections = crate::local_models::read().unwrap_or_default();
    let mut unresolved = false;
    let mut config = if let Some(content) = crate::shell_env::var("OPENCODE_CONFIG_CONTENT") {
        let parsed = serde_json::from_str::<Value>(&content.to_string_lossy());
        unresolved = parsed.is_err();
        parsed.unwrap_or(Value::Null)
    } else if !connections.is_empty() {
        json!({})
    } else if let Some(custom) = crate::shell_env::var("OPENCODE_CONFIG") {
        let path = crate::config::test_contained(PathBuf::from(custom));
        let parsed = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok());
        unresolved = path.exists() && parsed.is_none();
        parsed.unwrap_or(Value::Null)
    } else {
        let dir = crate::shell_env::var("OPENCODE_CONFIG_DIR")
            .map(|dir| crate::config::test_contained(dir.into()))
            .unwrap_or_else(|| super::xdg_config_home().join("opencode"));
        let json = dir.join("opencode.json");
        let parsed = std::fs::read_to_string(&json)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok());
        unresolved = dir.join("opencode.jsonc").exists() || (json.exists() && parsed.is_none());
        parsed.unwrap_or(Value::Null)
    };
    if !connections.is_empty() && config.is_object() {
        let _ = crate::local_models::merge_config(&mut config, &connections, None);
    }
    (config, unresolved)
}

pub fn opencode_providers() -> Vec<String> {
    let mut ids = auth_json_providers();
    let db = native_store::opencode_db(NativeStore::Legacy);
    match native_store::opencode_database::credential_integrations(&db) {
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

pub fn auth_json_providers() -> Vec<String> {
    let Some(auth) = opencode_auth_path().and_then(read_json) else {
        return Vec::new();
    };
    match auth.as_object() {
        Some(map) => map.keys().cloned().collect(),
        None => Vec::new(),
    }
}

pub fn model_provider(id: &str) -> &str {
    id.split_once('/').map_or(id, |(provider, _)| provider)
}

pub fn local_providers(config: &Value) -> Vec<(&str, &Value)> {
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

pub fn provider_enabled(config: &Value, id: &str) -> bool {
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

pub fn selected_generation_model(model: Option<&str>) -> Result<&str> {
    model
        .filter(|model| !model.trim().is_empty())
        .ok_or_else(|| anyhow!("Select an OpenCode model before generating text."))
}

pub fn opencode_variant(level: Option<&str>) -> Option<&str> {
    level.filter(|l| *l != REASONING_DEFAULT_ID)
}

pub fn to_wire_part(part: &Value) -> Option<WirePart> {
    let id = part.get("id")?.as_str()?.to_string();
    let kind = part.get("type")?.as_str()?;
    match kind {
        "text" | "reasoning" => Some(WirePart {
            id,
            kind: kind.into(),
            text: part.get("text").and_then(Value::as_str).map(str::to_string),
            tool: None,
            state: None,
            prompt: None,
            phase: None,
            children: Vec::new(),
            orx: None,
        }),
        "tool" => {
            let state = part.get("state");
            Some(WirePart {
                id,
                kind: "tool".into(),
                text: None,
                tool: part.get("tool").and_then(Value::as_str).map(str::to_string),
                state: Some(WireToolState {
                    status: state
                        .and_then(|s| s.get("status"))
                        .and_then(Value::as_str)
                        .unwrap_or("running")
                        .into(),
                    input: state.and_then(|s| s.get("input")).cloned(),
                    output: state
                        .and_then(|s| s.get("output"))
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    error: state
                        .and_then(|s| s.get("error"))
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    title: state
                        .and_then(|s| s.get("title"))
                        .and_then(Value::as_str)
                        .map(str::to_string),
                }),
                prompt: None,
                phase: None,
                children: Vec::new(),
                orx: None,
            })
        }
        _ => None,
    }
}

pub fn submitted_answers(answers: &[String], note: Option<&String>) -> Vec<String> {
    answers
        .iter()
        .chain(note.filter(|note| !note.trim().is_empty()))
        .cloned()
        .collect()
}

pub fn opencode_agent(plan_mode: bool) -> &'static str {
    if plan_mode {
        "plan"
    } else {
        "build"
    }
}

pub fn opencode_auto_approve(mode: Option<PermissionMode>) -> bool {
    matches!(mode, Some(PermissionMode::Bypass))
}

pub fn plan_exit_transition(prompt: &WirePrompt, answer: &PromptAnswer) -> Option<bool> {
    prompt.plan_exit.then(|| {
        !answer
            .answers
            .iter()
            .any(|choice| choice.eq_ignore_ascii_case("yes"))
    })
}

pub fn opencode_native_usage(tokens: &Value) -> orx_system::usage::TokenUsage {
    let field = |name| tokens.get(name).and_then(Value::as_u64);
    let cache_read_tokens = tokens.pointer("/cache/read").and_then(Value::as_u64);
    let cache_write_tokens = tokens.pointer("/cache/write").and_then(Value::as_u64);
    let reasoning_tokens = field("reasoning");
    orx_system::usage::TokenUsage {
        input_tokens: field("input").and_then(|input| {
            input
                .checked_add(cache_read_tokens?)
                .and_then(|n| n.checked_add(cache_write_tokens?))
        }),
        output_tokens: field("output").and_then(|output| output.checked_add(reasoning_tokens?)),
        cache_read_tokens,
        cache_write_tokens,
        reasoning_tokens,
    }
}

pub fn opencode_cost(value: &Value) -> Option<orx_system::usage::Cost> {
    value
        .get("cost")
        .and_then(Value::as_f64)
        .and_then(|dollars| orx_system::usage::Cost::of(dollars, "USD"))
}

pub fn opencode_used_tokens(tokens: Option<&Value>) -> Option<u64> {
    let tokens = tokens?;
    let field = |v: &Value, name: &str| v.get(name).and_then(Value::as_u64).unwrap_or(0);
    let cache = tokens.get("cache").unwrap_or(&Value::Null);
    let total = field(tokens, "input")
        + field(tokens, "output")
        + field(tokens, "reasoning")
        + field(cache, "read")
        + field(cache, "write");
    (total > 0).then_some(total)
}
