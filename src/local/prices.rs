use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use serde::Deserialize;
use serde_json::Value;

use crate::error::{anyhow, Result};
use crate::store::{Cost, TokenUsage};

const URL: &str = "https://models.dev/api.json";
const MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

pub(crate) fn path() -> PathBuf {
    crate::local::git::cache_root().join("models.dev.json")
}

#[derive(Deserialize)]
struct Provider {
    #[serde(default)]
    models: HashMap<String, Model>,
}

#[derive(Deserialize)]
struct Model {
    #[serde(default)]
    cost: Value,
    #[serde(default)]
    canonical_model_id: Value,
}

pub(crate) struct PriceList {
    providers: HashMap<String, Provider>,
    makers: HashMap<String, HashSet<String>>,
}

impl PriceList {
    pub(crate) fn parse(bytes: &[u8]) -> Result<Self> {
        let providers: HashMap<String, Provider> = serde_json::from_slice(bytes)?;
        let mut makers: HashMap<String, HashSet<String>> = HashMap::new();
        for model in providers
            .values()
            .flat_map(|provider| provider.models.values())
        {
            if let Some((maker, id)) = model
                .canonical_model_id
                .as_str()
                .and_then(|canonical| canonical.split_once('/'))
            {
                makers.entry(id.into()).or_default().insert(maker.into());
            }
        }
        Ok(Self { providers, makers })
    }

    fn rates(&self, harness: &str, model: &str, provider: Option<&str>) -> Option<&Value> {
        let entry = |provider: &str, model: &str| {
            let cost = &self.providers.get(provider)?.models.get(model)?.cost;
            cost.is_object().then_some(cost)
        };
        let provider = provider.filter(|p| !(harness == "claude-code" && *p == "firstParty"));
        if let Some(provider) = provider {
            return entry(provider, model);
        }
        if let Some((maker, id)) = model.split_once('/') {
            return entry(maker, id);
        }
        let own = match harness {
            "claude-code" => Some("anthropic"),
            "codex" => Some("openai"),
            "antigravity" => Some("google"),
            _ => None,
        };
        if let Some(cost) = own.and_then(|maker| entry(maker, model)) {
            return Some(cost);
        }
        let makers = self.makers.get(model)?;
        let mut makers = makers.iter();
        match (makers.next(), makers.next()) {
            (Some(maker), None) => entry(maker, model),
            _ => None,
        }
    }

    pub(crate) fn price(
        &self,
        harness: &str,
        model: &str,
        provider: Option<&str>,
        usage: &TokenUsage,
        one_request: bool,
    ) -> Option<Cost> {
        let base = self.rates(harness, model, provider)?;
        let input = usage.input_tokens?;
        let output = usage.output_tokens?;
        let cache_read = usage.cache_read_tokens.unwrap_or(0);
        let cache_write = usage.cache_write_tokens.unwrap_or(0);
        let plain = input.checked_sub(cache_read)?.checked_sub(cache_write)?;

        let tiers = base["tiers"].as_array().cloned().unwrap_or_else(|| {
            base.get("context_over_200k")
                .filter(|tier| tier.is_object())
                .map(|tier| {
                    let mut tier = tier.clone();
                    tier["tier"] = serde_json::json!({"type": "context", "size": 200_000});
                    vec![tier]
                })
                .unwrap_or_default()
        });
        let tier = tiers
            .iter()
            .filter(|tier| tier["tier"]["type"] == "context")
            .filter_map(|tier| Some((tier["tier"]["size"].as_u64()?, tier)))
            .filter(|(size, _)| one_request && input > *size)
            .max_by_key(|(size, _)| *size)
            .map(|(_, tier)| tier);
        let rate = |key: &str| {
            tier.and_then(|tier| tier[key].as_f64())
                .or_else(|| base[key].as_f64())
                .filter(|rate| rate.is_finite() && *rate >= 0.0)
        };
        let input_rate = rate("input")?;
        let micros = plain as f64 * input_rate
            + output as f64 * rate("output")?
            + cache_read as f64 * rate("cache_read").unwrap_or(input_rate)
            + cache_write as f64 * rate("cache_write").unwrap_or(input_rate);
        Some(Cost {
            micros: micros.round() as u64,
            currency: "USD".into(),
        })
    }
}

pub(crate) fn current() -> Option<Arc<PriceList>> {
    static LOADED: Mutex<Option<(SystemTime, Arc<PriceList>)>> = Mutex::new(None);
    let path = path();
    let modified = std::fs::metadata(&path).and_then(|meta| meta.modified());
    let modified = match modified {
        Ok(modified) => modified,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => {
            eprintln!("orx: could not read {}: {error}", path.display());
            return None;
        }
    };
    let mut loaded = LOADED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((at, list)) = &*loaded {
        if *at == modified {
            return Some(list.clone());
        }
    }
    match std::fs::read(&path)
        .map_err(Into::into)
        .and_then(|bytes| PriceList::parse(&bytes))
    {
        Ok(list) => {
            let list = Arc::new(list);
            *loaded = Some((modified, list.clone()));
            Some(list)
        }
        Err(error) => {
            eprintln!(
                "orx: could not read model prices in {}: {error:#}",
                path.display()
            );
            loaded.as_ref().map(|(_, list)| list.clone())
        }
    }
}

async fn fetch(http: &reqwest::Client, url: &str, path: &Path) -> Result<()> {
    let response = http.get(url).send().await?;
    let status = response.status();
    if !status.is_success() {
        return Err(anyhow!("{url} answered {status}"));
    }
    let bytes = response.bytes().await?;
    PriceList::parse(&bytes).map_err(|error| anyhow!("{url} sent an unreadable list: {error}"))?;
    let parent = path
        .parent()
        .ok_or_else(|| anyhow!("{} has no parent directory", path.display()))?;
    std::fs::create_dir_all(parent)?;
    crate::local::git::atomic_write_with_mode(path, &bytes, None)
}

fn stale(path: &Path) -> bool {
    std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|modified| modified.elapsed().ok())
        .is_none_or(|age| age >= MAX_AGE)
}

const OFF: &str = "ORX_NO_MODEL_PRICES";

pub async fn keep_fresh() {
    if std::env::var_os(OFF).is_some() {
        return;
    }
    let http = match crate::net::remote_client()
        .timeout(Duration::from_secs(60))
        .build()
    {
        Ok(http) => http,
        Err(error) => {
            eprintln!("orx up: could not build the model price client: {error}");
            return;
        }
    };
    let path = path();
    loop {
        if stale(&path) {
            if let Err(error) = fetch(&http, URL, &path).await {
                eprintln!("orx up: could not refresh model prices from {URL}: {error:#}");
            }
        }
        tokio::time::sleep(Duration::from_secs(60 * 60)).await;
    }
}
