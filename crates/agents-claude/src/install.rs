use async_trait::async_trait;
use serde_json::Value;

use agents_shared::accounts::releases::{get_json, musl, unsupported, Format, Install, Release};
use system::error::{bail, Context, Result};

const CLAUDE_RELEASES: &str = "https://downloads.claude.ai/claude-code-releases";

pub(crate) struct Installer;

fn asset() -> Option<String> {
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        _ => return None,
    };
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        "linux" => "linux",
        "windows" => "win32",
        _ => return None,
    };
    let libc = if os == "linux" && musl() { "-musl" } else { "" };
    Some(format!("{os}-{arch}{libc}"))
}

#[async_trait]
impl Install for Installer {
    async fn latest(&self, client: &reqwest::Client) -> Result<Release> {
        let platform = asset().ok_or_else(|| unsupported(crate::COPY.key))?;
        let settings = crate::claude_home(agents_shared::native_store::NativeStore::Legacy)
            .join("settings.json");
        let stable = std::fs::read(settings)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .is_some_and(|settings| settings["autoUpdatesChannel"] == "stable");
        let channel = if stable { "stable" } else { "latest" };
        let text = client
            .get(format!("{CLAUDE_RELEASES}/{channel}"))
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .context("Could not look up the latest Claude Code release")?
            .text()
            .await
            .context("Could not read the latest Claude Code release")?;
        let version = semver::Version::parse(text.trim())
            .context("downloads.claude.ai returned something other than a version")?;
        let manifest = get_json(
            client,
            &format!("{CLAUDE_RELEASES}/{version}/manifest.json"),
        )
        .await?;
        let compressed = get_json(
            client,
            &format!("{CLAUDE_RELEASES}/{version}/manifest.zst.json"),
        )
        .await?;
        let entry = &compressed["platforms"][&platform];
        let (Some(executable_sha256), Some(file), Some(sha256)) = (
            manifest["platforms"][&platform]["checksum"].as_str(),
            entry["binary"].as_str(),
            entry["checksum"].as_str(),
        ) else {
            bail!("Claude Code {version} has no {platform} build.");
        };
        Ok(Release {
            url: format!("{CLAUDE_RELEASES}/{version}/{platform}/{file}"),
            version,
            sha256: sha256.to_ascii_lowercase(),
            format: Format::Zstd(executable_sha256.to_ascii_lowercase()),
        })
    }

    fn kept_current(&self) -> bool {
        true
    }

    fn updater_since(&self) -> Option<semver::Version> {
        Some(semver::Version::new(0, 0, 0))
    }
}
