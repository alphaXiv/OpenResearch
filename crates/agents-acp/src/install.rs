use async_trait::async_trait;

use crate::process::native::{user_executable_path, COPIES};
use agents_shared::accounts::installs::{installed, parse};
use agents_shared::accounts::releases::{
    archive, field, get_json, platform, reported_version, text, version, Format, Install, Release,
};
use system::error::{anyhow, Result};

pub(crate) struct Kimi;
pub(crate) struct Devin;
pub(crate) struct Omp;
pub(crate) struct Grok;
pub(crate) struct Fx;

fn named_platform(arm: &str) -> String {
    let (os, arch) = platform();
    format!(
        "{}-{}",
        match os {
            "darwin" => "macos",
            "win32" => "windows",
            other => other,
        },
        match arch {
            "x64" => "x86_64",
            "arm64" => arm,
            other => other,
        }
    )
}

#[async_trait]
impl Install for Kimi {
    async fn latest(&self, client: &reqwest::Client) -> Result<Release> {
        let base = "https://code.kimi.com/kimi-code";
        let tag = text(client, &format!("{base}/latest")).await?;
        let manifest = get_json(client, &format!("{base}/binaries/{tag}/manifest.json")).await?;
        let (os, arch) = platform();
        let entry = &manifest["platforms"][format!("{os}-{arch}")];
        Ok(Release {
            version: version(&tag)?,
            url: format!("{base}/binaries/{tag}/{}", field(entry, "filename")?),
            sha256: field(entry, "checksum")?.into(),
            format: Format::Raw,
        })
    }
}

#[async_trait]
impl Install for Devin {
    async fn latest(&self, client: &reqwest::Client) -> Result<Release> {
        let manifest =
            get_json(client, "https://static.devin.ai/cli/current/manifest.json").await?;
        let (os, arch) = platform();
        let target = format!(
            "{}-{}",
            if arch == "arm64" { "aarch64" } else { "x86_64" },
            match os {
                "darwin" => "apple-darwin",
                "win32" => "pc-windows",
                _ => "unknown-linux",
            }
        );
        let entry = &manifest["platforms"][target];
        Ok(Release {
            version: version(field(&manifest, "version")?)?,
            url: field(entry, "url")?.into(),
            sha256: field(entry, "sha256")?.into(),
            format: archive(),
        })
    }
}

#[async_trait]
impl Install for Omp {
    async fn latest(&self, client: &reqwest::Client) -> Result<Release> {
        let target = named_platform("arm64");
        let manifest = get_json(
            client,
            &format!("https://build.stencil.so/api/products/omp/latest/{target}?channel=stable"),
        )
        .await?;
        let entry = &manifest["file"];
        Ok(Release {
            version: version(field(&manifest["build"], "version")?)?,
            url: field(&manifest, "download")?.into(),
            sha256: field(entry, "sha256")?.into(),
            format: Format::Raw,
        })
    }
}

async fn installed_major(key: &str) -> Option<u64> {
    let copy = COPIES.iter().find(|copy| copy.key == key)?;
    if let Some((_, version)) = installed(copy) {
        return Some(version.major);
    }
    let bin = user_executable_path(key)?;
    Some(parse(&reported_version(key, &bin).await.ok()?)?.major)
}

#[async_trait]
impl Install for Grok {
    async fn latest(&self, client: &reqwest::Client) -> Result<Release> {
        let base = "https://storage.googleapis.com/grok-build-public-artifacts/cli";
        let target = format!(
            "{}{}",
            named_platform("aarch64"),
            std::env::consts::EXE_SUFFIX
        );
        if installed_major("grok").await == Some(1) {
            let tag = text(client, &format!("{base}/stable")).await?;
            return Ok(Release {
                version: version(&tag)?,
                url: format!("{base}/grok-{tag}-{target}"),
                sha256: String::new(),
                format: Format::Raw,
            });
        }
        let base = format!("{base}/unified");
        let tag = text(client, &format!("{base}/latest")).await?;
        let url = format!("{base}/agent-host-{tag}-{target}");
        let checksum = text(client, &format!("{url}.sha256")).await?;
        let sha256 = checksum
            .split_whitespace()
            .next()
            .ok_or_else(|| anyhow!("Grok Build {tag} has no published SHA-256."))?;
        Ok(Release {
            version: version(&tag)?,
            url: format!("{url}.zst"),
            sha256: String::new(),
            format: Format::Zstd(sha256.into()),
        })
    }
}

#[async_trait]
impl Install for Fx {
    async fn latest(&self, client: &reqwest::Client) -> Result<Release> {
        let tag = text(client, "https://releases.fx.sh/latest.txt").await?;
        let target = named_platform("aarch64");
        Ok(Release {
            version: version(&tag)?,
            url: format!("https://releases.fx.sh/{tag}/fx-{target}.tar.gz"),
            sha256: String::new(),
            format: Format::TarGz,
        })
    }

    fn supported(&self, os: &str) -> bool {
        os != "windows"
    }
}
