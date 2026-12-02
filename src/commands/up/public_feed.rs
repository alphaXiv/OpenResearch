//! A document openresearch.sh publishes to every orx, which `orx up` fetches on a schedule and keeps
//! in the cache directory byte for byte, so an orx updated later reads the fields this one ignores.

use std::future::Future;
use std::path::PathBuf;
use std::time::Duration;

use serde::de::DeserializeOwned;

use crate::error::{anyhow, Context, Result};

const FIRST_RETRY: Duration = Duration::from_secs(60);

pub(super) struct PublicFeed {
    /// The API path it is served at.
    pub(super) path: &'static str,
    /// Its file in the cache directory.
    pub(super) file: &'static str,
    /// What it is, for errors: "a model feed".
    pub(super) what: &'static str,
    pub(super) every: Duration,
    /// Cached when the server has no such feed; None makes that a failed fetch.
    pub(super) absent: Option<&'static str>,
}

impl PublicFeed {
    pub(super) fn cache_path(&self) -> PathBuf {
        crate::local::git::cache_root().join(self.file)
    }

    /// The cached feed, or the empty one before the first fetch lands.
    pub(super) fn read<T: DeserializeOwned + Default>(&self) -> Result<T> {
        let path = self.cache_path();
        let body = match std::fs::read_to_string(&path) {
            Ok(body) => body,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(T::default()),
            Err(error) => return Err(anyhow!("Could not read {}: {error}", path.display())),
        };
        serde_json::from_str(&body)
            .map_err(|error| anyhow!("{} is not {}: {error}", path.display(), self.what))
    }

    /// Fetches the feed and caches it once it parses as `T`.
    pub(super) async fn refresh<T: DeserializeOwned>(&self) -> Result<()> {
        let api = crate::config::openresearch_api_url().await;
        let body = match crate::client::public_feed(&api, self.path).await? {
            Some(body) => body,
            None => self
                .absent
                .map(str::to_owned)
                .ok_or_else(|| anyhow!("Fetching {api}{} failed (404 Not Found)", self.path))?,
        };
        serde_json::from_str::<T>(&body)
            .with_context(|| format!("{api}{} did not answer with {}", self.path, self.what))?;

        let cache = crate::local::git::cache_root();
        std::fs::create_dir_all(&cache)
            .with_context(|| format!("Could not create {}", cache.display()))?;
        let path = self.cache_path();
        crate::local::git::atomic_write_with_mode(&path, body.as_bytes(), None)
            .with_context(|| format!("Could not write {}", path.display()))
    }

    /// Fetches the feed at start, then every `every`. A failed fetch keeps the cached feed and is
    /// retried sooner, backing off to the usual interval. `changed` runs when a fetch changes the cache.
    pub(super) fn spawn_refresh<T, F, Fut>(&'static self, mut changed: F)
    where
        T: DeserializeOwned,
        F: FnMut() -> Fut + Send + 'static,
        Fut: Future<Output = ()> + Send,
    {
        tokio::spawn(async move {
            let mut retry = FIRST_RETRY;
            loop {
                let before = std::fs::read(self.cache_path()).ok();
                let wait = match self.refresh::<T>().await {
                    Ok(()) => {
                        if std::fs::read(self.cache_path()).ok() != before {
                            changed().await;
                        }
                        retry = FIRST_RETRY;
                        self.every
                    }
                    Err(error) => {
                        eprintln!("orx up: could not refresh {}: {error:#}", self.what);
                        let wait = retry;
                        retry = (retry * 2).min(self.every);
                        wait
                    }
                };
                tokio::time::sleep(crate::config::paced(wait)).await;
            }
        });
    }
}
