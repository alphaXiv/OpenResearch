use std::path::{Path, PathBuf};

use async_trait::async_trait;

use agents_shared::accounts::installs::parse;
use agents_shared::accounts::releases::{get_json, musl, unsupported, Format, Install, Release};
use system::error::{anyhow, bail, Context, Result};

const NPM_REGISTRY: &str = "https://registry.npmjs.org";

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
        "windows" => "windows",
        _ => return None,
    };
    let baseline = if arch == "x64" && !avx2() {
        "-baseline"
    } else {
        ""
    };
    let libc = if os == "linux" && musl() { "-musl" } else { "" };
    Some(format!("{os}-{arch}{baseline}{libc}"))
}

fn avx2() -> bool {
    #[cfg(target_arch = "x86_64")]
    return std::is_x86_feature_detected!("avx2");
    #[cfg(not(target_arch = "x86_64"))]
    false
}

#[async_trait]
impl Install for Installer {
    async fn latest(&self, client: &reqwest::Client) -> Result<Release> {
        let platform = asset().ok_or_else(|| unsupported(crate::COPY.key))?;
        let metadata = get_json(
            client,
            &format!("{NPM_REGISTRY}/@opencode%2fcli-{platform}/latest"),
        )
        .await?;
        let tag = metadata["version"].as_str().unwrap_or_default();
        let version = semver::Version::parse(tag)
            .with_context(|| format!("npm lists OpenCode as {tag:?}, which isn't a version"))?;
        if version.major != 2 {
            bail!("npm's newest OpenCode is {version}, not OpenCode 2.");
        }
        let dist = &metadata["dist"];
        let (Some(url), Some(integrity)) = (
            dist["tarball"].as_str(),
            dist["integrity"]
                .as_str()
                .and_then(|integrity| integrity.strip_prefix("sha512-")),
        ) else {
            bail!("npm lists no download or SHA-512 for OpenCode {version}.");
        };
        let sha512 = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, integrity)
            .with_context(|| format!("npm lists a malformed SHA-512 for OpenCode {version}"))?;
        let sha512 = sha512
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        Ok(Release {
            version,
            url: url.to_string(),
            sha256: format!("sha512:{sha512}"),
            format: Format::TarGz,
        })
    }

    fn unpacked(&self, into: &Path, bin: &Path) -> std::io::Result<()> {
        let Some(name) = bin.file_name() else {
            return Ok(());
        };
        let packaged = into.join("bin").join(name);
        if packaged.is_file() {
            std::fs::rename(packaged, bin)?;
            std::fs::remove_dir(into.join("bin"))?;
        }
        Ok(())
    }

    async fn version(&self, _key: &str, bin: &Path) -> Result<String> {
        Ok(crate::resolve_binary_at(bin.to_path_buf()).await?.version)
    }

    fn own_user_install(&self) -> bool {
        true
    }

    async fn user_install(&self) -> Option<(PathBuf, semver::Version)> {
        let binary = crate::user_binary().await.ok()?;
        Some((binary.path.clone(), parse(&binary.version)?))
    }

    fn kept_current(&self) -> bool {
        true
    }

    fn automatic(&self) -> bool {
        true
    }

    fn updater_since(&self) -> Option<semver::Version> {
        Some(semver::Version::new(0, 0, 0))
    }

    fn claim(&self) -> Result<Option<tokio::sync::RwLockWriteGuard<'static, ()>>> {
        crate::IN_USE.try_write().map(Some).map_err(|_| {
            anyhow!("OpenCode is in use. Retry the update after its active chats finish.")
        })
    }

    async fn retire(&self) -> Result<()> {
        crate::host().retire_idle_children().await
    }
}
