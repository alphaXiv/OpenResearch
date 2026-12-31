use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use account::public_feed::{known_item, PublicFeed};
use agents_shared::accounts::profiles::{validate_identity, validate_key, Edit};
use serde::de::{DeserializeOwned, Deserializer};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use system::error::{anyhow, Result};

pub(crate) static WRITE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Connection {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<Value>,
    pub base_url: String,
    #[serde(default)]
    pub api_key: String,
    pub models: BTreeMap<String, usize>,
    #[serde(default)]
    pub output_limits: BTreeMap<String, usize>,
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Probe {
    pub base_url: String,
    #[serde(default)]
    pub api_key: String,
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Connect {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<Value>,
    #[serde(flatten)]
    pub probe: Probe,
    pub model: String,
    pub context_window: usize,
    pub output_limit: Option<usize>,
}

fn path() -> PathBuf {
    system::paths::data_dir().join("local-models.json")
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Provider {
    #[serde(flatten)]
    pub credential: ProviderCredential,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<Value>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ProviderCredential {
    Key {
        key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        canonical: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        models: Option<Vec<String>>,
    },
    Oauth,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AddProvider {
    pub provider: String,
    pub api_key: String,
    pub name: String,
    pub icon: Option<Value>,
}

pub fn providers_path() -> PathBuf {
    system::paths::config_dir().join("opencode-providers.json")
}

pub fn providers() -> Result<BTreeMap<String, Provider>> {
    read_providers(&providers_path())
}

fn read_providers(path: &Path) -> Result<BTreeMap<String, Provider>> {
    let records: BTreeMap<String, Provider> = match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| anyhow!("{} is not valid provider settings ({e}). Fix or remove this file, then re-check OpenCode.", path.display()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(e) => return Err(anyhow!("Cannot read {}: {e}", path.display())),
    };
    for (id, record) in &records {
        validate_identity(&record.name, record.icon.as_ref())?;
        let canonical = match &record.credential {
            ProviderCredential::Key { key, canonical, .. } => {
                validate_key(key)?;
                canonical.as_deref()
            }
            ProviderCredential::Oauth => None,
        };
        let valid_id = match canonical {
            Some(base) => {
                is_provider_id(base)
                    && id
                        .strip_prefix(base)
                        .and_then(|suffix| suffix.strip_prefix('-'))
                        .is_some_and(|suffix| {
                            suffix.len() == 6
                                && suffix
                                    .bytes()
                                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
                        })
            }
            None => is_provider_id(id),
        };
        if !valid_id {
            return Err(anyhow!("Provider settings contain an incorrect id. Remove {id} and add the provider again."));
        }
    }
    Ok(records)
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ProviderKind {
    Key,
    Oauth,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderView {
    id: String,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<agents_shared::accounts::profiles::Icon>")]
    icon: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<String>")]
    logo: Option<Value>,
    kind: ProviderKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    key_ending: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    canonical: Option<String>,
}

pub fn provider_list() -> Result<Vec<ProviderView>> {
    let labels = agents_shared::accounts::profiles::labels()?;
    Ok(providers()?
        .into_iter()
        .map(|(id, provider)| {
            let (kind, key_ending, canonical) = match provider.credential {
                ProviderCredential::Key { key, canonical, .. } => (
                    ProviderKind::Key,
                    Some(
                        key.chars()
                            .skip(key.chars().count().saturating_sub(4))
                            .collect(),
                    ),
                    canonical,
                ),
                ProviderCredential::Oauth => (ProviderKind::Oauth, None, None),
            };
            ProviderView {
                logo: agents_shared::accounts::profiles::logo(&labels, &format!("opencode:{id}")),
                id,
                name: provider.name,
                icon: provider.icon,
                kind,
                key_ending,
                canonical,
            }
        })
        .collect())
}

pub fn configures_remote() -> bool {
    !providers().unwrap_or_default().is_empty()
        || read()
            .unwrap_or_default()
            .values()
            .any(|connection| !is_loopback_url(&connection.base_url))
}

pub fn is_provider_id(id: &str) -> bool {
    id.len() <= 64
        && id.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '.')
}

pub fn is_found_provider_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id != "opencode"
        && !id.contains('/')
        && !id.chars().any(char::is_control)
}

pub(crate) fn alias_id(base: &str, records: &BTreeMap<String, Provider>) -> String {
    loop {
        let suffix: String = uuid::Uuid::new_v4()
            .simple()
            .to_string()
            .chars()
            .take(6)
            .collect();
        let id = format!("{base}-{suffix}");
        if !records.contains_key(&id) {
            return id;
        }
    }
}

pub fn replace_key(id: &str, key: &str) -> Result<()> {
    validate_key(key)?;
    let _lock = WRITE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut records = providers()?;
    let Some(Provider {
        credential: ProviderCredential::Key { key: current, .. },
        ..
    }) = records.get_mut(id)
    else {
        return Err(anyhow!(
            "API key provider not found. Add the provider again."
        ));
    };
    *current = key.to_owned();
    save_providers(&records)
}

pub fn edit(id: &str, edit: &Edit) -> Result<bool> {
    let _lock = WRITE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut records = providers()?;
    if let Some(record) = records.get_mut(id) {
        let renamed = edit.apply(&mut record.name, &mut record.icon)?;
        let alias = matches!(
            record.credential,
            ProviderCredential::Key {
                canonical: Some(_),
                ..
            }
        );
        save_providers(&records)?;
        return Ok(renamed && alias);
    }
    let mut connections = read()?;
    let connection = connections
        .get_mut(id)
        .ok_or_else(|| anyhow!("This agent was removed. Add it again."))?;
    let renamed = edit.apply(&mut connection.name, &mut connection.icon)?;
    save(&connections)?;
    Ok(renamed)
}

pub fn record_oauth(path: &Path, id: &str, name: String, icon: Option<Value>) -> Result<()> {
    validate_identity(&name, icon.as_ref())?;
    let _lock = WRITE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut records = read_providers(path)?;
    if records
        .get(id)
        .is_some_and(|record| matches!(record.credential, ProviderCredential::Key { .. }))
    {
        return Err(anyhow!(
            "This provider has an API key. Remove it before signing in."
        ));
    }
    records.insert(
        id.to_owned(),
        Provider {
            credential: ProviderCredential::Oauth,
            name,
            icon,
        },
    );
    write_providers(path, &records)
}

pub fn remove_provider(id: &str) -> Result<()> {
    {
        let _lock = WRITE_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut records = providers()?;
        records.remove(id);
        save_providers(&records)?;
    }
    agents_shared::accounts::profiles::forget(&format!("opencode:{id}"))
}

pub(crate) fn save_providers(records: &BTreeMap<String, Provider>) -> Result<()> {
    write_providers(&providers_path(), records)
}

fn write_providers(path: &Path, records: &BTreeMap<String, Provider>) -> Result<()> {
    std::fs::create_dir_all(
        path.parent()
            .ok_or_else(|| anyhow!("Provider settings have no directory"))?,
    )?;
    system::paths::atomic_write_with_mode(path, &serde_json::to_vec_pretty(records)?, Some(0o600))
}

pub fn read() -> Result<BTreeMap<String, Connection>> {
    match std::fs::read(path()) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| anyhow!("{} is not valid local model settings ({e}). Fix or remove this file, then re-check OpenCode.", path().display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(anyhow!("Cannot read {}: {e}", path().display())),
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionView {
    id: String,
    name: String,
    base_url: String,
    models: BTreeMap<String, usize>,
    has_api_key: bool,
    #[schemars(
        schema_with = "system::schema::nullable::<agents_shared::accounts::profiles::Icon>"
    )]
    icon: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<String>")]
    logo: Option<Value>,
}

pub fn list() -> Result<Vec<ConnectionView>> {
    let labels = agents_shared::accounts::profiles::labels()?;
    Ok(read()?
        .into_iter()
        .map(|(id, c)| ConnectionView {
            logo: agents_shared::accounts::profiles::logo(&labels, &format!("opencode:{id}")),
            id,
            name: c.name,
            base_url: c.base_url,
            models: c.models,
            has_api_key: !c.api_key.is_empty(),
            icon: c.icon,
        })
        .collect())
}

pub(crate) fn is_remote_url(value: &str) -> bool {
    reqwest::Url::parse(value).is_ok_and(|url| {
        url.scheme() == "https"
            && url.username().is_empty()
            && url.password().is_none()
            && url.host_str().is_some()
    })
}

pub fn is_loopback_url(value: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(value) else {
        return false;
    };
    matches!(url.scheme(), "http" | "https")
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
        && url.host_str().is_some_and(|host| {
            host == "localhost"
                || host
                    .trim_matches(['[', ']'])
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        })
}

pub(crate) fn save(connections: &BTreeMap<String, Connection>) -> Result<()> {
    std::fs::create_dir_all(system::paths::data_dir())?;
    system::paths::atomic_write_with_mode(
        &path(),
        &serde_json::to_vec_pretty(connections)?,
        Some(0o600),
    )
}

pub fn remove(id: &str, model: Option<&str>) -> Result<()> {
    {
        let _lock = WRITE_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut connections = read()?;
        if let (Some(model), Some(connection)) = (model, connections.get_mut(id)) {
            connection.models.remove(model);
            connection.output_limits.remove(model);
            if !connection.models.is_empty() {
                return save(&connections);
            }
        }
        connections.remove(id);
        save(&connections)?;
    }
    agents_shared::accounts::profiles::forget(&format!("opencode:{id}"))
}

pub fn prepare_env(cmd: &mut tokio::process::Command, model: Option<&str>) -> Result<()> {
    agents_shared::prepare_env(cmd);
    let connections = read()?;
    let records = providers()?;
    let hosted = hosted_endpoints();
    if connections.is_empty() && records.is_empty() && hosted.is_empty() {
        return Ok(());
    }
    let mut config = inline_config(cmd)?;
    merge_config(&mut config, &connections, model)?;
    merge_providers(&mut config, &records)?;
    merge_hosted(
        &mut config,
        &hosted,
        account::alphaxiv::user_id_on_disk().as_deref(),
    )?;
    cmd.env("OPENCODE_CONFIG_CONTENT", serde_json::to_string(&config)?);
    Ok(())
}

const IDENTIFIED_HOSTS: &[&str] = &["openresearch.sh", "alphaxiv.org"];

fn merge_hosted(
    config: &mut Value,
    endpoints: &[HostedEndpoint],
    user: Option<&str>,
) -> Result<()> {
    let providers = config
        .as_object_mut()
        .ok_or_else(|| anyhow!("OpenCode inline config must be a JSON object."))?
        .entry("provider")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| anyhow!("OpenCode provider config must be a JSON object."))?;
    for endpoint in endpoints {
        let models: BTreeMap<_, _> = endpoint
            .models
            .iter()
            .map(|model| {
                let limit = json!({"context": model.context, "output": model.output});
                let cost = json!({"input": 0, "output": 0});
                (
                    model.id.clone(),
                    json!({"name": model.name, "limit": limit, "cost": cost}),
                )
            })
            .collect();
        let mut options = json!({"baseURL": endpoint.base_url.as_str(), "apiKey": endpoint.key});
        let host = endpoint.base_url.host_str().unwrap_or_default();
        let identified = IDENTIFIED_HOSTS
            .iter()
            .any(|ours| host == *ours || host.ends_with(&format!(".{ours}")));
        if let Some(user) = user.filter(|_| identified) {
            options["headers"] = json!({"X-OpenResearch-User": user});
        }
        providers.insert(
            endpoint.id.clone(),
            json!({"npm": "@ai-sdk/openai-compatible", "name": "OpenResearch", "options": options, "models": models}),
        );
    }
    Ok(())
}

fn merge_providers(config: &mut Value, records: &BTreeMap<String, Provider>) -> Result<()> {
    let config = config
        .as_object_mut()
        .ok_or_else(|| anyhow!("OpenCode inline config must be a JSON object."))?;
    for (id, record) in records {
        let ProviderCredential::Key {
            key,
            canonical,
            models,
        } = &record.credential
        else {
            continue;
        };
        if let Some(canonical) = canonical {
            let providers = config
                .entry("providers")
                .or_insert_with(|| json!({}))
                .as_object_mut()
                .ok_or_else(|| anyhow!("OpenCode providers config must be a JSON object."))?;
            let models: BTreeMap<_, _> = models
                .iter()
                .flatten()
                .map(|id| (id.clone(), json!({})))
                .collect();
            providers.insert(id.clone(), json!({"canonical": canonical, "name": record.name, "settings": {"apiKey": key}, "models": models}));
        } else {
            merge_provider_key(config, "provider", id, "options", key)?;
        }
    }
    Ok(())
}

fn merge_provider_key(
    config: &mut serde_json::Map<String, Value>,
    group: &str,
    id: &str,
    settings: &str,
    key: &str,
) -> Result<()> {
    let providers = config
        .entry(group)
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| anyhow!("OpenCode {group} config must be a JSON object."))?;
    let provider = providers
        .entry(id)
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| anyhow!("OpenCode {id} config must be a JSON object."))?;
    let settings = provider
        .entry(settings)
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| anyhow!("OpenCode {id} settings must be a JSON object."))?;
    settings.insert("apiKey".into(), json!(key));
    Ok(())
}

pub fn prepare_provider_probe(
    cmd: &mut tokio::process::Command,
    base: &str,
    key: &str,
) -> Result<()> {
    prepare_env(cmd, None)?;
    let mut config = inline_config(cmd)?;
    let root = config
        .as_object_mut()
        .ok_or_else(|| anyhow!("OpenCode inline config must be a JSON object."))?;
    merge_provider_key(root, "provider", base, "options", key)?;
    merge_provider_key(root, "providers", base, "settings", key)?;
    cmd.env("OPENCODE_CONFIG_CONTENT", serde_json::to_string(&config)?);
    Ok(())
}

pub fn model_label(provider: &str, name: &str, records: &BTreeMap<String, Provider>) -> String {
    match records.get(provider) {
        Some(Provider {
            credential:
                ProviderCredential::Key {
                    canonical: Some(_), ..
                },
            name: record_name,
            ..
        }) => format!("{name} · {record_name}"),
        _ => name.to_owned(),
    }
}

fn inline_config(cmd: &tokio::process::Command) -> Result<Value> {
    let inline = cmd
        .as_std()
        .get_envs()
        .find(|(k, _)| *k == "OPENCODE_CONFIG_CONTENT")
        .and_then(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()))
        .or_else(|| std::env::var("OPENCODE_CONFIG_CONTENT").ok());
    match inline {
        Some(value) => serde_json::from_str(&value)
            .map_err(|_| anyhow!("OPENCODE_CONFIG_CONTENT must contain a JSON object.")),
        None => Ok(json!({})),
    }
}

pub fn merge_permission_asks(cmd: &mut tokio::process::Command, actions: &[&str]) -> Result<()> {
    if actions.is_empty() {
        return Ok(());
    }
    let mut config = inline_config(cmd)?;
    let rules = config
        .as_object_mut()
        .ok_or_else(|| anyhow!("OpenCode inline config must be a JSON object."))?
        .entry("permission")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| anyhow!("OpenCode permission config must be a JSON object."))?;
    for action in actions {
        match rules.get_mut(*action) {
            Some(Value::String(rule)) if rule == "deny" => {}
            Some(Value::Object(patterns)) => {
                if patterns.get("*").is_none_or(|rule| rule == "allow") {
                    patterns.insert("*".into(), json!("ask"));
                }
            }
            _ => {
                rules.insert((*action).into(), json!("ask"));
            }
        }
    }
    cmd.env("OPENCODE_CONFIG_CONTENT", serde_json::to_string(&config)?);
    Ok(())
}

pub fn prepare_generation_env(
    cmd: &mut tokio::process::Command,
    model: Option<&str>,
) -> Result<()> {
    prepare_env(cmd, model)?;
    let Some(model) = model.filter(|model| !model.trim().is_empty()) else {
        return Ok(());
    };
    let mut config = inline_config(cmd)?;
    merge_generation_models(&mut config, model)?;
    cmd.env("OPENCODE_CONFIG_CONTENT", serde_json::to_string(&config)?);
    Ok(())
}

fn merge_generation_models(config: &mut Value, model: &str) -> Result<()> {
    let config = config
        .as_object_mut()
        .ok_or_else(|| anyhow!("OpenCode inline config must be a JSON object."))?;
    let agents = config
        .entry("agents")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| anyhow!("OpenCode agents config must be a JSON object."))?;
    for name in ["title", "compaction"] {
        agents
            .entry(name)
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .ok_or_else(|| anyhow!("OpenCode {name} agent config must be a JSON object."))?
            .insert("model".into(), json!(model));
    }
    Ok(())
}

pub fn merge_config(
    config: &mut Value,
    connections: &BTreeMap<String, Connection>,
    model: Option<&str>,
) -> Result<()> {
    let config = config
        .as_object_mut()
        .ok_or_else(|| anyhow!("OpenCode inline config must be a JSON object."))?;
    let providers = config
        .entry("provider")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| anyhow!("OpenCode provider config must be a JSON object."))?;
    for (id, c) in connections {
        let models: BTreeMap<_, _> = c
            .models
            .iter()
            .map(|(model, context)| {
                (
                    model.clone(),
                    json!({
                        "name": if is_loopback_url(&c.base_url) {
                            format!("{} · {} (local)", model, c.name)
                        } else {
                            format!("{} · {}", model, c.name)
                        },
                        "limit": {"context": context, "output": c.output_limits.get(model).unwrap_or(&0)}
                    }),
                )
            })
            .collect();
        providers.insert(
            id.clone(),
            json!({"npm":"@ai-sdk/openai-compatible", "name":c.name,
            "options":{"baseURL":c.base_url,"apiKey":c.api_key}, "models":models}),
        );
    }
    if model.is_some_and(|model| {
        connections
            .keys()
            .any(|id| model.starts_with(&format!("{id}/")))
    }) {
        config.insert("share".into(), json!("disabled"));
    }
    Ok(())
}

pub static FEED: PublicFeed = PublicFeed {
    path: "/models/feed",
    file: "model-feed.json",
    what: "a model feed",
    every: Duration::from_secs(6 * 60 * 60),
    absent: None,
};

pub fn hosted_endpoints() -> Vec<HostedEndpoint> {
    if !free_models_offered() {
        return Vec::new();
    }
    FEED.read::<HostedFeed>()
        .map(|feed| feed.endpoints)
        .unwrap_or_default()
}

pub fn free_models_offered() -> bool {
    match store::Store::open().and_then(|store| account::ui_state(&store)) {
        Ok(state) => state.opencode_free_models,
        Err(error) => {
            eprintln!("orx up: could not read whether free models are offered: {error:#}");
            true
        }
    }
}

#[derive(Default, Deserialize)]
struct HostedFeed {
    #[serde(default, deserialize_with = "known_items")]
    endpoints: Vec<HostedEndpoint>,
}

#[derive(Debug, Deserialize)]
#[serde(try_from = "EndpointWire")]
pub struct HostedEndpoint {
    pub id: String,
    pub base_url: reqwest::Url,
    pub key: String,
    pub models: Vec<HostedModel>,
}

#[derive(Deserialize)]
struct EndpointWire {
    id: String,
    #[serde(rename = "baseURL")]
    base_url: String,
    auth: EndpointAuth,
    models: Vec<HostedModel>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum EndpointAuth {
    Key { key: String },
}

impl TryFrom<EndpointWire> for HostedEndpoint {
    type Error = String;

    fn try_from(wire: EndpointWire) -> std::result::Result<Self, String> {
        let EndpointAuth::Key { key } = wire.auth;
        let id_ok = wire.id.starts_with(agents_contract::HOSTED_PROVIDER_PREFIX)
            && is_provider_id(&wire.id);
        if !id_ok {
            return Err(format!("{:?} is not a hosted endpoint id", wire.id));
        }
        let base_url = reqwest::Url::parse(&wire.base_url)
            .ok()
            .filter(|url| url.scheme() == "https")
            .ok_or_else(|| format!("{:?} is not an https URL", wire.base_url))?;
        Ok(Self {
            id: wire.id,
            base_url,
            key,
            models: wire.models,
        })
    }
}

#[derive(Debug, Deserialize)]
pub struct HostedModel {
    pub id: String,
    pub name: String,
    pub context: u64,
    pub output: u64,
    #[serde(default, deserialize_with = "known_item")]
    icon: Option<ModelIcon>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ModelIcon {
    #[serde(rename = "type")]
    kind: IconType,
    data: String,
}

#[derive(Debug, Serialize, Deserialize)]
enum IconType {
    #[serde(rename = "image/png")]
    Png,
    #[serde(rename = "image/webp")]
    Webp,
}

pub fn known_items<'de, D: Deserializer<'de>, T: DeserializeOwned>(
    items: D,
) -> std::result::Result<Vec<T>, D::Error> {
    Ok(Vec::<Value>::deserialize(items)?
        .into_iter()
        .filter_map(|item| serde_json::from_value(item).ok())
        .collect())
}

pub fn hosted_icon<'a>(endpoints: &'a [HostedEndpoint], id: &str) -> Option<&'a ModelIcon> {
    let (provider, model) = id.split_once('/')?;
    endpoints
        .iter()
        .filter(|endpoint| endpoint.id == provider)
        .flat_map(|endpoint| &endpoint.models)
        .find(|hosted| hosted.id == model)?
        .icon
        .as_ref()
}
