use std::collections::BTreeMap;
use std::time::Duration;

use axum::http::Method;
use serde::de::{DeserializeOwned, Deserializer};
use serde::{Deserialize, Serialize, Serializer};
use serde_json::Value;

use super::public_feed::PublicFeed;
use super::{command, ApiError};
use system::error::{anyhow, Result};

#[derive(Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub(super) struct ModelFeed {
    #[serde(deserialize_with = "known_items")]
    #[schemars(with = "Vec<FeaturedModel>")]
    featured: Vec<FeaturedModel>,
    #[serde(deserialize_with = "known_item")]
    #[schemars(schema_with = "system::schema::nullable::<ModelNudge>")]
    nudge: Option<ModelNudge>,
    #[serde(
        default,
        deserialize_with = "known_items",
        serialize_with = "release_days"
    )]
    #[schemars(with = "BTreeMap<String, String>")]
    releases: Vec<ModelRelease>,
    #[serde(default, deserialize_with = "known_items", skip_serializing)]
    #[schemars(skip)]
    endpoints: Vec<HostedEndpoint>,
}

#[derive(Debug, Deserialize)]
#[serde(try_from = "EndpointWire")]
pub(crate) struct HostedEndpoint {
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
            .starts_with(agents::model_routes::HOSTED_PROVIDER_PREFIX)
            && agents::local_models::is_provider_id(&wire.id);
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
    model: String,
    date: Day,
}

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

fn release_days<S: Serializer>(
    releases: &[ModelRelease],
    serializer: S,
) -> std::result::Result<S::Ok, S::Error> {
    let mut days = BTreeMap::<String, &Day>::new();
    for release in releases {
        let key = agents::model_routes::parse("opencode", &release.model, None, None).key;
        let day = days.entry(key).or_insert(&release.date);
        *day = (*day).min(&release.date);
    }
    days.serialize(serializer)
}

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
struct FeaturedModel {
    model: String,
}

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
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

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
enum NudgeKind {
    New,
    Trial,
}

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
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

fn cached() -> Option<ModelFeed> {
    FEED.read::<ModelFeed>().ok()
}

pub(crate) fn hosted_endpoints() -> Vec<HostedEndpoint> {
    if !free_models_offered() {
        return Vec::new();
    }
    cached().map(|feed| feed.endpoints).unwrap_or_default()
}

pub(crate) fn ensure_offered(model: &str) -> Result<()> {
    let Some((provider, id)) = model
        .split_once('/')
        .filter(|_| agents::model_routes::hosted(model))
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
        Some(hosted) if !free_models_offered() => Err(anyhow!(
            "{} is one of OpenResearch's free models, which are turned off. Turn on Free Models in Settings → Agents, or choose another model for this chat.",
            hosted.name
        )),
        Some(_) => Ok(()),
    }
}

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

fn unlisted_release(models: &[Value], release: &str) -> Option<(usize, Value)> {
    use agents::model_routes::{canonical, parse};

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

pub(super) fn spawn_refresh(state: super::AppState) {
    FEED.spawn_refresh::<ModelFeed, _, _>(move || {
        let state = state.clone();
        async move { super::recheck_opencode(&state).await }
    });
}

pub(super) struct GetModelFeed;

impl command::Command for GetModelFeed {
    const NAME: &'static str = "modelFeed";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/model-feed";
    type Path = ();
    type Input = ();
    type Output = ModelFeed;
    type Error = ApiError;
    type Cx = super::command::Cx;

    async fn handle(_: command::Cx, (): (), (): ()) -> std::result::Result<ModelFeed, ApiError> {
        Ok(FEED.read::<ModelFeed>()?)
    }
}

pub(crate) fn free_models_offered() -> bool {
    match store::Store::open().and_then(|store| store.ui_state()) {
        Ok(state) => state.opencode_free_models,
        Err(error) => {
            eprintln!("orx up: could not read whether free models are offered: {error:#}");
            true
        }
    }
}
