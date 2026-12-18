use async_trait::async_trait;

use agents_shared::accounts::releases::{
    archive, field, get_json, platform, text, version, Format, Install, Release,
};
use system::error::Result;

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

#[async_trait]
impl Install for Grok {
    async fn latest(&self, client: &reqwest::Client) -> Result<Release> {
        let base = "https://storage.googleapis.com/grok-build-public-artifacts/cli";
        let tag = text(client, &format!("{base}/stable")).await?;
        let target = named_platform("aarch64");
        Ok(Release {
            version: version(&tag)?,
            url: format!(
                "{base}/grok-{tag}-{target}{}",
                if cfg!(windows) { ".exe" } else { "" }
            ),
            sha256: String::new(),
            format: Format::Raw,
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
