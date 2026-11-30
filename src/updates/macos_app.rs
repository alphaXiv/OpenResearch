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

#![expect(
    clippy::let_underscore_must_use,
    clippy::map_err_ignore,
    reason = "ORX-871: existing discards not yet triaged; remove when this module is cleaned up"
)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use semver::Version;
use sha2::{Digest, Sha256};

use super::{Outcome, SingleAssetManifest};
use crate::error::{anyhow, Result};

const BUNDLE: &str = "OpenResearch.app";

/// Where a finished, launch-checked app waits beside the installed one for the
/// restart that swaps it in. Deliberately not [`sweep_leftovers`]'
/// `.OpenResearch-update-`: this one outlives the run that made it.
const STAGED_DIR: &str = ".OpenResearch-staged";

/// Gatekeeper and antivirus scan a bundle on its first run, which can take a while.
const LAUNCH_TIMEOUT: Duration = Duration::from_secs(120);

/// Release asset describing the published app build. Written by
/// `.github/workflows/release-macos-app.yml` next to the DMG it describes.
const MANIFEST_ASSET: &str = "macos-app.json";

/// Apple Developer team the official builds are signed by (`alphaXiv Inc.`).
/// Public — it is stamped into every signed binary — and it is the *expected*
/// value, not a secret.
const EXPECTED_TEAM_ID: &str = "9P69UXUJUK";

/// The Developer ID requirement an official build satisfies: Apple's anchor, our
/// team in the leaf, and the two OID markers that distinguish a Developer ID
/// chain from any other Apple-issued one.
fn signing_requirement() -> String {
    format!(
        "anchor apple generic and certificate leaf[subject.OU] = \"{EXPECTED_TEAM_ID}\" \
         and certificate 1[field.1.2.840.113635.100.6.2.6] exists \
         and certificate leaf[field.1.2.840.113635.100.6.1.13] exists"
    )
}

/// Fetches the published app manifest; `Ok(None)` until the DMG is attached.
pub async fn fetch_manifest(timeout: Duration) -> Result<Option<SingleAssetManifest>> {
    let channel = crate::telemetry::update_channel();
    if channel == super::ReleaseChannel::Canary {
        return Ok(super::fetch_canary_manifest(timeout)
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
        super::fetch_app_manifest(MANIFEST_ASSET, timeout).await?;
    if manifest
        .as_ref()
        .is_some_and(|manifest| !super::valid_desktop_tag(channel, &manifest.tag))
    {
        return Err(anyhow!(
            "The app update belongs to a different release channel."
        ));
    }
    Ok(manifest)
}

/// Update the installed bundle at `root` in place.
///
/// While a backend runs from `root` the swap waits for its restart, but everything
/// slow does not: the new app is downloaded, verified, and launched once here, so
/// Gatekeeper and any antivirus have judged it before the restart depends on it,
/// and a build that can't run is rejected with the installed app untouched.
pub async fn update(
    root: &Path,
    current: &Version,
    dry_run: bool,
    background: bool,
    backend_running: bool,
) -> Result<Outcome> {
    let parent = root
        .parent()
        .ok_or_else(|| anyhow!("{} has no parent directory", root.display()))?;
    // Beside the target so the final move is a same-filesystem rename.
    let staged = parent.join(STAGED_DIR);

    // The restart installs what an earlier pass staged without asking the network
    // again: offline, or in the minutes before a new release's manifest is
    // published, it would find nothing to install.
    if !backend_running && !dry_run {
        if let Some((version, tag)) = super::staged_release(&staged, current) {
            ensure_replaceable(root).await?;
            return install(root, &staged, current, &version, &tag, background);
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

    // Keep the cache honest even when this install can't apply the update: it is
    // what the dashboard and the outdated warning read.
    if let (Some(manifest), Some(latest)) = (&published, &latest) {
        let compatible = super::release_is_compatible(
            &manifest.tag,
            &manifest.ancestors,
            Duration::from_secs(10),
        )
        .await?;
        super::record_checked_release(&super::LatestRelease {
            version: latest.clone(),
            tag: manifest.tag.clone(),
            compatible,
            #[cfg(windows)]
            canary_asset: None,
        });
        if !compatible {
            if !background {
                println!("{}", super::compatibility_wait_message(&manifest.tag));
            }
            return Ok(Outcome::Done);
        }
    }

    let Some((manifest, latest)) = published
        .zip(latest)
        .filter(|(manifest, latest)| super::release_available(current, latest, &manifest.tag))
    else {
        if !background {
            println!("OpenResearch {} is up to date.", current);
        }
        return Ok(Outcome::Done);
    };

    if dry_run {
        // Deliberately before the replaceability checks: reporting that a
        // release exists shouldn't require a writable, signed install.
        println!(
            "OpenResearch {} → {} is available. Re-run without --dry-run to update.",
            current, latest
        );
        return Ok(Outcome::Done);
    }

    ensure_replaceable(root).await?;

    // A kill or reboot mid-update leaves a whole bundle of staging behind, and this
    // runs unattended for months — so clear any previous run's leftovers first.
    sweep_leftovers(parent, root);
    let staged_already =
        super::staged_release(&staged, current).is_some_and(|(_, tag)| tag == manifest.tag);
    if !staged_already {
        if !background {
            eprintln!("Updating OpenResearch {} → {} ...", current, latest);
        }
        stage_release(&manifest, &latest, parent, &staged).await?;
    }

    if backend_running {
        super::record_deferred(&latest.to_string(), &manifest.tag);
        if !background {
            println!(
                "OpenResearch {} is ready. The running app installs it when it restarts.",
                latest
            );
        }
        return Ok(Outcome::Deferred);
    }

    install(root, &staged, current, &latest, &manifest.tag, background)
}

/// Swap the staged app in for `root`.
fn install(
    root: &Path,
    staged: &Path,
    current: &Version,
    version: &Version,
    tag: &str,
    background: bool,
) -> Result<Outcome> {
    swap_bundle(root, &staged.join(BUNDLE))?;
    let _ = std::fs::remove_dir_all(staged);

    super::record_installed(&version.to_string(), tag);
    if !background {
        println!("✓ Updated OpenResearch {} → {}.", current, version);
        println!("Restart the app to run the new version.");
    }
    Ok(Outcome::Done)
}

/// Refuse the installs where swapping the bundle is wrong or impossible, each
/// with the action that fixes it.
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
    // Only an official signed build may pull in an official signed update: on an
    // unsigned local build the signature check below would be the only thing
    // standing between a developer's own app and a silent swap for a release.
    if team_id(root).await.as_deref() != Some(EXPECTED_TEAM_ID) {
        return Err(anyhow!(
            "This OpenResearch.app isn't an official signed build, so it won't update itself.\n\
             Install the signed app from {}/releases/latest.",
            super::REPO_URL
        ));
    }
    Ok(())
}

/// The Apple team identifier a bundle is signed by, or `None` when it is
/// unsigned or unreadable.
async fn team_id(root: &Path) -> Option<String> {
    let out = crate::process::tokio_command("/usr/bin/codesign")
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

/// Download, verify, and launch-check the release into `staged`, replacing what it
/// held. Built under a scratch name and renamed last, so `staged` only ever holds
/// an app that passed every check, and a failed attempt leaves the previous one.
async fn stage_release(
    manifest: &SingleAssetManifest,
    version: &Version,
    parent: &Path,
    staged: &Path,
) -> Result<()> {
    let scratch = parent.join(format!(".OpenResearch-update-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&scratch)
        .map_err(|e| anyhow!("Could not create {}: {}", scratch.display(), e))?;

    let built = async {
        let app = stage_verified_app(manifest, &scratch).await?;

        // The CLI path, so no window opens. The first run of a downloaded bundle is
        // the slow one — Gatekeeper and antivirus scan it — and doing it here, where
        // a failure just rejects the update, leaves the restart a fast second run of
        // a bundle known to start.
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

        super::write_staged_release(&scratch, version, &manifest.tag)?;
        let _ = std::fs::remove_dir_all(staged);
        std::fs::rename(&scratch, staged).map_err(|e| {
            anyhow!(
                "Could not move the new app into {}: {}",
                staged.display(),
                e
            )
        })
    }
    .await;
    if built.is_err() {
        let _ = std::fs::remove_dir_all(&scratch);
    }
    built
}

/// Download the DMG, verify it, and copy the app out into `staging`. Returns the
/// staged bundle's path.
async fn stage_verified_app(manifest: &SingleAssetManifest, staging: &Path) -> Result<PathBuf> {
    let dmg_bytes = super::fetch_release_asset(
        &manifest.tag,
        &manifest.asset,
        // A universal, notarized app bundle is a large download on a slow link.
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

/// Verify the app on the mounted image and copy it into `staging`. Split from
/// [`stage_verified_app`] so the image is detached on every path out.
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
    let assess = crate::process::tokio_command("/usr/sbin/spctl")
        .args(["--assess", "--type", "exec", "-vv"])
        .arg(&source)
        .output()
        .await
        .map_err(|e| anyhow!("Could not run spctl: {}", e))?;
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

/// Replace `root` with `staged` by renaming both, and put the old bundle back if
/// the second rename fails — the window where neither is in place is one
/// syscall wide, and never leaves the user without an app.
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
    // The running process still has the old bundle open; removal only unlinks it.
    let _ = std::fs::remove_dir_all(&backup);
    Ok(())
}

/// Remove staging, backup, and probe litter an interrupted update left next to
/// the app (the macOS bundle, or the Linux AppImage). Matches only our own
/// `.`-prefixed names, so the live app and anything else beside it are never
/// candidates.
///
/// The age floor keeps this off a *concurrent* updater's staging: the lock
/// lives under `config_dir()`, so two user accounts sharing one folder are not
/// serialized against each other.
pub(super) fn sweep_leftovers(parent: &Path, root: &Path) {
    const MIN_AGE: Duration = Duration::from_secs(60 * 60);
    let bundle = root.file_name().unwrap_or_default().to_string_lossy();
    let Ok(entries) = std::fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        if !is_leftover(&entry.file_name().to_string_lossy(), &bundle) {
            continue;
        }
        let stale = entry
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|m| m.elapsed().is_ok_and(|age| age >= MIN_AGE));
        if !stale {
            continue;
        }
        let path = entry.path();
        let _ = if path.is_dir() {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
    }
}

/// Whether `name` is one of this module's own temporary artifacts, given the
/// installed bundle's file name. The leading dot is load-bearing: it is what
/// separates our litter from a real application bundle.
fn is_leftover(name: &str, bundle: &str) -> bool {
    name.starts_with(".OpenResearch-update-")
        || name.starts_with(".orx-update-probe-")
        || name.starts_with(&format!(".{bundle}.old-"))
}

/// Mount `dmg` read-only and return its mount point.
async fn attach(dmg: &Path) -> Result<PathBuf> {
    let out = crate::process::tokio_command("/usr/bin/hdiutil")
        .args(["attach", "-nobrowse", "-readonly", "-noautoopen"])
        .arg(dmg)
        .output()
        .await
        .map_err(|e| anyhow!("Could not run hdiutil: {}", e))?;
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
    let _ = crate::process::tokio_command("/usr/bin/hdiutil")
        .arg("detach")
        .arg(mount)
        .arg("-force")
        .output()
        .await;
}

/// Run a helper that must succeed, folding its stderr into `context`.
async fn run_tool(program: &str, args: &[String], context: &str) -> Result<()> {
    let out = crate::process::tokio_command(program)
        .args(args)
        // So a timeout around this call doesn't leave a hung helper behind.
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Verbatim `hdiutil attach -nobrowse -readonly -noautoopen` output for a
    /// UDZO image — the format we actually parse, preamble and all.
    const ATTACH_OUTPUT: &str = "Checksumming Protective Master Boot Record (MBR : 0)…\n\
        Protective Master Boot Record (MBR :: verified   CRC32 $50BB1F91\n\
        Checksumming disk image (Apple_HFS : 4)…\n\
        \x20         disk image (Apple_HFS : 4): verified   CRC32 $34267BA1\n\
        verified   CRC32 $94FAF33E\n\
        /dev/disk5        \tGUID_partition_scheme          \t\n\
        /dev/disk5s1      \tApple_HFS                      \t/Volumes/OrxParseTest\n";

    #[test]
    fn the_mount_point_is_found_past_the_checksum_preamble() {
        assert_eq!(
            mount_point(ATTACH_OUTPUT),
            Some(PathBuf::from("/Volumes/OrxParseTest"))
        );
        // The partition-scheme row comes first and has an empty mount-point
        // field; taking the last row's last field would pick it up.
        assert!(!ATTACH_OUTPUT.lines().next().unwrap().contains('\t'));
    }

    #[test]
    fn a_volume_name_with_spaces_survives() {
        let out = "/dev/disk5s1\tApple_HFS\t/Volumes/Open Research 2\n";
        assert_eq!(
            mount_point(out),
            Some(PathBuf::from("/Volumes/Open Research 2"))
        );
    }

    #[test]
    fn an_image_that_mounted_nothing_yields_no_mount_point() {
        assert_eq!(mount_point("/dev/disk5\tGUID_partition_scheme\t\n"), None);
        assert_eq!(mount_point(""), None);
    }

    /// The sweep drives an unattended `remove_dir_all` over `/Applications`, so
    /// what it must *not* match matters more than what it does.
    #[test]
    fn only_our_own_litter_is_swept() {
        for name in [
            ".OpenResearch-update-3f2a",
            ".OpenResearch.app.old-3f2a",
            ".orx-update-probe-3f2a",
        ] {
            assert!(is_leftover(name, "OpenResearch.app"), "{name}");
        }
        for name in [
            // The live bundle, and the app the user actually installed.
            "OpenResearch.app",
            "Safari.app",
            // The staged update is kept on purpose until a restart installs it.
            STAGED_DIR,
            // No leading dot: a real bundle someone renamed, not our backup.
            "OpenResearch.app.old-3f2a",
            // A different app whose name merely starts the same way.
            ".OpenResearchNotes-update-3f2a",
            // The backup prefix belongs to the bundle being replaced, so a
            // differently-named bundle's backup is not ours to remove.
            ".Other.app.old-3f2a",
            ".DS_Store",
            "",
        ] {
            assert!(!is_leftover(name, "OpenResearch.app"), "{name}");
        }
    }

    #[test]
    fn a_restart_swaps_the_staged_app_in_and_leaves_no_backup() {
        let apps = std::env::temp_dir().join(format!("orx-apps-{}", uuid::Uuid::new_v4()));
        let root = apps.join(BUNDLE);
        let staged = apps.join(STAGED_DIR).join(BUNDLE);
        for (app, version) in [(&root, "old"), (&staged, "new")] {
            std::fs::create_dir_all(app.join("Contents")).unwrap();
            std::fs::write(app.join("Contents/version"), version).unwrap();
        }

        swap_bundle(&root, &staged).unwrap();

        assert_eq!(
            std::fs::read_to_string(root.join("Contents/version")).unwrap(),
            "new"
        );
        assert!(!staged.exists());
        let mut entries: Vec<_> = std::fs::read_dir(&apps)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        entries.sort();
        assert_eq!(entries, [STAGED_DIR, BUNDLE]);

        std::fs::remove_dir_all(&apps).unwrap();
    }

    #[test]
    fn the_signing_requirement_pins_our_team_and_a_developer_id_chain() {
        let req = signing_requirement();
        // Anyone can get an Apple-issued certificate; without the team and the
        // two Developer ID OID markers the anchor alone would accept theirs.
        assert!(req.contains(EXPECTED_TEAM_ID), "{req}");
        assert!(req.contains("anchor apple generic"), "{req}");
        assert!(req.contains("1.2.840.113635.100.6.2.6"), "{req}");
        assert!(req.contains("1.2.840.113635.100.6.1.13"), "{req}");
    }
}
