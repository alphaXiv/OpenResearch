pub use orx_agents::local_models::*;

use std::collections::BTreeMap;

use crate::error::{anyhow, Result};

use crate::local::agent_profiles::validate_identity;

use serde_json::{json, Value};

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
    crate::local::shell_env::prepare_env(cmd);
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
