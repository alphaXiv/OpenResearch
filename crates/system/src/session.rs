use crate::error::{anyhow, Result};

pub const CHAT_SESSION_ENV: &str = "ORX_CHAT_SESSION_ID";

pub const CHAT_HARNESS_ENV: &str = "ORX_CHAT_HARNESS";

pub const LOCAL_SESSION_ENV: &str = "ORX_LOCAL_SESSION";

pub const UP_PORT_ENV: &str = "ORX_UP_PORT";

pub const UP_VERSION_ENV: &str = "ORX_UP_VERSION";

pub const UP_AUTH_TOKEN_ENV: &str = "ORX_UP_AUTH_TOKEN";

pub fn launching_chat_session() -> Option<String> {
    std::env::var(CHAT_SESSION_ENV)
        .ok()
        .filter(|s| !s.is_empty())
}

pub fn launching_chat_harness() -> Option<String> {
    std::env::var(CHAT_HARNESS_ENV)
        .ok()
        .filter(|harness| !harness.is_empty())
}

pub fn in_local_session() -> bool {
    std::env::var(LOCAL_SESSION_ENV).is_ok_and(|v| !v.is_empty())
}

pub fn trusted_up_port() -> Result<Option<u16>> {
    if !in_local_session() {
        return Ok(None);
    }
    let raw = std::env::var(UP_PORT_ENV).map_err(|_| {
        anyhow!("This agent session lost its link to the orx up server; restart `orx up`.")
    })?;
    let port = raw
        .parse::<u16>()
        .ok()
        .filter(|port| *port != 0)
        .ok_or_else(|| {
            anyhow!("This agent session has an invalid orx up link; restart `orx up`.")
        })?;
    Ok(Some(port))
}
