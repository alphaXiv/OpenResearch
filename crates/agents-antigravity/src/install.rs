use std::path::Path;

use async_trait::async_trait;

use agents_shared::accounts::releases::{
    field, get_json, platform, version, Format, Install, Release,
};
use system::error::Result;

pub(crate) struct Installer;

#[async_trait]
impl Install for Installer {
    async fn latest(&self, client: &reqwest::Client) -> Result<Release> {
        let (os, arch) = platform();
        let target = format!(
            "{}_{}",
            if os == "win32" { "windows" } else { os },
            if arch == "x64" { "amd64" } else { arch }
        );
        let manifest = get_json(client, &format!("https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests/{target}.json")).await?;
        let url = field(&manifest, "url")?.to_string();
        let format = if url.contains(".tar.gz") {
            Format::TarGz
        } else if url.contains(".zip") {
            Format::Zip
        } else {
            Format::Raw
        };
        Ok(Release {
            version: version(field(&manifest, "version")?)?,
            url,
            sha256: format!("sha512:{}", field(&manifest, "sha512")?),
            format,
        })
    }

    fn unpacked(&self, into: &Path, bin: &Path) -> std::io::Result<()> {
        if into.join("antigravity").is_file() {
            std::fs::rename(into.join("antigravity"), bin)?;
        }
        Ok(())
    }
}
