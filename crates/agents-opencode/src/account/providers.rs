use std::collections::HashSet;
use std::path::Path;

use serde_json::{json, Value};

use super::super::process::{credential_integrations, sign_out_everywhere};
use crate::process::native::{
    local_models, opencode_auth_path, opencode_db, provider_enabled, user_configs, CONFIG_GROUPS,
};
use agents_contract::FoundProvider;
use agents_shared::agent_home::AgentHome;
use agents_shared::detect::read_json;
use system::error::{anyhow, Result};

pub(crate) fn env_only_providers(
    integrations: &Value,
    records: &std::collections::BTreeMap<String, local_models::Provider>,
) -> HashSet<String> {
    let (layers, _) = user_configs();
    let endpoints = local_models::read().unwrap_or_default();
    let mut explicit = HashSet::new();
    for layer in &layers {
        for (group, ..) in CONFIG_GROUPS {
            if let Some(blocks) = layer.value.get(group).and_then(Value::as_object) {
                explicit.extend(blocks.keys().cloned());
            }
        }
    }
    integrations["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|integration| {
            let id = integration["id"].as_str()?;
            if id == "opencode"
                || id.starts_with(agents_contract::HOSTED_PROVIDER_PREFIX)
                || records.contains_key(id)
                || endpoints.contains_key(id)
                || explicit.contains(id)
            {
                return None;
            }
            let connections = integration["connections"].as_array()?;
            let env_only = !connections.is_empty()
                && connections
                    .iter()
                    .all(|connection| connection["type"] == "env");
            env_only.then(|| id.to_owned())
        })
        .collect()
}

pub(crate) fn terminal_logins(
    integrations: &Value,
    records: &std::collections::BTreeMap<String, local_models::Provider>,
    config: &Value,
) -> Vec<String> {
    let in_terminal = opencode_providers();
    integrations["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|integration| {
            let has = |list: &str, kind: &str| {
                integration[list]
                    .as_array()
                    .is_some_and(|items| items.iter().any(|item| item["type"] == kind))
            };
            has("methods", "oauth") && !has("connections", "credential")
        })
        .filter_map(|integration| integration["id"].as_str())
        .filter(|id| {
            in_terminal.iter().any(|provider| provider == id)
                && !records.contains_key(*id)
                && provider_enabled(config, id)
        })
        .map(str::to_owned)
        .collect()
}

pub(crate) fn found_providers<'a>(
    catalog: impl IntoIterator<Item = &'a str>,
    integrations: &Value,
    terminal_logins: &[String],
) -> Vec<FoundProvider> {
    let (layers, _) = user_configs();
    let records = local_models::providers().unwrap_or_default();
    let endpoints = local_models::read().unwrap_or_default();
    let owned = |id: &str| {
        id == "opencode"
            || id.starts_with(agents_contract::HOSTED_PROVIDER_PREFIX)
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
        if !skip(&id) && !terminal_logins.contains(&id) {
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
    let found = found_providers([], &Value::Null, &[])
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
        sign_out_everywhere(
            &opencode_db(AgentHome::Isolated),
            &opencode_db(AgentHome::Personal),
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
    system::paths::atomic_write_with_mode(&path, &bytes, mode)
        .map_err(|error| anyhow!("Could not write {}: {error}", path.display()))
}

pub(crate) fn opencode_providers() -> Vec<String> {
    let mut ids = auth_json_providers();
    let db = opencode_db(AgentHome::Personal);
    match credential_integrations(&db) {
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
