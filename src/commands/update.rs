//! The `update` command — update orx in place by re-running the release
//! installer.
//!
//! The mechanism mirrors what axoupdater (uv's `self update`) does: download
//! the `openresearch-cli-installer.sh` asset from the target release and run
//! it pinned to the existing install prefix via `CARGO_DIST_FORCE_INSTALL_DIR`.
//! The installer owns the hard parts — checksum verification and the atomic
//! rename into `~/.cargo/bin` (never an in-place overwrite, which on macOS
//! trips the kernel's per-inode code-signature cache and SIGKILLs the binary).
//! Windows downloads the release archive, checks it against its published
//! checksum, unpacks it into a staging directory and swaps the binary in itself,
//! since Windows will not overwrite a running exe; see `updates::windows`.
//!
//! Guards, in order:
//!   - `OPENRESEARCH_CLI_DISABLE_UPDATE=1` refuses outright (same switch the
//!     installer honors).
//!   - an exclusive file lock, so concurrent `orx update` runs fail fast
//!     instead of corrupting each other.
//!   - `updates::preflight`, which classifies the install and refuses the
//!     channels orx doesn't own (cargo/Homebrew/Nix), the receipt mismatches
//!     that mean another copy is in play, and unwritable bin dirs.
//!
//! Desktop app installs stage the release while a backend runs, so the restart
//! only has the swap left.

use std::time::Duration;

use crate::error::{anyhow, Result};
use crate::updates::{self, Outcome, UpdateTarget};

pub async fn run(args: crate::UpdateArgs) -> Result<()> {
    if std::env::var("OPENRESEARCH_CLI_DISABLE_UPDATE").as_deref() == Ok("1") {
        return Err(anyhow!(
            "Updates are disabled for this install (OPENRESEARCH_CLI_DISABLE_UPDATE=1)."
        ));
    }
    let (dry_run, background) = (args.dry_run, args.background);
    let result = apply(args).await;
    match &result {
        _ if dry_run => {}
        Ok(Outcome::Contended | Outcome::Deferred) => updates::record_contended(),
        Ok(Outcome::Done) => {
            let status = updates::status();
            if !status.waiting_for_stable && !status.waiting_for_canary {
                updates::record_attempt(true);
            }
        }
        Err(_) => updates::record_attempt(false),
    }
    match result {
        Ok(Outcome::Contended) if !background => {
            Err(anyhow!("Another `orx update` is already running."))
        }
        Ok(_) => Ok(()),
        Err(e) => Err(e),
    }
}

async fn apply(args: crate::UpdateArgs) -> Result<Outcome> {
    let lock_path = updates::updater_lock_path();
    if let Some(parent) = lock_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let lock_file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_path)?;
    let mut lock = fd_lock::RwLock::new(lock_file);
    let Ok(_guard) = lock.try_write() else {
        return Ok(Outcome::Contended);
    };

    let current = updates::current_version();
    let target = updates::preflight(args.force)?;

    let claim = (!args.dry_run).then(|| updates::claim_install(&target));
    let backend_running = matches!(claim, Some(None));

    if let UpdateTarget::AppBundle(root) = &target {
        return updates::macos_app::update(
            root,
            &current,
            args.dry_run,
            args.background,
            backend_running,
        )
        .await;
    }
    #[cfg(target_os = "linux")]
    if let UpdateTarget::AppImage(appimage) = &target {
        return updates::linux_app::update(
            appimage,
            &current,
            args.dry_run,
            args.background,
            backend_running,
        )
        .await;
    }

    #[cfg(windows)]
    let desktop = matches!(target, UpdateTarget::Portable(_))
        && updates::current_channel().is_ok_and(|channel| channel.has_release_channels());
    #[cfg(not(windows))]
    let desktop = false;

    #[cfg(windows)]
    let installed = installed_exe(&target)?;
    #[cfg(windows)]
    if desktop && !backend_running && !args.dry_run {
        let staged = updates::windows::staged_dir(&installed);
        if let Some((version, tag)) = updates::staged_release(&staged, &current) {
            updates::windows::install_staged(&installed)?;
            return finish(&target, &current, &version, &tag, args.background);
        }
    }
    if backend_running && !desktop {
        return defer(&current, args.background).await;
    }

    let latest = if desktop {
        let Some(latest) = updates::fetch_latest_for_channel(Duration::from_secs(10)).await? else {
            if !args.background {
                println!("orx {} is up to date.", current);
            }
            return Ok(Outcome::Done);
        };
        latest
    } else {
        updates::fetch_latest(Duration::from_secs(10)).await?
    };
    updates::record_checked_release(&latest);
    if !updates::release_available(&current, &latest.version, &latest.tag) {
        if !args.background {
            println!("orx {} is up to date.", current);
        }
        return Ok(Outcome::Done);
    }

    if !latest.compatible {
        if !args.background {
            println!("{}", updates::compatibility_wait_message(&latest.tag));
        }
        return Ok(Outcome::Done);
    }

    if args.dry_run {
        println!(
            "orx {} → {} is available. Re-run without --dry-run to update.",
            current, latest.version
        );
        return Ok(Outcome::Done);
    }

    if !args.background {
        eprintln!("Updating orx {} → {} ...", current, latest.version);
    }

    #[cfg(windows)]
    {
        if desktop {
            let staged = updates::windows::staged_dir(&installed);
            let staged_already = updates::staged_release(&staged, &current)
                .is_some_and(|(_, tag)| tag == latest.tag);
            if !staged_already {
                stage_windows(&installed, &latest).await?;
            }
            if backend_running {
                return Ok(deferred(&latest.version, &latest.tag, args.background));
            }
            updates::windows::install_staged(&installed)?;
        } else {
            let archive = fetch_windows_archive(&latest.tag).await?;
            updates::windows::install(&installed, &archive)?;
        }
    }
    #[cfg(not(windows))]
    {
        let installer = updates::fetch_release_asset(
            &latest.tag,
            &format!("{}-installer.sh", updates::APP_NAME),
            Duration::from_secs(60),
        )
        .await?;
        run_installer(&target, &installer, args.background)?;
    }

    finish(
        &target,
        &current,
        &latest.version,
        &latest.tag,
        args.background,
    )
}

fn finish(
    #[cfg_attr(not(windows), allow(unused_variables))] target: &UpdateTarget,
    current: &semver::Version,
    version: &semver::Version,
    tag: &str,
    background: bool,
) -> Result<Outcome> {
    updates::record_installed(&version.to_string(), tag);
    #[cfg(windows)]
    if let UpdateTarget::Installer(_) = target {
        if let Err(e) = updates::record_receipt_version(&version.to_string()) {
            eprintln!(
                "warning: orx was updated, but its install receipt at {} was not: {e}",
                updates::receipt_path().display()
            );
        }
    }
    if !background {
        println!("✓ Updated orx {} → {}.", current, version);
    }
    Ok(Outcome::Done)
}

fn deferred(version: &semver::Version, tag: &str, background: bool) -> Outcome {
    updates::record_deferred(&version.to_string(), tag);
    if !background {
        println!(
            "orx {} is ready. The running OpenResearch dashboard installs it when it restarts \
             (automatically once idle, or with Restart in the dashboard).",
            version
        );
    }
    Outcome::Deferred
}

async fn defer(current: &semver::Version, background: bool) -> Result<Outcome> {
    let latest = updates::fetch_latest_for_channel(Duration::from_secs(10)).await?;
    if let Some(latest) = &latest {
        updates::record_checked_release(latest);
        if !latest.compatible {
            if !background {
                println!("{}", updates::compatibility_wait_message(&latest.tag));
            }
            return Ok(Outcome::Done);
        }
    }
    let Some(latest) =
        latest.filter(|latest| updates::release_available(current, &latest.version, &latest.tag))
    else {
        if !background {
            println!("orx {} is up to date.", current);
        }
        return Ok(Outcome::Done);
    };
    Ok(deferred(&latest.version, &latest.tag, background))
}

/// `sh <script>` rather than executing the file: immune to noexec /tmp mounts.
/// The installer verifies artifact checksums and renames the new binary into
/// place atomically; replacing a running orx is safe on macOS/Linux (old
/// processes keep the old inode).
#[cfg(not(windows))]
fn run_installer(target: &UpdateTarget, installer: &[u8], quiet: bool) -> Result<()> {
    let UpdateTarget::Installer(receipt) = target else {
        return Err(anyhow!("This install is not managed by the installer."));
    };
    let script = std::env::temp_dir().join(format!("orx-installer-{}.sh", uuid::Uuid::new_v4()));
    std::fs::write(&script, installer)?;
    let mut cmd = crate::process::command("sh");
    cmd.arg(&script)
        .env("CARGO_DIST_FORCE_INSTALL_DIR", &receipt.install_prefix);
    if !receipt.modify_path {
        cmd.env("OPENRESEARCH_CLI_NO_MODIFY_PATH", "1");
    }
    if quiet {
        cmd.stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
    }
    let status = cmd.status();
    let _ = std::fs::remove_file(&script);
    let status = status.map_err(|e| anyhow!("Could not run the installer: {}", e))?;
    if !status.success() {
        return Err(anyhow!(
            "The installer exited with {}. The previous orx is untouched.",
            status
        ));
    }
    Ok(())
}

#[cfg(windows)]
fn installed_exe(target: &UpdateTarget) -> Result<std::path::PathBuf> {
    match target {
        UpdateTarget::Installer(receipt) => Ok(std::path::Path::new(&receipt.install_prefix)
            .join("bin")
            .join("orx.exe")),
        UpdateTarget::Portable(dir) => Ok(dir.join("orx.exe")),
        UpdateTarget::AppBundle(_) | UpdateTarget::AppImage(_) => {
            Err(anyhow!("This install is not managed by the installer."))
        }
    }
}

#[cfg(windows)]
async fn stage_windows(installed: &std::path::Path, latest: &updates::LatestRelease) -> Result<()> {
    if crate::telemetry::update_channel() == updates::ReleaseChannel::Canary {
        let asset = latest
            .canary_asset
            .as_ref()
            .ok_or_else(|| anyhow!("No desktop update is available yet."))?;
        let bytes =
            updates::fetch_release_asset(&latest.tag, &asset.asset, Duration::from_secs(600))
                .await?;
        if !matches_sha256(&bytes, &asset.sha256) {
            return Err(anyhow!(
                "The downloaded app does not match its published checksum."
            ));
        }
        return updates::windows::stage_binary(installed, latest, &bytes);
    }

    let archive = fetch_windows_archive(&latest.tag).await?;
    updates::windows::stage_archive(installed, latest, &archive)
}

#[cfg(windows)]
async fn fetch_windows_archive(tag: &str) -> Result<Vec<u8>> {
    let name = format!("{}-x86_64-pc-windows-msvc.zip", updates::APP_NAME);
    let archive = updates::fetch_release_asset(tag, &name, Duration::from_secs(600)).await?;
    let checksum =
        updates::fetch_release_asset(tag, &format!("{name}.sha256"), Duration::from_secs(60))
            .await?;
    let checksum = String::from_utf8_lossy(&checksum);
    let expected = checksum.split_whitespace().next().unwrap_or_default();
    if !matches_sha256(&archive, expected) {
        return Err(anyhow!(
            "The downloaded {name} does not match its published checksum."
        ));
    }
    Ok(archive)
}

#[cfg(windows)]
fn matches_sha256(bytes: &[u8], expected: &str) -> bool {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(bytes)).eq_ignore_ascii_case(expected.trim())
}
