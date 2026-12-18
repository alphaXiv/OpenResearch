use async_trait::async_trait;

use agents_shared::accounts::releases::{archive, platform, text, version, Install, Release};
use system::error::{anyhow, Result};

pub(crate) struct Installer;

#[async_trait]
impl Install for Installer {
    async fn latest(&self, client: &reqwest::Client) -> Result<Release> {
        let (os, arch) = platform();
        let script = text(
            client,
            if cfg!(windows) {
                "https://cursor.com/install?win32=true"
            } else {
                "https://cursor.com/install"
            },
        )
        .await?;
        let tag = script
            .split("https://downloads.cursor.com/lab/")
            .nth(1)
            .and_then(|s| s.split('/').next())
            .ok_or_else(|| anyhow!("Cursor installer has no release URL."))?;
        Ok(Release {
            version: version(tag)?,
            url: format!(
                "https://downloads.cursor.com/lab/{tag}/{}/{arch}/agent-cli-package.{}",
                if os == "win32" { "windows" } else { os },
                if cfg!(windows) { "zip" } else { "tar.gz" }
            ),
            sha256: String::new(),
            format: archive(),
        })
    }
}
