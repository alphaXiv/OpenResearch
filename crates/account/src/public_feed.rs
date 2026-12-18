//! A document openresearch.sh publishes to every orx, which `orx up` fetches on a schedule and keeps
//! in the cache directory byte for byte, so an orx updated later reads the fields this one ignores.

use std::future::Future;
use std::path::PathBuf;
use std::time::Duration;

use serde::de::{DeserializeOwned, Deserializer};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use system::error::{anyhow, Context, Result};

const FIRST_RETRY: Duration = Duration::from_secs(60);

pub struct PublicFeed {
    pub path: &'static str,
    pub file: &'static str,
    pub what: &'static str,
    pub every: Duration,
    pub absent: Option<&'static str>,
}

impl PublicFeed {
    pub fn cache_path(&self) -> PathBuf {
        system::paths::cache_root().join(self.file)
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

    pub async fn refresh<T: DeserializeOwned>(&self) -> Result<()> {
        let api = crate::credentials::openresearch_api_url().await?;
        let body = match crate::openresearch::public_feed(&api, self.path).await? {
            Some(body) => body,
            None => self
                .absent
                .map(str::to_owned)
                .ok_or_else(|| anyhow!("Fetching {api}{} failed (404 Not Found)", self.path))?,
        };
        serde_json::from_str::<T>(&body)
            .with_context(|| format!("{api}{} did not answer with {}", self.path, self.what))?;

        let cache = system::paths::cache_root();
        std::fs::create_dir_all(&cache)
            .with_context(|| format!("Could not create {}", cache.display()))?;
        let path = self.cache_path();
        system::paths::atomic_write_with_mode(&path, body.as_bytes(), None)
            .with_context(|| format!("Could not write {}", path.display()))
    }

    pub fn spawn_refresh<T, F, Fut>(&'static self, mut changed: F)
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
                tokio::time::sleep(system::clock::paced(wait)).await;
            }
        });
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct Day(String);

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

pub fn known_item<'de, D: Deserializer<'de>, T: DeserializeOwned>(
    item: D,
) -> std::result::Result<Option<T>, D::Error> {
    Ok(Option::<Value>::deserialize(item)?.and_then(|item| serde_json::from_value(item).ok()))
}
