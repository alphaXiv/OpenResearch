use system::error::{anyhow, Error};

use crate::contract::OneShotAuthError;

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
