use serde_json::Value;

use crate::models::names::{self, ModelName};
use agents_contract::AgentCaps;
use agents_contract::{Family, Harness, HarnessInfo, ModelInfo};
use system::error::Result;

#[derive(Debug)]
pub struct ModelSelectionError(String);

impl std::fmt::Display for ModelSelectionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ModelSelectionError {}

pub fn concrete_model(model: &str) -> bool {
    !model.trim().is_empty() && !matches!(model, "default" | "opusplan")
}

pub fn listed_model_id(models: &[ModelInfo], configured: &str) -> Option<String> {
    if models.iter().any(|model| model.id == configured) {
        return Some(configured.to_owned());
    }

    let mut matches = models.iter().filter(|model| {
        model.resolved_model.as_deref() == Some(configured)
            || model.display_name.as_deref() == Some(configured)
    });
    let model = matches.next()?;
    matches.next().is_none().then(|| model.id.clone())
}

pub fn resolve_models(
    caps: &AgentCaps,
    models: &mut Vec<ModelInfo>,
    configured: Option<&str>,
) -> Option<String> {
    models.retain(|model| concrete_model(&model.id));
    if let Some(configured) = configured.filter(|model| concrete_model(model)) {
        if let Some(id) = listed_model_id(models, configured) {
            return Some(id);
        }
        models.push(ModelInfo::new(configured));
        return Some(configured.to_owned());
    }
    let ranked: Vec<_> = models
        .iter()
        .map(|model| {
            let name = names::parse(
                caps,
                &model.id,
                model.display_name.as_deref(),
                model.resolved_model.as_deref(),
            );
            let words: Vec<&str> = name.family.split(' ').collect();
            let family = if words.contains(&"opus") {
                Family::Opus
            } else if words.contains(&"sol") && words.contains(&"gpt") {
                Family::Sol
            } else {
                Family::Other
            };
            let mut version = name.version.clone().unwrap_or_default();
            while version.last() == Some(&0) {
                version.pop();
            }
            (model, family, version, name)
        })
        .collect();
    let preferred = match caps.flagship {
        Some(family) => family,
        None => ranked.iter().map(|row| row.1).min()?,
    };
    let has_preferred = ranked.iter().any(|row| row.1 == preferred);
    ranked
        .into_iter()
        .filter(|row| !has_preferred || row.1 == preferred)
        .max_by(|a, b| {
            let plain = |name: &ModelName| (name.variant_rank, name.family != name.series);
            a.2.cmp(&b.2)
                .then_with(|| plain(&b.3).cmp(&plain(&a.3)))
                .then_with(|| b.3.label.len().cmp(&a.3.label.len()))
                .then_with(|| b.3.label.cmp(&a.3.label))
                .then_with(|| b.0.id.cmp(&a.0.id))
        })
        .map(|row| row.0.id.clone())
}

pub fn resolve_model(caps: &AgentCaps, info: &mut HarnessInfo, configured: Option<&str>) {
    info.default_model = resolve_models(caps, &mut info.models, configured)
        .filter(|_| info.agent_ready && !info.catalog_pending);
}

pub fn catalog_entry<'a>(
    payload: &'a Value,
    harness: &Harness,
    profile: Option<&str>,
) -> Option<&'a Value> {
    let id = harness.to_string();
    payload["harnesses"].as_array()?.iter().find(|entry| {
        entry["id"].as_str() == Some(&id) && entry["profile"]["id"].as_str() == profile
    })
}

pub fn catalog_default(
    payload: &Value,
    harness: &Harness,
    profile: Option<&str>,
) -> Option<String> {
    let entry = catalog_entry(payload, harness, profile)?;
    (entry["agentReady"] == true && entry["catalogPending"] != true)
        .then(|| {
            entry["defaultModel"]
                .as_str()
                .filter(|m| concrete_model(m))
                .map(str::to_owned)
        })
        .flatten()
}

pub fn selected_model(
    payload: &Value,
    harness: &Harness,
    profile: Option<&str>,
    model: Option<&str>,
) -> Result<Option<String>> {
    let entry = catalog_entry(payload, harness, profile)
        .ok_or_else(|| ModelSelectionError("Re-check this agent in Settings → Agents.".into()))?;
    let id = harness.to_string();
    let name = entry["name"].as_str().unwrap_or(&id);
    if entry["catalogPending"] == true {
        return Err(ModelSelectionError(format!("Wait for {name} to finish checking.")).into());
    }
    if entry["authState"] == "needsLogin" {
        return Err(ModelSelectionError(format!("Sign in to {name} first.")).into());
    }
    if entry["agentReady"] != true {
        let message = entry["agentNote"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| format!("Re-check {name} in Settings → Agents."));
        return Err(ModelSelectionError(message).into());
    }
    Ok(model
        .filter(|m| concrete_model(m))
        .map(str::to_owned)
        .or_else(|| catalog_default(payload, harness, profile)))
}
