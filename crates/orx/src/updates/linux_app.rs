use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::Outcome;
use system::error::{anyhow, Context, Result};

const MANIFEST_ASSET: &str = "linux-app.json";

#[derive(Debug, Deserialize)]
pub struct AppManifest {
    pub version: String,
    pub tag: String,
    #[serde(default)]
    pub ancestors: Vec<String>,
    pub assets: HashMap<String, AppAsset>,
}

#[derive(Debug, Deserialize)]
pub struct AppAsset {
    pub asset: String,
    pub sha256: String,
}

pub async fn fetch_manifest(timeout: Duration) -> Result<Option<AppManifest>> {
    let channel = account::updates::update_channel();
    if channel == system::settings::ReleaseChannel::Canary {
        return Ok(account::updates::fetch_canary_manifest(timeout)
            .await?
            .and_then(|manifest| {
                let assets: HashMap<_, _> = manifest
                    .assets
                    .into_iter()
                    .filter_map(|(key, asset)| {
                        key.strip_prefix("linux-").map(|arch| {
                            (
                                arch.to_string(),
                                AppAsset {
                                    asset: asset.asset,
                                    sha256: asset.sha256,
                                },
                            )
                        })
                    })
                    .collect();
                (!assets.is_empty()).then_some(AppManifest {
                    version: manifest.version,
                    tag: manifest.tag,
                    ancestors: manifest.ancestors,
                    assets,
                })
            }));
    }
    let manifest: Option<AppManifest> =
        account::updates::fetch_app_manifest(MANIFEST_ASSET, timeout).await?;
    if manifest
        .as_ref()
        .is_some_and(|manifest| !account::updates::valid_desktop_tag(channel, &manifest.tag))
    {
        return Err(anyhow!(
            "The app update belongs to a different release channel."
        ));
    }
    Ok(manifest)
}

const STAGED_DIR: &str = ".OpenResearch-staged";
const STAGED_APPIMAGE: &str = "OpenResearch.AppImage";

pub async fn update(
    target: &super::UpdateTarget,
    appimage: &Path,
    current: &Version,
    dry_run: bool,
    background: bool,
    required_dashboard_protocol: Option<u32>,
) -> Result<Outcome> {
    let parent = appimage
        .parent()
        .ok_or_else(|| anyhow!("{} has no parent directory", appimage.display()))?;
    let staged = parent.join(STAGED_DIR);
    let install = || {
        std::fs::rename(staged.join(STAGED_APPIMAGE), appimage)
            .map_err(|e| anyhow!("Could not replace {}: {}", appimage.display(), e))
    };
    let verify_staged = |dir: &Path, required: Option<u32>| {
        super::check_required_dashboard_protocol(&dir.join(STAGED_APPIMAGE), &["server"], required)
    };

    if !dry_run
        && super::staged_release(&staged, current).is_some()
        && (super::claim_install(target).is_some()
            || required_dashboard_protocol.is_some()
                && verify_staged(&staged, required_dashboard_protocol).is_ok())
    {
        ensure_replaceable(appimage, parent)?;
        let settled = super::settle_stage(
            target,
            &staged,
            None,
            current,
            required_dashboard_protocol,
            verify_staged,
            install,
        )?;
        if !matches!(settled, super::Settled::Superseded) {
            return Ok(super::macos_app::report(settled, current, background));
        }
    }

    let published = fetch_manifest(Duration::from_secs(10)).await?;
    let latest = published
        .as_ref()
        .map(|manifest| {
            Version::parse(&manifest.version).map_err(|e| {
                anyhow!(
                    "Could not parse the published app version {:?}: {}",
                    manifest.version,
                    e
                )
            })
        })
        .transpose()?;

    if let (Some(manifest), Some(latest)) = (&published, &latest) {
        let compatible = account::updates::release_is_compatible(
            &manifest.tag,
            &manifest.ancestors,
            Duration::from_secs(10),
        )
        .await?;
        super::record_checked_release(&account::updates::LatestRelease {
            version: latest.clone(),
            tag: manifest.tag.clone(),
            compatible,
        });
        if !compatible {
            if !background {
                println!(
                    "{}",
                    account::updates::compatibility_wait_message(&manifest.tag)
                );
            }
            return Ok(Outcome::Done);
        }
    }

    let Some((manifest, latest)) = published
        .zip(latest)
        .filter(|(manifest, latest)| super::release_available(current, latest, &manifest.tag))
    else {
        if !background {
            println!("OpenResearch {current} is up to date.");
        }
        return Ok(Outcome::Done);
    };

    if dry_run {
        println!(
            "OpenResearch {current} → {latest} is available. Re-run without --dry-run to update."
        );
        return Ok(Outcome::Done);
    }

    ensure_replaceable(appimage, parent)?;
    let staged_already =
        super::staged_release(&staged, current).is_some_and(|(_, tag)| tag == manifest.tag);
    let scratch = if staged_already {
        None
    } else {
        let arch = std::env::consts::ARCH;
        let asset = manifest.assets.get(arch).ok_or_else(|| {
            anyhow!(
                "{} has no AppImage for {arch}. Download OpenResearch from {}/releases/latest.",
                manifest.tag,
                account::updates::REPO_URL
            )
        })?;
        if !background {
            eprintln!("Updating OpenResearch {current} → {latest} ...");
        }

        let bytes = account::updates::fetch_release_asset(
            &manifest.tag,
            &asset.asset,
            Duration::from_secs(600),
        )
        .await?;
        let digest = format!("{:x}", Sha256::digest(&bytes));
        if !digest.eq_ignore_ascii_case(asset.sha256.trim()) {
            return Err(anyhow!(
                "The downloaded {} does not match the checksum published for {} \
                 (expected {}, got {}). Nothing was installed.",
                asset.asset,
                manifest.tag,
                asset.sha256.trim(),
                digest
            ));
        }
        Some(stage(parent, appimage, &bytes, &latest, &manifest.tag)?)
    };

    let settled = super::settle_stage(
        target,
        &staged,
        scratch.as_deref(),
        current,
        required_dashboard_protocol,
        verify_staged,
        install,
    )?;
    Ok(super::macos_app::report(settled, current, background))
}

fn ensure_replaceable(appimage: &Path, parent: &Path) -> Result<()> {
    if account::telemetry::build_channel() != "production" {
        return Err(anyhow!(
            "This OpenResearch AppImage isn't an official build, so it won't update itself.\n\
             Download the released AppImage from {}/releases/latest.",
            account::updates::REPO_URL
        ));
    }
    super::probe_writable(parent).map_err(|e| {
        anyhow!(
            "Can't write to {} ({e}), so OpenResearch can't update itself.\nMove {} somewhere \
             you can write to, such as ~/Applications.",
            parent.display(),
            appimage.display()
        )
    })
}

fn stage(
    parent: &Path,
    appimage: &Path,
    bytes: &[u8],
    version: &Version,
    tag: &str,
) -> Result<PathBuf> {
    super::macos_app::sweep_leftovers(parent, appimage);
    let scratch = parent.join(format!(".OpenResearch-update-{}", uuid::Uuid::new_v4()));
    let payload = scratch.join(STAGED_APPIMAGE);

    let written = (|| {
        std::fs::create_dir_all(&scratch)
            .map_err(|e| anyhow!("Could not create {}: {}", scratch.display(), e))?;
        system::process::write_executable(&payload, 0o755, |file| file.write_all(bytes))
            .with_context(|| format!("Could not stage {}", payload.display()))?;
        super::write_staged_release(&scratch, version, tag)
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_dir_all(&scratch);
        return Err(e);
    }
    Ok(scratch)
}
