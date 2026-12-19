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

use crate::updates::{self, Outcome, UpdateTarget};
use system::error::{anyhow, Result};

#[cfg(desktop_app)]
#[derive(Debug)]
pub(crate) enum AppUpdateOutcome {
    Updated,
    UpToDate(String),
}

#[cfg(desktop_app)]
pub(crate) async fn run_for_app() -> Result<AppUpdateOutcome> {
    let outcome = run_outcome(crate::UpdateArgs {
        dry_run: false,
        force: false,
        background: true,
        require_dashboard_protocol: None,
        channel: None,
    })
    .await?;
    if matches!(outcome, Outcome::Installed) || updates::updated_exe_on_disk().await {
        return Ok(AppUpdateOutcome::Updated);
    }
    if matches!(outcome, Outcome::Deferred) || updates::deferred_update_due() {
        return Err(anyhow!(
            "An update is ready and waiting for another running OpenResearch process to exit \
             before it can be installed. Quit the other OpenResearch process, then try again."
        ));
    }
    let status = updates::status();
    if status.waiting_for_stable || status.waiting_for_canary {
        let tag = status.latest_tag.as_deref().unwrap_or("");
        return Ok(AppUpdateOutcome::UpToDate(
            account::updates::compatibility_wait_message(tag).to_string(),
        ));
    }
    let channel = match account::updates::update_channel() {
        system::settings::ReleaseChannel::Canary => "canary",
        system::settings::ReleaseChannel::Stable => "stable",
    };
    let current = account::updates::current_build_id();
    Ok(AppUpdateOutcome::UpToDate(format!(
        "OpenResearch {current} is already up to date on the {channel} channel."
    )))
}

pub async fn run(args: crate::UpdateArgs) -> Result<()> {
    run_outcome(args).await.map(|_| ())
}

async fn run_outcome(args: crate::UpdateArgs) -> Result<Outcome> {
    if std::env::var("OPENRESEARCH_CLI_DISABLE_UPDATE").as_deref() == Ok("1") {
        return Err(anyhow!(
            "Updates are disabled for this install (OPENRESEARCH_CLI_DISABLE_UPDATE=1)."
        ));
    }
    let channel_override = match args.channel.as_deref() {
        Some("stable") => Some(system::settings::ReleaseChannel::Stable),
        Some("canary") => Some(system::settings::ReleaseChannel::Canary),
        Some(other) => return Err(anyhow!("Unknown update channel '{other}'.")),
        None => None,
    };
    if let Some(channel) = channel_override {
        account::updates::set_channel_override(channel);
    }
    let dry_run = args.dry_run;
    let result = apply(args).await;
    match &result {
        _ if dry_run => {}
        Ok(Outcome::Deferred) => {}
        Ok(Outcome::Installed) => {
            if let Some(channel) = channel_override {
                if let Err(error) =
                    system::settings::update(|settings| settings.set_update_channel(channel))
                {
                    eprintln!("orx update: could not save update channel: {error:#}");
                }
            }
            updates::record_attempt(true);
        }
        Ok(Outcome::Done) => {
            let status = updates::status();
            if !status.waiting_for_stable && !status.waiting_for_canary {
                updates::record_attempt(true);
            }
        }
        Err(_) => updates::record_attempt(false),
    }
    result
}

async fn apply(args: crate::UpdateArgs) -> Result<Outcome> {
    let current = account::updates::current_version();
    let target = updates::preflight(args.force)?;

    if let UpdateTarget::AppBundle(root) = &target {
        return updates::macos_app::update(
            &target,
            root,
            &current,
            args.dry_run,
            args.background,
            args.require_dashboard_protocol,
        )
        .await;
    }
    #[cfg(target_os = "linux")]
    if let UpdateTarget::AppImage(appimage) = &target {
        return updates::linux_app::update(
            &target,
            appimage,
            &current,
            args.dry_run,
            args.background,
            args.require_dashboard_protocol,
        )
        .await;
    }
    let backend_running = !args.dry_run && updates::claim_install(&target).is_none();

    #[cfg(windows)]
    let desktop = matches!(target, UpdateTarget::Portable(_))
        && updates::current_channel().is_ok_and(updates::InstallChannel::has_release_channels);
    #[cfg(not(windows))]
    let desktop = false;

    #[cfg(windows)]
    let installed = installed_exe(&target)?;
    #[cfg(windows)]
    let staged = updates::windows::staged_dir(&installed);
    #[cfg(windows)]
    let swap = || updates::windows::swap_staged(&installed, &staged.join("orx.exe"));
    #[cfg(windows)]
    if desktop
        && !backend_running
        && !args.dry_run
        && updates::staged_release(&staged, &current).is_some()
    {
        let settled = updates::settle_stage(
            &target,
            &staged,
            None,
            &current,
            args.require_dashboard_protocol,
            |dir, required| {
                updates::check_required_dashboard_protocol(&dir.join("orx.exe"), &[], required)
            },
            swap,
        )?;
        if !matches!(settled, updates::Settled::Superseded) {
            return Ok(report(settled, &current, args.background));
        }
    }
    if backend_running && !desktop {
        return defer(&current, args.background).await;
    }

    let latest = if desktop {
        let Some(latest) = updates::fetch_latest_for_channel(Duration::from_secs(10)).await? else {
            if !args.background {
                println!("orx {current} is up to date.");
            }
            return Ok(Outcome::Done);
        };
        latest
    } else {
        account::updates::fetch_latest(Duration::from_secs(10)).await?
    };
    updates::record_checked_release(&latest);
    if !updates::release_available(&current, &latest.version, &latest.tag) {
        if !args.background {
            println!("orx {current} is up to date.");
        }
        return Ok(Outcome::Done);
    }

    if !latest.compatible {
        if !args.background {
            println!(
                "{}",
                account::updates::compatibility_wait_message(&latest.tag)
            );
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
    if desktop {
        let staged_already =
            updates::staged_release(&staged, &current).is_some_and(|(_, tag)| tag == latest.tag);
        let scratch = if staged_already {
            None
        } else {
            Some(stage_windows(&installed, &latest).await?)
        };
        let settled = updates::settle_stage(
            &target,
            &staged,
            scratch.as_deref(),
            &current,
            args.require_dashboard_protocol,
            |dir, required| {
                updates::check_required_dashboard_protocol(&dir.join("orx.exe"), &[], required)
            },
            swap,
        )?;
        return Ok(report(settled, &current, args.background));
    }

    #[cfg(windows)]
    let archive = fetch_windows_archive(&latest.tag).await?;
    #[cfg(not(windows))]
    let installer = account::updates::fetch_release_asset(
        &latest.tag,
        &format!("{}-installer.sh", account::updates::APP_NAME),
        Duration::from_secs(60),
    )
    .await?;

    updates::swap_locked(&target, |backend_running| {
        if backend_running {
            return Ok(deferred(&latest.version, &latest.tag, args.background));
        }
        if updates::installed_at_least(&current, &latest.version, &latest.tag) {
            return Ok(Outcome::Done);
        }
        #[cfg(windows)]
        updates::windows::install(&installed, &archive)?;
        #[cfg(not(windows))]
        run_installer(&target, &installer, args.background)?;
        finish(
            &target,
            &current,
            &latest.version,
            &latest.tag,
            args.background,
        )
    })
}

#[cfg(windows)]
fn report(settled: updates::Settled, current: &semver::Version, background: bool) -> Outcome {
    match settled {
        updates::Settled::Installed(version) => {
            if !background {
                println!("✓ Updated orx {current} → {version}.");
            }
            Outcome::Installed
        }
        updates::Settled::Deferred(version) => ready(&version, background),
        updates::Settled::Superseded => {
            if !background {
                println!("orx {current} is up to date.");
            }
            Outcome::Done
        }
    }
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
        println!("✓ Updated orx {current} → {version}.");
    }
    Ok(Outcome::Installed)
}

fn deferred(version: &semver::Version, tag: &str, background: bool) -> Outcome {
    updates::record_deferred(&version.to_string(), tag);
    ready(version, background)
}

fn ready(version: &semver::Version, background: bool) -> Outcome {
    if !background {
        println!(
            "orx {version} is ready. The running OpenResearch dashboard installs it when it restarts \
             (automatically once idle, or with Restart in the dashboard)."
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
                println!(
                    "{}",
                    account::updates::compatibility_wait_message(&latest.tag)
                );
            }
            return Ok(Outcome::Done);
        }
    }
    let Some(latest) =
        latest.filter(|latest| updates::release_available(current, &latest.version, &latest.tag))
    else {
        if !background {
            println!("orx {current} is up to date.");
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
    let mut cmd = system::process::command("sh");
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
    let status = status.map_err(|e| anyhow!("Could not run the installer: {e}"))?;
    if !status.success() {
        return Err(anyhow!(
            "The installer exited with {status}. The previous orx is untouched."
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
async fn stage_windows(
    installed: &std::path::Path,
    latest: &account::updates::LatestRelease,
) -> Result<std::path::PathBuf> {
    if account::updates::update_channel() == system::settings::ReleaseChannel::Canary {
        let asset = latest
            .canary_asset
            .as_ref()
            .ok_or_else(|| anyhow!("No desktop update is available yet."))?;
        let bytes = account::updates::fetch_release_asset(
            &latest.tag,
            &asset.asset,
            Duration::from_secs(600),
        )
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
    let name = format!("{}-x86_64-pc-windows-msvc.zip", account::updates::APP_NAME);
    let archive =
        account::updates::fetch_release_asset(tag, &name, Duration::from_secs(600)).await?;
    let checksum = account::updates::fetch_release_asset(
        tag,
        &format!("{name}.sha256"),
        Duration::from_secs(60),
    )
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
