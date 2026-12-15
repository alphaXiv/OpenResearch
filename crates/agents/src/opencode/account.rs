use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use serde_json::{json, Value};

use super::config::{
    found_providers, local_providers, opencode_providers, provider_enabled, snapshot_config,
};
use super::OpenCode;
use crate::api::DetectInput;
use crate::detect::{BinProbe, HarnessAuthState, HarnessInfo, ModelInfo};
use crate::native_store::{self, NativeStore};
use crate::opencode::host::find_opencode;
use crate::opencode::host::{post, AgentEndpoint};
use crate::Harness;
use system::error::{anyhow, Result};

fn reconnect_command(path: &Path) -> String {
    let path = path.to_string_lossy();
    #[cfg(windows)]
    {
        format!(
            "$env:OPENCODE_DB='{}'; opencode auth login",
            path.replace('\'', "''")
        )
    }
    #[cfg(not(windows))]
    {
        format!(
            "OPENCODE_DB='{}' opencode auth login",
            path.replace('\'', "'\"'\"'")
        )
    }
}

fn selectable_model(model: &Value, connected: &HashSet<&str>) -> bool {
    if model["enabled"] != true {
        return false;
    }
    model["providerID"] != "opencode" || connected.contains("opencode") || free_model(model)
}

fn free_model(model: &Value) -> bool {
    model["providerID"] == "opencode"
        && model["cost"].as_array().is_some_and(|tiers| {
            !tiers.is_empty()
                && tiers.iter().all(|cost| {
                    cost["input"].as_f64() == Some(0.0) && cost["output"].as_f64() == Some(0.0)
                })
        })
}

fn image_input(model: &Value) -> Option<bool> {
    let input = model["capabilities"]["input"].as_array()?;
    (!input.is_empty()).then(|| input.iter().any(|modality| modality == "image"))
}

pub(super) async fn detect(
    binary: crate::opencode::host::ResolvedBinary,
    mut info: HarnessInfo,
    offer_free_models: fn() -> bool,
) -> HarnessInfo {
    let (config, unresolved) = snapshot_config();
    let refreshed = crate::local_models::refresh_alias_models(&binary).await;
    let records = crate::local_models::providers().unwrap_or_default();
    let catalog = tokio::spawn(async move {
        let db = native_store::prepare_opencode(NativeStore::Isolated)?;
        let _lease = crate::opencode::host::prepare_database(&binary, &db).await?;
        let mut cmd = system::process::tokio_command(&binary.path);
        crate::local_models::prepare_env(&mut cmd, None)?;
        cmd.env("OPENCODE_DB", _lease.path())
            .env("OPENCODE_CONFIG_PROJECT_DISABLE", "1")
            .current_dir(
                db.parent()
                    .ok_or_else(|| anyhow!("OpenCode database has no parent"))?,
            );
        let (mut child, endpoint) = crate::opencode::host::start_server(&binary, cmd).await?;
        let steers = !endpoint.legacy_v2_api;
        let result = discover_models(&endpoint).await;
        let _ = child.kill().await;
        result.map(|catalog| (catalog, steers))
    })
    .await;
    match &catalog {
        Ok(Ok(((models, integrations, timed_out), steers))) => {
            info.supports_steering = *steers;
            let connected: HashSet<&str> = integrations["data"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|integration| {
                    integration["connections"]
                        .as_array()
                        .is_some_and(|items| !items.is_empty())
                })
                .filter_map(|integration| integration["id"].as_str())
                .collect();
            let free = offer_free_models();
            let local_configured: HashSet<&str> = local_providers(&config)
                .into_iter()
                .map(|(id, _)| id)
                .collect();
            let endpoints = crate::local_models::read().unwrap_or_default();
            let expects_models = unresolved
                || integrations["data"].as_array().is_none_or(Vec::is_empty)
                || !connected.is_empty()
                || crate::local_models::configures_remote()
                || !local_configured.is_empty()
                || free;
            if *timed_out && expects_models {
                info.models_failed = true;
                info.agent_note = Some("OpenCode model discovery timed out".into());
                if !unresolved {
                    info.disconnected_providers = integrations["data"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|integration| {
                            integration["connections"]
                                .as_array()
                                .is_some_and(Vec::is_empty)
                        })
                        .filter_map(|integration| integration["id"].as_str())
                        .filter(|id| {
                            !records.contains_key(*id)
                                && !endpoints.contains_key(*id)
                                && !local_configured.contains(id)
                        })
                        .map(str::to_owned)
                        .collect();
                }
            } else {
                info.models = models["data"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|model| selectable_model(model, &connected))
                    .filter(|model| free || !free_model(model))
                    .filter_map(|model| {
                        let provider = model["providerID"].as_str()?;
                        let id = model["id"].as_str()?;
                        let variants: Vec<_> = model["variants"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|v| v["id"].as_str())
                            .collect();
                        let label = crate::local_models::model_label(
                            provider,
                            model["name"].as_str().unwrap_or(id),
                            &records,
                        );
                        Some(
                            ModelInfo::new(format!("{provider}/{id}"))
                                .with_label(Some(&label), None)
                                .with_reasoning(&variants)
                                .with_image_input(image_input(model))
                                .with_free(free_model(model)),
                        )
                    })
                    .collect();
                info.configured_model = config["model"].as_str().and_then(|configured| {
                    info.models
                        .iter()
                        .any(|model| model.id == configured)
                        .then(|| configured.to_owned())
                });
                info.authenticated =
                    !connected.is_empty() || crate::local_models::configures_remote();
                info.agent_ready = !info.models.is_empty();
                info.auth_state = if info.authenticated || info.agent_ready {
                    HarnessAuthState::Ready
                } else {
                    HarnessAuthState::NeedsLogin
                };
                if !info.agent_ready {
                    if info.authenticated {
                        info.agent_note = Some("OpenCode V2 listed no enabled models. Check its model configuration and re-check OpenCode.".into());
                    } else {
                        info.agent_note = Some(format!(
                            "Connect a provider for OpenResearch's OpenCode V2 database: `{}`",
                            reconnect_command(&native_store::opencode_db(NativeStore::Isolated))
                        ));
                    }
                }
            }
        }
        Ok(Err(error)) => {
            info.models_failed = true;
            info.agent_note = Some(error.to_string());
        }
        Err(error) => {
            info.models_failed = true;
            info.agent_note = Some(format!("OpenCode discovery failed: {error}"));
        }
    }

    let integrations = match &catalog {
        Ok(Ok(((_, integrations, _), _))) => integrations,
        _ => &Value::Null,
    };
    let catalog = info
        .models
        .iter()
        .map(|model| super::config::model_provider(&model.id));
    info.found_providers = found_providers(catalog, integrations);
    if let Err(error) = refreshed {
        info.agent_note = Some(format!("Could not refresh provider models: {error}"));
    }
    info
}

async fn discover_models(endpoint: &AgentEndpoint) -> Result<(Value, Value, bool)> {
    discover_models_within(
        endpoint,
        Duration::from_secs(30),
        Duration::from_millis(200),
    )
    .await
}

async fn catalog_get(endpoint: &AgentEndpoint, path: &str) -> Result<Option<Value>> {
    let response = endpoint
        .client
        .get(format!("{}{path}", endpoint.base_url))
        .send()
        .await?;
    let status = response.status();
    let text = response.text().await?;
    let body = serde_json::from_str::<Value>(&text);
    if status == reqwest::StatusCode::SERVICE_UNAVAILABLE
        && body.as_ref().is_ok_and(|body| {
            body["_tag"] == "ServiceUnavailableError" && body["service"] == "plugin"
        })
    {
        return Ok(None);
    }
    if !status.is_success() {
        return Err(anyhow!(
            "OpenCode {path} returned {status}: {}",
            crate::one_line(&text, 300)
        ));
    }
    let body = body?;
    if !body["data"].is_array() {
        return Err(anyhow!("OpenCode {path} returned an invalid catalog"));
    }
    Ok(Some(body))
}

async fn discover_models_within(
    endpoint: &AgentEndpoint,
    timeout: Duration,
    retry: Duration,
) -> Result<(Value, Value, bool)> {
    let mut catalog = None;
    let mut plugins_pending = false;
    let deadline = tokio::time::Instant::now() + timeout;
    let result = tokio::time::timeout_at(deadline, async {
        if endpoint.legacy_v2_api {
            post(endpoint, "/api/plugin/await-activation", &json!({})).await?;
        }
        loop {
            if !endpoint.legacy_v2_api {
                let catalogs_pending = std::mem::replace(&mut plugins_pending, true);
                if !endpoint.plugins_active(deadline).await? {
                    tokio::time::sleep(retry).await;
                    continue;
                }
                plugins_pending = catalogs_pending;
            }
            let models = catalog_get(endpoint, "/api/model").await?;
            plugins_pending = models.is_none();
            if let Some(models) = models {
                let integrations = catalog_get(endpoint, "/api/integration").await?;
                plugins_pending = integrations.is_none();
                if let Some(integrations) = integrations {
                    let ready = models["data"]
                        .as_array()
                        .is_some_and(|models| !models.is_empty());
                    catalog = Some((models, integrations));
                    if endpoint.legacy_v2_api || ready {
                        return Ok::<_, anyhow::Error>(());
                    }
                }
            }
            // OpenCode 2.0.4 removed await-activation; cold catalogs can initially be empty.
            tokio::time::sleep(retry).await;
        }
    })
    .await;
    let timed_out = match result {
        Ok(inner) => {
            inner?;
            false
        }
        Err(_) => true,
    };
    let (models, integrations) = catalog.ok_or_else(|| {
        if plugins_pending {
            anyhow!(
                "OpenCode plugins did not finish activating within {} seconds. Re-check OpenCode.",
                timeout.as_secs()
            )
        } else {
            anyhow!("OpenCode model discovery timed out")
        }
    })?;
    Ok((models, integrations, timed_out))
}

impl OpenCode {
    pub(super) async fn detect_at(&self, input: &DetectInput) -> Option<HarnessInfo> {
        let snapshot = input.snapshot;
        let mut info = HarnessInfo::new(self.id(), self.name());
        let mut config = Value::Null;
        if let Ok(discovered) = find_opencode() {
            if snapshot {
                info.record_bin(&discovered, BinProbe::Unknown);
                config = snapshot_config().0;
            } else {
                match crate::detect::timed_probe(
                    "opencode",
                    "resolve",
                    crate::opencode::host::resolve_binary(),
                )
                .await
                {
                    Ok(binary) => {
                        info.record_bin(
                            &binary.path,
                            BinProbe::Answered(Some(binary.version.clone())),
                        );
                        return Some(detect(binary, info, input.offer_free_models).await);
                    }
                    Err(error)
                        if error
                            .downcast_ref::<crate::opencode::host::VersionCheckTimedOut>()
                            .is_some()
                            || error
                                .downcast_ref::<std::io::Error>()
                                .is_some_and(|e| !crate::detect::is_broken_spawn_io(e)) =>
                    {
                        info.record_bin(&discovered, BinProbe::Unknown);
                        info.agent_note = Some(error.to_string());
                        info.found_providers = found_providers([], &Value::Null);
                        return Some(info);
                    }
                    Err(error) => info.record_bin(&discovered, BinProbe::Broken(error.to_string())),
                }
            }
        }
        let providers: Vec<_> = opencode_providers()
            .into_iter()
            .filter(|id| provider_enabled(&config, id))
            .collect();
        if !providers.is_empty() {
            info.authenticated = true;
            info.auth_method = Some("oauth");
            info.account = Some(providers.join(", "));
        }
        const PROVIDER_KEYS: &[(&str, &str)] = &[
            ("anthropic", "ANTHROPIC_API_KEY"),
            ("openai", "OPENAI_API_KEY"),
            ("openrouter", "OPENROUTER_API_KEY"),
            ("google", "GEMINI_API_KEY"),
            ("google", "GOOGLE_API_KEY"),
            ("groq", "GROQ_API_KEY"),
            ("xai", "XAI_API_KEY"),
            ("deepseek", "DEEPSEEK_API_KEY"),
        ];
        if !info.authenticated
            && (crate::local_models::configures_remote()
                || PROVIDER_KEYS.iter().any(|(id, key)| {
                    provider_enabled(&config, id) && crate::detect::api_key(key).is_some()
                }))
        {
            info.authenticated = true;
            info.auth_method = Some("apiKey");
        }
        if !info.authenticated && !local_providers(&config).is_empty() {
            info.auth_method = Some("local");
        }
        if info.install_broken {
            info.agent_note = Some(info.broken_note("Reinstall it"));
        } else if !info.installed {
            info.agent_note = Some(
                "Install OpenCode, then configure a local model or sign in with `opencode auth login`."
                    .to_string(),
            );
        }
        if info.authenticated {
            info.auth_state = HarnessAuthState::Ready;
        }
        if let Err(error) = crate::local_models::read() {
            info.agent_note = Some(error.to_string());
        }
        info.found_providers = found_providers([], &Value::Null);
        Some(info)
    }
}
