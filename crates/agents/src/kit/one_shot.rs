use std::time::Duration;

use system::error::{anyhow, Error};

#[derive(Debug, Clone, Copy)]
pub struct OneShot<'a> {
    pub profile: Option<&'a str>,
    pub system: &'a str,
    pub prompt: &'a str,
    pub quality: OneShotQuality,
    pub model: Option<&'a str>,
    pub timeout: Duration,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OneShotReply {
    pub text: String,
    pub usage: Option<OneShotUsage>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OneShotUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_usd: Option<f64>,
}

#[derive(Debug)]
pub struct OneShotAuthError;

impl std::fmt::Display for OneShotAuthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Sign-in was refused")
    }
}

impl std::error::Error for OneShotAuthError {}

pub(crate) fn one_shot_request_error(detail: &str) -> Error {
    let lower = detail.trim().to_ascii_lowercase();
    if lower.starts_with("not logged in")
        || lower.starts_with("invalid api key")
        || lower.starts_with("api error: 401")
        || lower.contains("unexpected status 401")
        || lower.contains("refresh token was already used")
    {
        OneShotAuthError.into()
    } else {
        anyhow!("{detail}")
    }
}

pub fn one_shot_exit_error(status: std::process::ExitStatus, outputs: &[&[u8]]) -> Error {
    outputs
        .iter()
        .map(|bytes| one_line(&String::from_utf8_lossy(bytes), 300))
        .find(|text| !text.is_empty())
        .map_or_else(|| anyhow!("{status}"), |text| anyhow!("{text}"))
}

pub fn one_line(text: &str, max_chars: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match flat.char_indices().nth(max_chars) {
        Some((end, _)) => format!("{}…", &flat[..end]),
        None => flat,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OneShotQuality {
    Cheap,
    Standard,
}
