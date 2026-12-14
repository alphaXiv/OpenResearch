use std::collections::BTreeMap;
use std::time::Duration;

use serde::de::{DeserializeOwned, Deserializer};
use serde::{Deserialize, Serialize, Serializer};
use serde_json::Value;

use crate::error::{anyhow, Result};
use orx_system::feed::PublicFeed;

#[derive(Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ModelFeed {
    #[serde(deserialize_with = "known_items")]
    featured: Vec<FeaturedModel>,
    #[serde(deserialize_with = "known_item")]
    pub(crate) nudge: Option<ModelNudge>,
    #[serde(
        default,
        deserialize_with = "known_items",
        serialize_with = "release_days"
    )]
    #[schemars(with = "BTreeMap<String, Day>")]
    pub releases: Vec<ModelRelease>,
    #[serde(default, deserialize_with = "known_items", skip_serializing)]
    #[schemars(skip)]
    pub endpoints: Vec<HostedEndpoint>,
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
    pub id: String,
    #[serde(rename = "baseURL")]
    pub base_url: String,
    pub auth: EndpointAuth,
    pub models: Vec<HostedModel>,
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
        let id_ok = wire
            .id
            .starts_with(crate::model_routes::HOSTED_PROVIDER_PREFIX)
            && crate::local_models::is_provider_id(&wire.id);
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
    pub icon: Option<ModelIcon>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ModelIcon {
    #[serde(rename = "type")]
    pub(crate) kind: IconType,
    pub data: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) enum IconType {
    #[serde(rename = "image/png")]
    Png,
    #[serde(rename = "image/webp")]
    Webp,
}

#[derive(Debug, Deserialize)]
pub struct ModelRelease {
    pub model: String,
    pub date: Day,
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(try_from = "String")]
pub struct Day(String);

impl TryFrom<String> for Day {
    type Error = String;

    fn try_from(day: String) -> std::result::Result<Self, String> {
        let dated = day.len() == 10
            && day.bytes().enumerate().all(|(index, byte)| match index {
                4 | 7 => byte == b'-',
                _ => byte.is_ascii_digit(),
            });
        if dated {
            Ok(Self(day))
        } else {
            Err(format!("{day:?} is not a YYYY-MM-DD day"))
        }
    }
}

fn release_days<S: Serializer>(
    releases: &[ModelRelease],
    serializer: S,
) -> std::result::Result<S::Ok, S::Error> {
    let mut days = BTreeMap::<String, &Day>::new();
    for release in releases {
        let key = crate::model_routes::parse("opencode", &release.model, None, None).key;
        let day = days.entry(key).or_insert(&release.date);
        *day = (*day).min(&release.date);
    }
    days.serialize(serializer)
}

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
struct FeaturedModel {
    pub model: String,
}

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub(crate) struct ModelNudge {
    pub id: String,
    pub model: String,
    pub kind: NudgeKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    pub colors: NudgeColors,
}

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum NudgeKind {
    New,
    Trial,
}

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub(crate) struct NudgeColors {
    pub from: String,
    pub to: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

fn known_items<'de, D: Deserializer<'de>, T: DeserializeOwned>(
    items: D,
) -> std::result::Result<Vec<T>, D::Error> {
    Ok(Vec::<Value>::deserialize(items)?
        .into_iter()
        .filter_map(|item| serde_json::from_value(item).ok())
        .collect())
}

pub fn known_item<'de, D: Deserializer<'de>, T: DeserializeOwned>(
    item: D,
) -> std::result::Result<Option<T>, D::Error> {
    Ok(Option::<Value>::deserialize(item)?.and_then(|item| serde_json::from_value(item).ok()))
}

pub fn cached() -> Option<ModelFeed> {
    FEED.read::<ModelFeed>().ok()
}

pub(crate) fn hosted_endpoints() -> Vec<HostedEndpoint> {
    if !crate::harness::opencode::free_models_offered() {
        return Vec::new();
    }
    cached().map(|feed| feed.endpoints).unwrap_or_default()
}

pub(crate) fn ensure_offered(model: &str) -> Result<()> {
    let Some((provider, id)) = model
        .split_once('/')
        .filter(|_| crate::model_routes::hosted(model))
    else {
        return Ok(());
    };
    let feed = FEED.read::<ModelFeed>()?;
    let listed = feed
        .endpoints
        .iter()
        .filter(|endpoint| endpoint.id == provider)
        .flat_map(|endpoint| &endpoint.models)
        .find(|hosted| hosted.id == id);
    match listed {
        None => Err(anyhow!(
            "{model} is no longer one of OpenResearch's free models. Choose another model for this chat."
        )),
        Some(hosted) if !crate::harness::opencode::free_models_offered() => Err(anyhow!(
            "{} is one of OpenResearch's free models, which are turned off. Turn on Free Models in Settings → Agents, or choose another model for this chat.",
            hosted.name
        )),
        Some(_) => Ok(()),
    }
}

pub static FEED: PublicFeed = PublicFeed {
    path: "/models/feed",
    file: "model-feed.json",
    what: "a model feed",
    every: Duration::from_secs(6 * 60 * 60),
    absent: None,
};

pub fn annotate_models(payload: &mut Value) {
    if let Some(feed) = cached() {
        annotate(payload, &feed);
    }
}

fn annotate(payload: &mut Value, feed: &ModelFeed) {
    let harnesses = payload["harnesses"].as_array_mut().into_iter().flatten();
    for harness in harnesses {
        let claude = harness["id"] == "claude-code";
        let Some(models) = harness["models"].as_array_mut() else {
            continue;
        };
        if claude {
            for release in &feed.releases {
                if let Some((sibling, model)) = unlisted_release(models, &release.model) {
                    models.insert(sibling, model);
                }
            }
        }
        for model in models.iter_mut() {
            if let Some(icon) =
                hosted_icon(&feed.endpoints, model["id"].as_str().unwrap_or_default())
            {
                model["icon"] = serde_json::to_value(icon).unwrap_or_default();
            }
        }
    }
}

fn hosted_icon<'a>(endpoints: &'a [HostedEndpoint], id: &str) -> Option<&'a ModelIcon> {
    let (provider, model) = id.split_once('/')?;
    endpoints
        .iter()
        .filter(|endpoint| endpoint.id == provider)
        .flat_map(|endpoint| &endpoint.models)
        .find(|hosted| hosted.id == model)?
        .icon
        .as_ref()
}

fn unlisted_release(models: &[Value], release: &str) -> Option<(usize, Value)> {
    use crate::model_routes::{canonical, parse};

    let id = release.strip_prefix("anthropic/")?;
    let released = parse("claude-code", id, None, Some(id));
    let listed = |model: &Value| {
        parse(
            "claude-code",
            model["id"].as_str().unwrap_or_default(),
            model["displayName"].as_str(),
            model["resolvedModel"].as_str(),
        )
    };
    if models.iter().any(|model| listed(model).key == released.key) {
        return None;
    }
    released.version.as_ref()?;
    let (sibling, _) = models
        .iter()
        .enumerate()
        .map(|(index, model)| (index, listed(model)))
        .filter(|(_, name)| {
            name.series == released.series
                && name.version.is_some()
                && name.version < released.version
        })
        .max_by(|(_, a), (_, b)| a.version.cmp(&b.version))?;

    let name = canonical(id)
        .split('-')
        .map(|word| {
            let mut letters = word.chars();
            letters.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(letters).collect()
            })
        })
        .collect::<Vec<_>>()
        .join(" ");
    let mut model = serde_json::json!({ "id": id, "displayName": name, "resolvedModel": id });
    if let Some(levels) = models[sibling].get("reasoningLevels") {
        model["reasoningLevels"] = levels.clone();
    }
    Some((sibling, model))
}
