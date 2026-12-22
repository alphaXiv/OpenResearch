use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use system::shell_env::synced_env_var;

pub const SERVER_URL: &str = "TRACKIO_SERVER_URL";
pub const SPACE_ID: &str = "TRACKIO_SPACE_ID";
pub const PROJECT: &str = "TRACKIO_PROJECT";
pub const WRITE_TOKEN: &str = "TRACKIO_WRITE_TOKEN";
pub const DIR: &str = "TRACKIO_DIR";

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(rename = "TrackioTarget")]
pub enum Target {
    Space(String),
    Server(String),
    Local,
}

pub fn target(env: &HashMap<String, String>) -> Target {
    if let Some(id) = env.get(SPACE_ID) {
        return Target::Space(id.clone());
    }
    match env.get(SERVER_URL).and_then(|url| base_url(url)) {
        Some(url) => Target::Server(url),
        None => Target::Local,
    }
}

pub fn base_url(raw: &str) -> Option<String> {
    let mut url = reqwest::Url::parse(raw.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return None;
    }
    url.set_query(None);
    url.set_fragment(None);
    url.set_username("").ok()?;
    url.set_password(None).ok()?;
    Some(url.as_str().trim_end_matches('/').to_string())
}

pub fn local_dir() -> Option<PathBuf> {
    let saved_or_env = |key: &str| {
        synced_env_var(key)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| system::paths::env_path(key))
    };
    if let Some(dir) = saved_or_env(DIR) {
        return Some(dir);
    }
    let hf_home = saved_or_env("HF_HOME").or_else(|| {
        saved_or_env("XDG_CACHE_HOME")
            .or_else(|| system::paths::home_dir().map(|home| home.join(".cache")))
            .map(|cache| cache.join("huggingface"))
    })?;
    Some(hf_home.join("trackio"))
}

pub fn local_run_env(env: &HashMap<String, String>) -> Option<(String, String)> {
    if !matches!(target(env), Target::Local) {
        return None;
    }
    Some((DIR.to_string(), local_dir()?.to_string_lossy().into_owned()))
}
