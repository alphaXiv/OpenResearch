use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use crate::error::{anyhow, Result};
use crate::local::agent_profiles::{validate_identity, Edit};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

static WRITE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Connection {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<Value>,
    pub base_url: String,
    #[serde(default)]
    pub api_key: String,
    pub models: BTreeMap<String, ModelLimit>,
}

/// One model on a connection: a bare context window, or a context window
/// plus the maximum output tokens the endpoint accepts. Older files stored
/// the bare number, which keeps deserializing as [`ModelLimit::Context`].
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub enum ModelLimit {
    Context(usize),
    Windows {
        context: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<usize>,
    },
}

impl ModelLimit {
    fn context(&self) -> usize {
        match self {
            Self::Context(context) => *context,
            Self::Windows { context, .. } => *context,
        }
    }

    fn output(&self) -> Option<usize> {
        match self {
            Self::Context(_) => None,
            Self::Windows { output, .. } => *output,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Probe {
    pub base_url: String,
    #[serde(default)]
    pub api_key: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Connect {
    pub name: String,
    pub icon: Option<Value>,
    #[serde(flatten)]
    pub probe: Probe,
    pub model: String,
    pub context_window: usize,
    /// The maximum output tokens the endpoint accepts for this model.
    /// Endpoints that cap generation below their context window need this
    /// so chat compaction does not stall at the fallback output limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<usize>,
}

fn path() -> PathBuf {
    crate::store::data_dir().join("local-models.json")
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddProvider {
    pub provider: String,
    pub api_key: String,
    pub name: String,
    pub icon: Option<Value>,
}

pub(crate) fn providers_path() -> PathBuf {
    crate::config::config_dir().join("opencode-providers.json")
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

pub fn provider_list() -> Result<Value> {
    let labels = crate::local::agent_profiles::labels()?;
    Ok(Value::Array(
        providers()?
            .into_iter()
            .map(|(id, provider)| {
                let mut item = json!({"id": id, "name": provider.name});
                if let Some(icon) = provider.icon {
                    item["icon"] = icon;
                }
                if let Some(logo) =
                    crate::local::agent_profiles::logo(&labels, &format!("opencode:{id}"))
                {
                    item["logo"] = logo;
                }
                match provider.credential {
                    ProviderCredential::Key { key, canonical, .. } => {
                        item["kind"] = json!("key");
                        let ending: String = key
                            .chars()
                            .skip(key.chars().count().saturating_sub(4))
                            .collect();
                        item["keyEnding"] = json!(ending);
                        if let Some(canonical) = canonical {
                            item["canonical"] = json!(canonical);
                        }
                    }
                    ProviderCredential::Oauth => item["kind"] = json!("oauth"),
                }
                item
            })
            .collect(),
    ))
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

pub fn validate_key(key: &str) -> Result<()> {
    if key.is_empty() || key.len() > 512 || key.chars().any(char::is_whitespace) {
        return Err(anyhow!("Paste the API key on its own, without spaces."));
    }
    Ok(())
}

fn alias_id(base: &str, records: &BTreeMap<String, Provider>) -> String {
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

pub(crate) async fn add_provider(
    binary: Option<&crate::local::opencode::ResolvedBinary>,
    req: AddProvider,
) -> Result<String> {
    if !is_provider_id(&req.provider) {
        return Err(anyhow!("{} is not an OpenCode provider id.", req.provider));
    }
    validate_key(&req.api_key)?;
    validate_identity(&req.name, req.icon.as_ref())?;
    let mut models = None;
    loop {
        {
            let _lock = WRITE_LOCK
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut records = providers()?;
            let duplicate = records.contains_key(&req.provider);
            if !duplicate || models.is_some() {
                let id = if duplicate {
                    alias_id(&req.provider, &records)
                } else {
                    req.provider.clone()
                };
                records.insert(
                    id.clone(),
                    Provider {
                        credential: ProviderCredential::Key {
                            key: req.api_key,
                            canonical: duplicate.then_some(req.provider),
                            models: if duplicate { models } else { None },
                        },
                        name: req.name.trim().to_owned(),
                        icon: req.icon,
                    },
                );
                save_providers(&records)?;
                return Ok(id);
            }
        }
        let binary = binary
            .ok_or_else(|| anyhow!("Install OpenCode to add another key for this provider."))?;
        models = Some(
            crate::local::opencode_signin::provider_models(binary, &req.provider, &req.api_key)
                .await?,
        );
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
    crate::local::agent_profiles::forget(&format!("opencode:{id}"))
}

fn save_providers(records: &BTreeMap<String, Provider>) -> Result<()> {
    write_providers(&providers_path(), records)
}

fn write_providers(path: &Path, records: &BTreeMap<String, Provider>) -> Result<()> {
    std::fs::create_dir_all(
        path.parent()
            .ok_or_else(|| anyhow!("Provider settings have no directory"))?,
    )?;
    crate::local::git::atomic_write_with_mode(
        path,
        &serde_json::to_vec_pretty(records)?,
        Some(0o600),
    )
}

pub(crate) async fn refresh_alias_models(
    binary: &crate::local::opencode::ResolvedBinary,
) -> Result<()> {
    for (id, record) in providers()? {
        let ProviderCredential::Key {
            ref key,
            canonical: Some(ref base),
            ..
        } = record.credential
        else {
            continue;
        };
        let refreshed = crate::local::opencode_signin::provider_models(binary, base, key).await?;
        let _lock = WRITE_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut records = providers()?;
        if let Some(Provider {
            credential:
                ProviderCredential::Key {
                    key: current_key,
                    canonical,
                    models,
                },
            ..
        }) = records.get_mut(&id)
        {
            if current_key == key && canonical.as_deref() == Some(base.as_str()) {
                *models = Some(refreshed);
                save_providers(&records)?;
            }
        }
    }
    Ok(())
}

pub fn read() -> Result<BTreeMap<String, Connection>> {
    match std::fs::read(path()) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| anyhow!("{} is not valid local model settings ({e}). Fix or remove this file, then re-check OpenCode.", path().display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(anyhow!("Cannot read {}: {e}", path().display())),
    }
}

pub fn list() -> Result<Value> {
    let labels = crate::local::agent_profiles::labels()?;
    Ok(json!(read()?
        .into_iter()
        .map(|(id, c)| {
            let mut item = json!({
                "id": id, "name": c.name, "baseUrl": c.base_url,
                "models": c.models, "hasApiKey": !c.api_key.is_empty(), "icon": c.icon
            });
            if let Some(logo) =
                crate::local::agent_profiles::logo(&labels, &format!("opencode:{id}"))
            {
                item["logo"] = logo;
            }
            item
        })
        .collect::<Vec<_>>()))
}

fn is_remote_url(value: &str) -> bool {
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

#[derive(Debug)]
pub enum Unlisted {
    Unreachable { local: bool },
    NeedsKey,
    NoModels,
}

impl Unlisted {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Unreachable { .. } => "unreachable",
            Self::NeedsKey => "needsKey",
            Self::NoModels => "noModels",
        }
    }
}

impl std::fmt::Display for Unlisted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Unreachable { local: true } => "Cannot reach the local server. Start it in your model app, then check the address and try again.",
            Self::Unreachable { local: false } => "Cannot reach the server. Check the address and try again.",
            Self::NeedsKey => "The server requires an API key. Enter its key and try again.",
            Self::NoModels => "The server is running but has no models. Download and load a model in your model app, then check again.",
        })
    }
}

impl std::error::Error for Unlisted {}

pub struct Listing {
    pub models: Vec<String>,
    pub owned_by: Option<String>,
}

pub async fn discover(req: &Probe) -> Result<Vec<String>> {
    Ok(listing(req).await?.models)
}

pub async fn listing(req: &Probe) -> Result<Listing> {
    let local = is_loopback_url(&req.base_url);
    if !local && !is_remote_url(&req.base_url) {
        return Err(anyhow!(
            "Use an https:// address, or an http:// one on this computer such as http://127.0.0.1:1234/v1."
        ));
    }
    let client = if local {
        crate::net::remote_client().no_proxy()
    } else {
        crate::net::remote_client()
    }
    .redirect(reqwest::redirect::Policy::none())
    .timeout(Duration::from_secs(if local { 5 } else { 15 }))
    .build()?;
    let mut request = client.get(format!("{}/models", req.base_url.trim_end_matches('/')));
    if !req.api_key.is_empty() {
        request = request.bearer_auth(&req.api_key);
    }
    let response = request
        .send()
        .await
        .map_err(|_| Unlisted::Unreachable { local })?;
    if matches!(
        response.status(),
        reqwest::StatusCode::UNAUTHORIZED | reqwest::StatusCode::FORBIDDEN
    ) {
        return Err(if req.api_key.is_empty() {
            Unlisted::NeedsKey.into()
        } else {
            anyhow!("The server didn't accept this key. Check the key and try again.")
        });
    }
    let response = response.error_for_status().map_err(|e| {
        anyhow!(
            "The local server returned {}. Check that the address ends with /v1.",
            e.status().map(|s| s.as_u16()).unwrap_or(0)
        )
    })?;
    let data: Value = response
        .json()
        .await
        .map_err(|_| anyhow!("The server did not return an OpenAI-compatible model list."))?;
    let models = data
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("The server did not return an OpenAI-compatible model list."))?;
    let ids: Vec<_> = models
        .iter()
        .filter_map(|m| m.get("id").and_then(Value::as_str))
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .collect();
    if ids.is_empty() {
        return Err(Unlisted::NoModels.into());
    }
    let owned_by = models
        .iter()
        .find_map(|m| m.get("owned_by").and_then(Value::as_str))
        .map(str::to_owned);
    Ok(Listing {
        models: ids,
        owned_by,
    })
}

pub async fn connect(req: Connect) -> Result<(String, bool)> {
    validate_identity(&req.name, req.icon.as_ref())?;
    if req.context_window < 4096 {
        return Err(anyhow!(
            "Enter a connection name and a context window of at least 4096 tokens."
        ));
    }
    let models = discover(&req.probe).await?;
    if !models.contains(&req.model) {
        return Err(anyhow!(
            "That model is no longer available. Check the connection again."
        ));
    }
    let _lock = WRITE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut connections = read()?;
    let base = req.probe.base_url.trim_end_matches('/').to_owned();
    let id = connections
        .iter()
        .find(|(_, c)| c.base_url == base)
        .map(|(id, _)| id.clone())
        .unwrap_or_else(|| format!("orx-local-{}", uuid::Uuid::new_v4()));
    let connection = connections.entry(id.clone()).or_insert_with(|| Connection {
        name: req.name,
        icon: req.icon,
        base_url: base,
        api_key: req.probe.api_key.clone(),
        models: BTreeMap::new(),
    });
    connection.api_key = req.probe.api_key;
    let limit = match req.output_tokens {
        Some(output) => ModelLimit::Windows {
            context: req.context_window,
            output: Some(output),
        },
        None => ModelLimit::Context(req.context_window),
    };
    let created = connection.models.insert(req.model.clone(), limit).is_none();
    save(&connections)?;
    Ok((format!("{id}/{}", req.model), created))
}

fn save(connections: &BTreeMap<String, Connection>) -> Result<()> {
    std::fs::create_dir_all(crate::store::data_dir())?;
    crate::local::git::atomic_write_with_mode(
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
            if !connection.models.is_empty() {
                return save(&connections);
            }
        }
        connections.remove(id);
        save(&connections)?;
    }
    crate::local::agent_profiles::forget(&format!("opencode:{id}"))
}

pub fn prepare_env(cmd: &mut tokio::process::Command, model: Option<&str>) -> Result<()> {
    crate::local::chat::prepare_env(cmd);
    let connections = read()?;
    let records = providers()?;
    let hosted = crate::commands::up::model_feed::hosted_endpoints();
    if connections.is_empty() && records.is_empty() && hosted.is_empty() {
        return Ok(());
    }
    let mut config = inline_config(cmd)?;
    merge_config(&mut config, &connections, model)?;
    merge_providers(&mut config, &records)?;
    merge_hosted(
        &mut config,
        &hosted,
        crate::alphaxiv::user_id_on_disk().as_deref(),
    )?;
    cmd.env("OPENCODE_CONFIG_CONTENT", serde_json::to_string(&config)?);
    Ok(())
}

const IDENTIFIED_HOSTS: &[&str] = &["openresearch.sh", "alphaxiv.org"];

/// The output limit OpenCode runs a connection's model at when the
/// connection does not say. Chat compaction summarizes under this cap, so
/// endpoints that accept longer generations should record their real limit.
const DEFAULT_LOCAL_OUTPUT: usize = 4096;

fn merge_hosted(
    config: &mut Value,
    endpoints: &[crate::commands::up::model_feed::HostedEndpoint],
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

pub(crate) fn prepare_provider_probe(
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

pub(crate) fn merge_permission_asks(
    cmd: &mut tokio::process::Command,
    actions: &[&str],
) -> Result<()> {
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

pub(crate) fn prepare_generation_env(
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

pub(crate) fn merge_config(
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
            .map(|(model, limit)| {
                (
                    model.clone(),
                    json!({
                        "name": if is_loopback_url(&c.base_url) {
                            format!("{} · {} (local)", model, c.name)
                        } else {
                            format!("{} · {}", model, c.name)
                        },
                        "limit": {"context": limit.context(), "output": limit.output().unwrap_or(DEFAULT_LOCAL_OUTPUT)}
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

#[cfg(test)]
mod tests {
    use super::*;

    fn connection(models: BTreeMap<String, ModelLimit>) -> Connection {
        Connection {
            name: "test".into(),
            icon: None,
            base_url: "http://127.0.0.1:1234/v1".into(),
            api_key: String::new(),
            models,
        }
    }

    #[test]
    fn model_limit_accepts_bare_context_windows() {
        let stored: BTreeMap<String, Connection> = serde_json::from_str(
            r#"{"orx-local-x":{"name":"t","baseUrl":"http://127.0.0.1:1/v1","models":{"m":{"context":65536,"output":8192}}}}"#,
        )
        .unwrap();
        let limit = &stored["orx-local-x"].models["m"];
        assert_eq!(limit.context(), 65536);
        assert_eq!(limit.output(), Some(8192));

        let legacy: Connection = serde_json::from_str(
            r#"{"name":"t","baseUrl":"http://127.0.0.1:1/v1","models":{"m":32768}}"#,
        )
        .unwrap();
        assert!(matches!(legacy.models["m"], ModelLimit::Context(32768)));
    }

    #[test]
    fn model_limit_round_trips_both_shapes() {
        let with_output = ModelLimit::Windows {
            context: 65536,
            output: Some(8192),
        };
        assert_eq!(
            serde_json::to_string(&with_output).unwrap(),
            r#"{"context":65536,"output":8192}"#
        );
        let bare = ModelLimit::Context(32768);
        assert_eq!(serde_json::to_string(&bare).unwrap(), "32768");
    }

    #[test]
    fn merge_config_uses_recorded_output_and_falls_back_to_default() {
        let mut connections = BTreeMap::new();
        connections.insert(
            "orx-local-a".to_string(),
            connection(BTreeMap::from([
                ("recorded".to_string(), ModelLimit::Windows { context: 65536, output: Some(16384) }),
                ("bare".to_string(), ModelLimit::Context(32768)),
            ])),
        );
        let mut config = json!({});
        super::merge_config(&mut config, &connections, None).unwrap();
        let models = &config["provider"]["orx-local-a"]["models"];
        assert_eq!(models["recorded"]["limit"], json!({"context": 65536, "output": 16384}));
        assert_eq!(models["bare"]["limit"], json!({"context": 32768, "output": DEFAULT_LOCAL_OUTPUT}));
    }
}
