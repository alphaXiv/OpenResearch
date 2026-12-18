use async_trait::async_trait;
use serde_json::Value;

use agents_shared::accounts::releases::{get_json, unsupported, Format, Install, Release};
use system::error::{anyhow, bail, Context, Result};

const CODEX_CHANNEL: &str = "https://releases.openai.com/codex/channels/latest";

pub(crate) struct Installer;

fn asset() -> Option<String> {
    if !matches!(std::env::consts::ARCH, "x86_64" | "aarch64") {
        return None;
    }
    let system = match std::env::consts::OS {
        "macos" => "apple-darwin",
        "linux" => "unknown-linux-musl",
        "windows" => "pc-windows-msvc",
        _ => return None,
    };
    Some(format!(
        "codex-package-{}-{system}.tar.gz",
        std::env::consts::ARCH
    ))
}

fn published_asset(release: &Value, name: &str, version: semver::Version) -> Result<Release> {
    let asset = release["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|asset| asset["name"] == name)
        .ok_or_else(|| anyhow!("Release {version} has no {name}."))?;
    let (Some(url), Some(sha256)) = (
        asset["browser_download_url"].as_str(),
        asset["digest"]
            .as_str()
            .and_then(|digest| digest.strip_prefix("sha256:")),
    ) else {
        bail!("Release {version} lists no download or SHA-256 for {name}.");
    };
    Ok(Release {
        version,
        url: url.to_string(),
        sha256: sha256.to_ascii_lowercase(),
        format: Format::TarGz,
    })
}

#[async_trait]
impl Install for Installer {
    async fn latest(&self, client: &reqwest::Client) -> Result<Release> {
        let asset = asset().ok_or_else(|| unsupported(crate::COPY.key))?;
        let release = get_json(client, CODEX_CHANNEL).await?;
        let tag = release["tag_name"].as_str().unwrap_or_default();
        let version = semver::Version::parse(tag.trim_start_matches("rust-v"))
            .with_context(|| format!("Codex's latest release has an unexpected tag {tag:?}"))?;
        published_asset(&release, &asset, version)
    }

    fn kept_current(&self) -> bool {
        true
    }

    fn updater_since(&self) -> Option<semver::Version> {
        Some(semver::Version::new(0, 126, 0))
    }
}
