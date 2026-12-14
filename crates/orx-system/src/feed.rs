use std::path::PathBuf;
use std::time::Duration;

use serde::de::DeserializeOwned;

use crate::error::{anyhow, Result};

pub struct PublicFeed {
    pub path: &'static str,
    pub file: &'static str,
    pub what: &'static str,
    pub every: Duration,
    pub absent: Option<&'static str>,
}

impl PublicFeed {
    pub fn cache_path(&self) -> PathBuf {
        crate::config::cache_root().join(self.file)
    }

    pub fn read<T: DeserializeOwned + Default>(&self) -> Result<T> {
        let path = self.cache_path();
        let body = match std::fs::read_to_string(&path) {
            Ok(body) => body,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(T::default()),
            Err(error) => return Err(anyhow!("Could not read {}: {error}", path.display())),
        };
        serde_json::from_str(&body)
            .map_err(|error| anyhow!("{} is not {}: {error}", path.display(), self.what))
    }
}
