//! Self-update for the downloadable macOS app.
//!
//! The CLI can hand its update to the cargo-dist installer, which owns checksum
//! verification and the atomic rename. There is no equivalent for the `.app`, so
//! this module is the whole pipeline: fetch the manifest, download the DMG,
//! prove it is ours, and swap the bundle. While the app runs, everything but the
//! swap happens in the background and the swap waits for the app's restart.
//!
//! Two independent things establish trust, and both must hold:
//!   1. the `sha256` in `macos-app.json`, which pins the bytes to the release;
//!   2. `codesign` against a Developer ID requirement plus `spctl`, which prove
//!      Apple notarized a bundle signed by *our* team.
//!
//! (2) is the one that matters — it is what makes an unattended swap safe, since
//! it holds even if the release assets themselves were replaced.
//!
//! The swap renames whole directories rather than writing into the installed
//! bundle. Overwriting files inside a running app invalidates its code signature
//! against the kernel's per-inode cache and gets the process SIGKILLed; a rename
//! leaves the running app on its original inode, so it keeps working until the
//! user relaunches.

use std::path::{Path, PathBuf};
use std::time::Duration;

use semver::Version;
use sha2::{Digest, Sha256};

use super::Outcome;
use account::updates::SingleAssetManifest;
use system::error::{anyhow, Result};

const BUNDLE: &str = "OpenResearch.app";

const STAGED_DIR: &str = ".OpenResearch-staged";

const LAUNCH_TIMEOUT: Duration = Duration::from_secs(120);

const MANIFEST_ASSET: &str = "macos-app.json";

const EXPECTED_TEAM_ID: &str = "9P69UXUJUK";

fn signing_requirement() -> String {
    format!(
        "anchor apple generic and certificate leaf[subject.OU] = \"{EXPECTED_TEAM_ID}\" \
         and certificate 1[field.1.2.840.113635.100.6.2.6] exists \
         and certificate leaf[field.1.2.840.113635.100.6.1.13] exists"
    )
}

pub async fn fetch_manifest(timeout: Duration) -> Result<Option<SingleAssetManifest>> {
    let channel = account::updates::update_channel();
    if channel == system::settings::ReleaseChannel::Canary {
        return Ok(account::updates::fetch_canary_manifest(timeout)
            .await?
            .and_then(|mut manifest| {
                manifest
                    .assets
                    .remove("macos")
                    .map(|asset| SingleAssetManifest {
                        version: manifest.version,
                        tag: manifest.tag,
                        asset: asset.asset,
                        sha256: asset.sha256,
                        ancestors: manifest.ancestors,
                    })
            }));
    }
    let manifest: Option<SingleAssetManifest> =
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

pub async fn update(
    target: &super::UpdateTarget,
    root: &Path,
    current: &Version,
    dry_run: bool,
    background: bool,
    required_dashboard_protocol: Option<u32>,
) -> Result<Outcome> {
    let parent = root
        .parent()
        .ok_or_else(|| anyhow!("{} has no parent directory", root.display()))?;
    let staged = parent.join(STAGED_DIR);
    let swap = || swap_bundle(root, &staged.join(BUNDLE));
    let verify_staged = |dir: &Path, required: Option<u32>| {
        super::check_required_dashboard_protocol(
            &dir.join(BUNDLE).join("Contents/MacOS/OpenResearch"),
            &[],
            required,
        )
    };

    if !dry_run
        && super::staged_release(&staged, current).is_some()
        && (super::claim_install(target).is_some()
            || required_dashboard_protocol.is_some()
                && verify_staged(&staged, required_dashboard_protocol).is_ok())
    {
        ensure_replaceable(root).await?;
        let settled = super::settle_stage(
            target,
            &staged,
            None,
            current,
            required_dashboard_protocol,
            verify_staged,
            swap,
        )?;
        if !matches!(settled, super::Settled::Superseded) {
            return Ok(report(settled, current, background));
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
            #[cfg(windows)]
            canary_asset: None,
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

    ensure_replaceable(root).await?;

    sweep_leftovers(parent, root);
    let staged_already =
        super::staged_release(&staged, current).is_some_and(|(_, tag)| tag == manifest.tag);
    let scratch = if staged_already {
        None
    } else {
        if !background {
            eprintln!("Updating OpenResearch {current} → {latest} ...");
        }
        Some(stage_release(&manifest, &latest, parent).await?)
    };

    let settled = super::settle_stage(
        target,
        &staged,
        scratch.as_deref(),
        current,
        required_dashboard_protocol,
        verify_staged,
        swap,
    )?;
    Ok(report(settled, current, background))
}

pub(super) fn report(settled: super::Settled, current: &Version, background: bool) -> Outcome {
    match settled {
        super::Settled::Installed(version) => {
            if !background {
                println!("✓ Updated OpenResearch {current} → {version}.");
                println!("Restart the app to run the new version.");
            }
            Outcome::Installed
        }
        super::Settled::Deferred(version) => {
            if !background {
                println!(
                    "OpenResearch {version} is ready. The running app installs it when it restarts."
                );
            }
            Outcome::Deferred
        }
        super::Settled::Superseded => {
            if !background {
                println!("OpenResearch {current} is up to date.");
            }
            Outcome::Done
        }
    }
}

async fn ensure_replaceable(root: &Path) -> Result<()> {
    let display = root.display();
    // Gatekeeper runs an un-moved quarantined app from a randomized read-only
    // mount; the copy the user thinks they installed isn't at this path at all.
    if root
        .components()
        .any(|c| c.as_os_str() == "AppTranslocation")
    {
        return Err(anyhow!(
            "OpenResearch is running from a temporary quarantine location, so it can't update \
             itself.\nMove OpenResearch.app to /Applications and reopen it."
        ));
    }
    let parent = root
        .parent()
        .ok_or_else(|| anyhow!("{display} has no parent directory"))?;
    // Covers the read-only DMG the user never dragged out, without the false
    // positive a `/Volumes/` path test would give an app on an external disk.
    match super::probe_writable(parent) {
        Ok(()) => {}
        Err(e) => {
            return Err(anyhow!(
                "Can't write to {} ({e}), so OpenResearch can't update itself.\nIf you're running \
                 it from the disk image, drag OpenResearch.app to /Applications and open it from \
                 there.",
                parent.display()
            ));
        }
    }
    if team_id(root).await.as_deref() != Some(EXPECTED_TEAM_ID) {
        return Err(anyhow!(
            "This OpenResearch.app isn't an official signed build, so it won't update itself.\n\
             Install the signed app from {}/releases/latest.",
            account::updates::REPO_URL
        ));
    }
    Ok(())
}

async fn team_id(root: &Path) -> Option<String> {
    let out = system::process::tokio_command("/usr/bin/codesign")
        .args(["-dv", "--verbose=4"])
        .arg(root)
        .output()
        .await
        .ok()?;
    // codesign writes its bundle description to stderr.
    String::from_utf8_lossy(&out.stderr)
        .lines()
        .find_map(|line| line.strip_prefix("TeamIdentifier=").map(str::to_string))
        .filter(|id| id != "not set")
}

async fn stage_release(
    manifest: &SingleAssetManifest,
    version: &Version,
    parent: &Path,
) -> Result<PathBuf> {
    let scratch = parent.join(format!(".OpenResearch-update-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&scratch)
        .map_err(|e| anyhow!("Could not create {}: {}", scratch.display(), e))?;

    let built = async {
        let app = stage_verified_app(manifest, &scratch).await?;

        let exe = app
            .join("Contents/MacOS/OpenResearch")
            .to_string_lossy()
            .into_owned();
        let args = ["--no-telemetry", "version", "--build-id"].map(String::from);
        let launch = run_tool(&exe, &args, "The downloaded app failed to launch");
        tokio::time::timeout(LAUNCH_TIMEOUT, launch)
            .await
            .map_err(|_| {
                anyhow!(
                    "The downloaded app did not start within {} seconds. Nothing was installed.",
                    LAUNCH_TIMEOUT.as_secs()
                )
            })??;

        super::write_staged_release(&scratch, version, &manifest.tag)
    }
    .await;
    if let Err(e) = built {
        let _ = std::fs::remove_dir_all(&scratch);
        return Err(e);
    }
    Ok(scratch)
}

async fn stage_verified_app(manifest: &SingleAssetManifest, staging: &Path) -> Result<PathBuf> {
    let dmg_bytes = account::updates::fetch_release_asset(
        &manifest.tag,
        &manifest.asset,
        Duration::from_secs(600),
    )
    .await?;

    let digest = format!("{:x}", Sha256::digest(&dmg_bytes));
    if !digest.eq_ignore_ascii_case(manifest.sha256.trim()) {
        return Err(anyhow!(
            "The downloaded {} does not match the checksum published for {} \
             (expected {}, got {}). Nothing was installed.",
            manifest.asset,
            manifest.tag,
            manifest.sha256.trim(),
            digest
        ));
    }

    let dmg = staging.join(&manifest.asset);
    std::fs::write(&dmg, &dmg_bytes)
        .map_err(|e| anyhow!("Could not write {}: {}", dmg.display(), e))?;

    let mount = attach(&dmg).await?;
    let staged = copy_verified_app(&mount, staging).await;
    detach(&mount).await;
    let _ = std::fs::remove_file(&dmg);
    staged
}

async fn copy_verified_app(mount: &Path, staging: &Path) -> Result<PathBuf> {
    let source = mount.join(BUNDLE);
    if !source.is_dir() {
        return Err(anyhow!(
            "The downloaded disk image has no OpenResearch.app. Nothing was installed."
        ));
    }

    // `--deep --strict` so a tampered nested binary can't pass on the strength of
    // an intact outer signature.
    run_tool(
        "/usr/bin/codesign",
        &[
            "--verify".into(),
            "--deep".into(),
            "--strict".into(),
            format!("-R={}", signing_requirement()),
            source.to_string_lossy().into_owned(),
        ],
        "The downloaded app is not signed by the expected Developer ID",
    )
    .await?;

    // codesign proves who signed it; only Gatekeeper's assessment proves Apple
    // notarized it, which is what catches a validly-signed but revoked build.
    let assess = system::process::tokio_command("/usr/sbin/spctl")
        .args(["--assess", "--type", "exec", "-vv"])
        .arg(&source)
        .output()
        .await
        .map_err(|e| anyhow!("Could not run spctl: {e}"))?;
    let verdict = String::from_utf8_lossy(&assess.stderr);
    if !assess.status.success() || !verdict.contains("source=Notarized Developer ID") {
        return Err(anyhow!(
            "The downloaded app failed Gatekeeper assessment ({}). Nothing was installed.",
            verdict.trim().replace('\n', "; ")
        ));
    }

    // ditto, not a recursive copy: it preserves the extended attributes and
    // symlinks a signed bundle's seal covers.
    let staged = staging.join(BUNDLE);
    run_tool(
        "/usr/bin/ditto",
        &[
            source.to_string_lossy().into_owned(),
            staged.to_string_lossy().into_owned(),
        ],
        "Could not copy the new app off the disk image",
    )
    .await?;
    Ok(staged)
}

fn swap_bundle(root: &Path, staged: &Path) -> Result<()> {
    let parent = root
        .parent()
        .ok_or_else(|| anyhow!("{} has no parent directory", root.display()))?;
    let name = root
        .file_name()
        .ok_or_else(|| anyhow!("{} has no file name", root.display()))?;
    let backup = parent.join(format!(
        ".{}.old-{}",
        name.to_string_lossy(),
        uuid::Uuid::new_v4()
    ));

    std::fs::rename(root, &backup).map_err(|e| {
        anyhow!(
            "Could not move the installed app aside ({e}). {} is untouched.",
            root.display()
        )
    })?;
    if let Err(e) = std::fs::rename(staged, root) {
        let restored = std::fs::rename(&backup, root);
        return Err(match restored {
            Ok(()) => anyhow!(
                "Could not move the new app into place ({e}). The previous app was restored."
            ),
            Err(restore_err) => anyhow!(
                "Could not move the new app into place ({e}), and restoring the previous app \
                 failed too ({restore_err}). It is at {}.",
                backup.display()
            ),
        });
    }
    let _ = std::fs::remove_dir_all(&backup);
    Ok(())
}

pub(super) fn sweep_leftovers(parent: &Path, root: &Path) {
    let bundle = root.file_name().unwrap_or_default().to_string_lossy();
    super::sweep_stale(parent, |name| is_leftover(name, &bundle));
}

fn is_leftover(name: &str, bundle: &str) -> bool {
    name.starts_with(".OpenResearch-update-")
        || name.starts_with(".orx-update-probe-")
        || name.starts_with(&format!(".{bundle}.old-"))
}

async fn attach(dmg: &Path) -> Result<PathBuf> {
    let out = system::process::tokio_command("/usr/bin/hdiutil")
        .args(["attach", "-nobrowse", "-readonly", "-noautoopen"])
        .arg(dmg)
        .output()
        .await
        .map_err(|e| anyhow!("Could not run hdiutil: {e}"))?;
    if !out.status.success() {
        return Err(anyhow!(
            "Could not mount the downloaded disk image: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    match mount_point(&stdout) {
        Some(mount) => Ok(mount),
        None => {
            // Attached but unparseable: detach by device node, or the image stays
            // mounted for the life of the machine.
            if let Some(device) = stdout.split_whitespace().find(|f| f.starts_with("/dev/")) {
                detach(Path::new(device)).await;
            }
            Err(anyhow!(
                "hdiutil did not report a mount point for the disk image"
            ))
        }
    }
}

/// The mount point in `hdiutil attach` output.
///
/// The table (`/dev/diskN<tab>type<tab>mount point`) is preceded by pages of
/// tab-free checksum-verification chatter, and only the filesystem's row — never
/// the first — carries a mount point. Matching `/Volumes/` rather than "the last
/// field of the last row" is what keeps that preamble out; it holds because we
/// never pass `-mountpoint`.
fn mount_point(stdout: &str) -> Option<PathBuf> {
    stdout
        .lines()
        .map(|line| line.split('\t').next_back().unwrap_or_default().trim())
        .find(|field| field.starts_with("/Volumes/"))
        .map(PathBuf::from)
}

async fn detach(mount: &Path) {
    let _ = system::process::tokio_command("/usr/bin/hdiutil")
        .arg("detach")
        .arg(mount)
        .arg("-force")
        .output()
        .await;
}

async fn run_tool(program: &str, args: &[String], context: &str) -> Result<()> {
    let out = system::process::tokio_command(program)
        .args(args)
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|e| anyhow!("{context}: could not run {program} ({e})"))?;
    if !out.status.success() {
        return Err(anyhow!(
            "{context}: {}. Nothing was installed.",
            String::from_utf8_lossy(&out.stderr)
                .trim()
                .replace('\n', "; ")
        ));
    }
    Ok(())
}
