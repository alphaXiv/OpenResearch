use std::time::Duration;

use agents::commands::model_feed::{annotate, HostedEndpoint, ModelFeed};
use serde_json::Value;

use account::public_feed::PublicFeed;
use system::error::{anyhow, Result};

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
        .filter(|_| agents::models::routes::hosted(model))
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
        async move { state.harnesses.recheck_local_models().await }
    });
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
