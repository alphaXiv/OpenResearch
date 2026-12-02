//! The model feed openresearch.sh publishes: the models the picker lists as Free first, the nudge
//! it shows people with free models on, the models released lately, and the free endpoints OpenCode
//! runs as providers. `orx up` keeps the feed in the cache directory as served, and the dashboard
//! reads it from `/api/model-feed`.

use std::collections::BTreeMap;
use std::time::Duration;

use axum::Json;
use serde::de::{DeserializeOwned, Deserializer};
use serde::{Deserialize, Serialize, Serializer};
use serde_json::Value;

use super::public_feed::PublicFeed;
use super::ApiError;
use crate::error::{anyhow, Result};

/// What orx reads of the feed. Its fields only grow, so unknown ones are ignored, and an item
/// holding a value this orx doesn't know is dropped, never the whole feed.
#[derive(Debug, Default, Serialize, Deserialize)]
pub(super) struct ModelFeed {
    #[serde(deserialize_with = "known_items")]
    featured: Vec<FeaturedModel>,
    #[serde(deserialize_with = "known_item")]
    nudge: Option<ModelNudge>,
    /// Served as each release's line key and day, which the picker marks New by.
    #[serde(
        default,
        deserialize_with = "known_items",
        serialize_with = "release_days"
    )]
    releases: Vec<ModelRelease>,
    /// Read where OpenCode starts, and by the picker as models of their own.
    #[serde(default, deserialize_with = "known_items", skip_serializing)]
    endpoints: Vec<HostedEndpoint>,
}

/// An OpenAI-compatible endpoint whose models are free to everyone with free models on.
#[derive(Debug, Deserialize)]
#[serde(try_from = "EndpointWire")]
pub(crate) struct HostedEndpoint {
    /// OpenCode's provider id for it, which outlives a change to its address.
    pub(crate) id: String,
    pub(crate) base_url: reqwest::Url,
    pub(crate) key: String,
    pub(crate) models: Vec<HostedModel>,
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
        let id_ok = wire
            .id
            .starts_with(crate::local::model_routes::HOSTED_PROVIDER_PREFIX)
            && crate::local::local_models::is_provider_id(&wire.id);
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
pub(crate) struct HostedModel {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) context: u64,
    pub(crate) output: u64,
    #[serde(default, deserialize_with = "known_item")]
    icon: Option<ModelIcon>,
}

/// An image that replaces the mark the picker matches from the model's name.
#[derive(Debug, Serialize, Deserialize)]
struct ModelIcon {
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

#[derive(Debug, Deserialize)]
struct ModelRelease {
    /// models.dev's canonical `provider/id`.
    model: String,
    date: Day,
}

/// A calendar day, `YYYY-MM-DD`, so days order as strings.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub(super) struct Day(String);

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

/// Releases keyed the way the picker groups models, each with the earliest day any names it.
fn release_days<S: Serializer>(
    releases: &[ModelRelease],
    serializer: S,
) -> std::result::Result<S::Ok, S::Error> {
    let mut days = BTreeMap::<String, &Day>::new();
    for release in releases {
        let key = crate::local::model_routes::parse("opencode", &release.model, None, None).key;
        let day = days.entry(key).or_insert(&release.date);
        *day = (*day).min(&release.date);
    }
    days.serialize(serializer)
}

#[derive(Debug, Serialize, Deserialize)]
struct FeaturedModel {
    model: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct ModelNudge {
    id: String,
    model: String,
    kind: NudgeKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    until: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    message: Option<String>,
    colors: NudgeColors,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum NudgeKind {
    New,
    Trial,
}

#[derive(Debug, Serialize, Deserialize)]
struct NudgeColors {
    from: String,
    to: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    icon: Option<String>,
}

fn known_items<'de, D: Deserializer<'de>, T: DeserializeOwned>(
    items: D,
) -> std::result::Result<Vec<T>, D::Error> {
    Ok(Vec::<Value>::deserialize(items)?
        .into_iter()
        .filter_map(|item| serde_json::from_value(item).ok())
        .collect())
}

pub(super) fn known_item<'de, D: Deserializer<'de>, T: DeserializeOwned>(
    item: D,
) -> std::result::Result<Option<T>, D::Error> {
    Ok(Option::<Value>::deserialize(item)?.and_then(|item| serde_json::from_value(item).ok()))
}

/// The cached feed where losing it costs nothing: the next fetch rewrites an unreadable cache.
fn cached() -> Option<ModelFeed> {
    FEED.read::<ModelFeed>().ok()
}

/// The endpoints OpenCode is given as providers: none while free models are off.
pub(crate) fn hosted_endpoints() -> Vec<HostedEndpoint> {
    if !crate::local::harness::opencode::free_models_offered() {
        return Vec::new();
    }
    cached().map(|feed| feed.endpoints).unwrap_or_default()
}

/// Fails a turn on a hosted model OpenCode isn't given now, saying why: OpenCode itself would only go idle.
pub(crate) fn ensure_offered(model: &str) -> Result<()> {
    let Some((provider, id)) = model
        .split_once('/')
        .filter(|_| crate::local::model_routes::hosted(model))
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
        Some(hosted) if !crate::local::harness::opencode::free_models_offered() => Err(anyhow!(
            "{} is one of OpenResearch's free models, which are turned off. Turn on Free Models in Settings → Agents, or choose another model for this chat.",
            hosted.name
        )),
        Some(_) => Ok(()),
    }
}

/// Adds to the agents' models what the feed knows of them. Claude Code gets each Anthropic release it runs
/// but doesn't list yet, beside the version it does: it lists the models its build knew of and runs any id,
/// so a release reaches the picker, and sub-agents, before an update lists it. A hosted model gets its icon.
pub(super) fn annotate_models(payload: &mut Value) {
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

/// Where `release` goes among Claude Code's `models`, and the model it adds: none when it's listed, isn't
/// Anthropic's, or has no older version listed to stand beside.
fn unlisted_release(models: &[Value], release: &str) -> Option<(usize, Value)> {
    use crate::local::model_routes::{canonical, parse};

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

pub(super) static FEED: PublicFeed = PublicFeed {
    path: "/models/feed",
    file: "model-feed.json",
    what: "a model feed",
    every: Duration::from_secs(6 * 60 * 60),
    absent: None,
};

/// Keeps the feed current. A new feed re-reads the agents' models, since the releases it dates can add
/// one to Claude Code's, and re-detects OpenCode, whose providers include its endpoints.
pub(super) fn spawn_refresh(state: super::AppState) {
    FEED.spawn_refresh::<ModelFeed, _, _>(move || {
        let state = state.clone();
        async move { super::recheck_opencode(&state).await }
    });
}

/// The cached feed, or the empty one before the first fetch lands.
pub(super) async fn model_feed() -> std::result::Result<Json<ModelFeed>, ApiError> {
    Ok(Json(FEED.read::<ModelFeed>()?))
}
