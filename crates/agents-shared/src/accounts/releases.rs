use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;

use system::error::{anyhow, bail, Context, Result};

pub struct Release {
    pub version: semver::Version,
    pub url: String,
    pub sha256: String,
    pub format: Format,
}

#[derive(Clone)]
pub enum Format {
    Zstd(String),
    TarGz,
    Zip,
    Raw,
    Npm,
}

#[async_trait]
pub trait Install: Sync {
    async fn latest(&self, client: &reqwest::Client) -> Result<Release>;

    fn supported(&self, _os: &str) -> bool {
        true
    }

    fn unpacked(&self, _into: &Path, _bin: &Path) -> std::io::Result<()> {
        Ok(())
    }

    async fn version(&self, key: &str, bin: &Path) -> Result<String> {
        reported_version(key, bin).await
    }

    fn own_user_install(&self) -> bool {
        false
    }

    async fn user_install(&self) -> Option<(PathBuf, semver::Version)> {
        None
    }

    fn kept_current(&self) -> bool {
        false
    }

    fn automatic(&self) -> bool {
        false
    }

    fn updater_since(&self) -> Option<semver::Version> {
        None
    }

    fn claim(&self) -> Result<Option<tokio::sync::RwLockWriteGuard<'static, ()>>> {
        Ok(None)
    }

    async fn retire(&self) -> Result<()> {
        Ok(())
    }
}

pub fn unsupported(key: &str) -> system::error::Error {
    anyhow!(
        "There is no {key} release for {} on {}.",
        std::env::consts::ARCH,
        std::env::consts::OS
    )
}

pub async fn reported_version(key: &str, bin: &Path) -> Result<String> {
    let home = system::paths::TemporaryDirectory::new("orx-agent-verify")?;
    let mut command = system::process::tokio_command(bin);
    command
        .env("HOME", home.path())
        .env("USERPROFILE", home.path());
    for name in [
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
        "XDG_STATE_HOME",
    ] {
        command.env(name, home.path().join(name));
    }
    command
        .arg("--version")
        .env("NO_COLOR", "1")
        .stdin(std::process::Stdio::null());
    let output = crate::detect::detect_spawn_output_timed(command, Duration::from_secs(60))
        .await
        .ok_or_else(|| anyhow!("The downloaded {key} did not answer `--version`."))?
        .with_context(|| format!("Could not run the downloaded {key}"))?;
    if !output.status.success() {
        bail!("The downloaded {key} failed `--version`: {}", output.status);
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

pub async fn get_json(client: &reqwest::Client, url: &str) -> Result<Value> {
    client
        .get(url)
        .header("accept", "application/json")
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .with_context(|| format!("Could not reach {url}"))?
        .json()
        .await
        .with_context(|| format!("Could not read {url}"))
}

pub async fn text(client: &reqwest::Client, url: &str) -> Result<String> {
    Ok(client
        .get(url)
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?
        .trim()
        .to_string())
}

pub fn version(text: &str) -> Result<semver::Version> {
    let (numbers, suffix) = text
        .trim_start_matches('v')
        .split_once('-')
        .unwrap_or((text.trim_start_matches('v'), ""));
    let numbers = numbers
        .split('.')
        .map(|n| n.parse::<u64>().map(|n| n.to_string()))
        .collect::<std::result::Result<Vec<_>, _>>()?
        .join(".");
    Ok(semver::Version::parse(&format!(
        "{numbers}{}{suffix}",
        if suffix.is_empty() { "" } else { "-" }
    ))?)
}

pub fn field<'a>(value: &'a Value, name: &str) -> Result<&'a str> {
    value[name]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("Release manifest has no {name}."))
}

pub fn platform() -> (&'static str, &'static str) {
    (
        match std::env::consts::OS {
            "macos" => "darwin",
            "windows" => "win32",
            other => other,
        },
        match std::env::consts::ARCH {
            "aarch64" => "arm64",
            _ => "x64",
        },
    )
}

pub fn archive() -> Format {
    if cfg!(windows) {
        Format::Zip
    } else {
        Format::TarGz
    }
}

pub fn musl() -> bool {
    [
        "/etc/alpine-release",
        "/lib/libc.musl-x86_64.so.1",
        "/lib/libc.musl-aarch64.so.1",
    ]
    .iter()
    .any(|path| Path::new(path).exists())
}
