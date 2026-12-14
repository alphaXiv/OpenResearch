use std::path::PathBuf;

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tokens {
    pub api_url: String,
    pub access_token: String,
    pub refresh_token: String,
    pub expires_at_ms: i64,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Access {
    pub api_url: String,
    pub access_token: String,
    pub expires_at_ms: i64,
}

impl From<Tokens> for Access {
    fn from(tokens: Tokens) -> Self {
        Self {
            api_url: tokens.api_url,
            access_token: tokens.access_token,
            expires_at_ms: tokens.expires_at_ms,
        }
    }
}

pub fn jwt_claim(token: &str, name: &str) -> Option<String> {
    let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(token.split('.').nth(1)?)
        .ok()?;
    let claims = serde_json::from_slice::<Value>(&payload).ok()?;
    claims.get(name)?.as_str().map(str::to_owned)
}

pub fn tokens_path() -> PathBuf {
    config::config_dir().join("alphaxiv.json")
}

pub fn forwarded_path() -> PathBuf {
    config::config_dir().join("alphaxiv-forwarded.json")
}

pub fn signed_in() -> bool {
    signed_in_checked().unwrap_or(false)
}

pub fn signed_in_checked() -> std::io::Result<bool> {
    Ok(tokens_path().try_exists()? || forwarded_path().try_exists()?)
}

pub fn load() -> Option<Tokens> {
    serde_json::from_str(&std::fs::read_to_string(tokens_path()).ok()?).ok()
}

pub fn user_id_on_disk() -> Option<String> {
    let token = match load() {
        Some(tokens) => tokens.access_token,
        None => {
            let body = std::fs::read(forwarded_path()).ok()?;
            serde_json::from_slice::<Access>(&body).ok()?.access_token
        }
    };
    jwt_claim(&token, "sub")
}
