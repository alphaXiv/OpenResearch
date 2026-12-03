#[allow(unused_imports)]
pub use anyhow::{anyhow, bail, Context, Error, Result};

use crate::config::{load_credentials, Credentials};

pub async fn require_credentials() -> Credentials {
    match load_credentials().await {
        Ok(Some(creds)) => creds,
        _ => {
            eprintln!(
                "Not logged in. Run `{} login` first.",
                crate::invocation::orx()
            );
            std::process::exit(1);
        }
    }
}

pub fn fixed_regex(pattern: &str) -> Option<regex::Regex> {
    regex::Regex::new(pattern)
        .inspect_err(|error| eprintln!("orx: built-in pattern {pattern:?} is invalid: {error}"))
        .ok()
}
