use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::Value;

use crate::process::native::local_models::{
    is_loopback_url, is_remote_url, read, save, Connect, Connection, Probe, WRITE_LOCK,
};
use agents_shared::accounts::profiles::validate_identity;
use system::error::{anyhow, Result};

#[derive(Debug)]
pub enum Unlisted {
    Unreachable { local: bool },
    NeedsKey,
    NoModels,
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
        system::net::remote_client().no_proxy()
    } else {
        system::net::remote_client()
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
        output_limits: BTreeMap::new(),
    });
    connection.api_key = req.probe.api_key;
    if let Some(limit) = req.output_limit {
        connection.output_limits.insert(req.model.clone(), limit);
    }
    let created = connection
        .models
        .insert(req.model.clone(), req.context_window)
        .is_none();
    save(&connections)?;
    Ok((format!("{id}/{}", req.model), created))
}
