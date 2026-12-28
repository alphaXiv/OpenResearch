//! Self-update plumbing shared by `orx version`, `orx update`, and the
//! outdated-version warning shown on every command.
//!
//! Latest-version discovery deliberately avoids the GitHub REST API: its
//! unauthenticated limit is 60 requests/hour *per IP*, which is routinely
//! exhausted on the datacenter/NAT addresses agents run from. Instead we fetch
//! the `dist-manifest.json` asset that cargo-dist uploads to every release via
//! the documented `releases/latest/download/<asset>` permalink — a plain CDN
//! redirect with no API rate limit.
//!
//! The cargo-dist shell installer writes an install receipt to
//! `${XDG_CONFIG_HOME:-~/.config}/openresearch-cli/openresearch-cli-receipt.json`
//! (its PowerShell twin: `%LOCALAPPDATA%\openresearch-cli\` on Windows).
//! That receipt is the only thing distinguishing an installer-managed binary
//! from a `cargo install` one (both live at `~/.cargo/bin/orx` because
//! dist-workspace.toml sets `install-path = "CARGO_HOME"`), so `orx update`
//! refuses to touch the binary unless the receipt matches it.

use std::collections::HashMap;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use semver::Version;
use serde::{Deserialize, Serialize};

use account::updates::{
    current_build_id, current_version, desktop_release_available, fetch_changes, fetch_latest,
    is_outdated, release_is_compatible, valid_desktop_tag, Changes, LatestRelease, APP_NAME,
    REPO_URL,
};
use system::error::{anyhow, Result};
use system::settings::ReleaseChannel;

#[cfg(target_os = "linux")]
pub mod linux_app;
pub mod macos_app;
#[cfg(windows)]
pub(crate) mod windows;

const CHECK_TTL: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Debug, Deserialize)]
pub struct Receipt {
    pub install_prefix: String,
    pub version: String,
    #[serde(default)]
    #[cfg(not(windows))]
    pub modify_path: bool,
}

pub fn receipt_path() -> PathBuf {
    // Through `shell_env`, like `config::config_dir()`: in macOS app mode the
    // user's real XDG_CONFIG_HOME lives only in this process.
    let base = system::paths::env_path("XDG_CONFIG_HOME").unwrap_or_else(|| {
        #[cfg(windows)]
        if let Some(local) = system::paths::env_path("LOCALAPPDATA") {
            return local;
        }
        system::paths::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".config")
    });
    base.join(APP_NAME).join(format!("{APP_NAME}-receipt.json"))
}

pub fn load_receipt() -> Result<Option<Receipt>> {
    let path = receipt_path();
    let raw = match std::fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(anyhow!("Could not read {}: {}", path.display(), e)),
    };
    let receipt: Receipt = serde_json::from_str(&raw)
        .map_err(|e| anyhow!("Install receipt at {} is malformed: {}", path.display(), e))?;
    Ok(Some(receipt))
}

pub fn exe_matches_prefix(exe: &Path, prefix: &Path) -> bool {
    let Some(dir) = exe.parent() else {
        return false;
    };
    let dir = if dir.file_name() == Some(std::ffi::OsStr::new("bin")) {
        dir.parent().unwrap_or(dir)
    } else {
        dir
    };
    dir == prefix
}

#[derive(Debug)]
pub enum InstallChannel {
    Installer {
        receipt: Receipt,
        prefix: PathBuf,
    },
    AppBundle(PathBuf),
    #[cfg(target_os = "linux")]
    AppImage(PathBuf),
    Portable(PathBuf),
    Cargo,
    Homebrew,
    Nix,
    Unknown,
}

impl InstallChannel {
    pub fn as_str(&self) -> &'static str {
        match self {
            InstallChannel::Installer { .. } => "installer",
            InstallChannel::AppBundle(_) => "app-bundle",
            #[cfg(target_os = "linux")]
            InstallChannel::AppImage(_) => "appimage",
            InstallChannel::Portable(_) => "portable",
            InstallChannel::Cargo => "cargo",
            InstallChannel::Homebrew => "homebrew",
            InstallChannel::Nix => "nix",
            InstallChannel::Unknown => "unknown",
        }
    }

    pub fn self_updates(&self) -> bool {
        match self {
            InstallChannel::Installer { .. }
            | InstallChannel::AppBundle(_)
            | InstallChannel::Portable(_) => true,
            #[cfg(target_os = "linux")]
            InstallChannel::AppImage(_) => true,
            _ => false,
        }
    }

    pub fn has_release_channels(&self) -> bool {
        match self {
            InstallChannel::AppBundle(_) => true,
            #[cfg(target_os = "linux")]
            InstallChannel::AppImage(_) => true,
            #[cfg(windows)]
            InstallChannel::Portable(dir) => dir.join("OpenResearch.exe").is_file(),
            _ => false,
        }
    }
}

#[cfg(target_os = "linux")]
fn appimage_file(
    exe: &Path,
    appdir: Option<&std::ffi::OsStr>,
    appimage: Option<&std::ffi::OsStr>,
) -> Option<PathBuf> {
    let appimage = appimage?;
    system::paths::in_appimage_mount(exe, appdir).then(|| PathBuf::from(appimage))
}

#[cfg(all(desktop_app, target_os = "linux"))]
pub fn running_appimage() -> Option<PathBuf> {
    appimage_file(
        &current_exe().ok()?,
        std::env::var_os("APPDIR").as_deref(),
        std::env::var_os("APPIMAGE").as_deref(),
    )
}

pub fn detect_channel(exe: &Path) -> Result<InstallChannel> {
    match system::paths::app_install(exe) {
        Some(system::paths::AppInstall::Bundle(root)) => {
            return Ok(InstallChannel::AppBundle(root))
        }
        Some(system::paths::AppInstall::Portable(dir)) => return Ok(InstallChannel::Portable(dir)),
        None => {}
    }
    #[cfg(target_os = "linux")]
    if let Some(file) = appimage_file(
        exe,
        std::env::var_os("APPDIR").as_deref(),
        std::env::var_os("APPIMAGE").as_deref(),
    ) {
        return Ok(InstallChannel::AppImage(file));
    }
    let exe_str = exe.to_string_lossy();
    if exe_str.starts_with("/nix/store/") {
        return Ok(InstallChannel::Nix);
    }
    if exe_str.starts_with("/opt/homebrew/") || exe_str.contains("/Cellar/") {
        return Ok(InstallChannel::Homebrew);
    }
    if let Some(receipt) = load_receipt()? {
        let prefix = PathBuf::from(&receipt.install_prefix);
        let prefix = system::paths::canonicalize(&prefix).unwrap_or(prefix);
        #[cfg(windows)]
        if let Some(dir) = portable_outside_prefix(exe, &prefix) {
            return Ok(InstallChannel::Portable(dir));
        }
        return Ok(InstallChannel::Installer { receipt, prefix });
    }
    if exe.parent().is_some_and(|dir| dir.ends_with(".cargo/bin")) {
        return Ok(InstallChannel::Cargo);
    }
    #[cfg(windows)]
    if let Some(dir) = system::paths::portable_dir(exe) {
        return Ok(InstallChannel::Portable(dir));
    }
    Ok(InstallChannel::Unknown)
}

#[cfg(windows)]
fn portable_outside_prefix(exe: &Path, prefix: &Path) -> Option<PathBuf> {
    if exe_matches_prefix(exe, prefix) {
        return None;
    }
    system::paths::portable_dir(exe)
}

#[cfg(windows)]
/// Where a replaced Windows binary is parked: `orx.exe.<id>.old` beside it. The
/// id is fresh per update, so a server still mapping the last one never blocks
/// the next; [`remove_retired_exes`] sweeps them all.
fn retired_path(exe: &Path) -> PathBuf {
    let mut retired = exe.as_os_str().to_owned();
    retired.push(format!(".{}.old", uuid::Uuid::new_v4().simple()));
    PathBuf::from(retired)
}

#[cfg(windows)]
pub fn remove_retired_exes() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let (Some(dir), Some(name)) = (exe.parent(), exe.file_name()) else {
        return;
    };
    let prefix = format!("{}.", name.to_string_lossy());
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let file = entry.file_name();
        let file = file.to_string_lossy();
        if file.starts_with(&prefix) && file.ends_with(".old") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

pub fn await_replaced_parent() {
    #[cfg(windows)]
    if windows::await_replaced_parent() {
        remove_retired_exes();
    }
}

#[cfg(windows)]
fn rewrite_receipt_version(path: &Path, version: &str) -> Result<()> {
    let raw = std::fs::read_to_string(path)?;
    let mut receipt: serde_json::Value = serde_json::from_str(&raw)?;
    let Some(fields) = receipt.as_object_mut() else {
        return Err(anyhow!(
            "Install receipt at {} is not an object",
            path.display()
        ));
    };
    fields.insert("version".into(), serde_json::Value::String(version.into()));
    // Rename, not overwrite: a concurrent `orx` reading a half-written receipt
    // would classify itself as a corrupt install.
    let tmp = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4().simple()));
    std::fs::write(&tmp, serde_json::to_string(&receipt)?)?;
    if let Err(err) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err.into());
    }
    Ok(())
}

#[cfg(windows)]
pub fn record_receipt_version(version: &str) -> Result<()> {
    rewrite_receipt_version(&receipt_path(), version)
}

fn current_exe() -> Result<PathBuf> {
    system::paths::canonicalize(std::env::current_exe()?)
        .map_err(|e| anyhow!("Could not resolve the running executable: {e}"))
}

pub fn current_channel() -> Result<&'static InstallChannel> {
    static CHANNEL: OnceLock<InstallChannel> = OnceLock::new();
    if let Some(channel) = CHANNEL.get() {
        return Ok(channel);
    }
    let channel = detect_channel(&current_exe()?)?;
    Ok(CHANNEL.get_or_init(|| channel))
}

fn auto_update_enabled() -> bool {
    match system::settings::read() {
        Ok(settings) => settings.auto_update(),
        Err(error) => {
            eprintln!("orx: not updating automatically: {error:#}");
            false
        }
    }
}

pub fn auto_update_eligible() -> bool {
    !opted_out()
        && auto_update_enabled()
        && current_channel()
            .map(InstallChannel::self_updates)
            .unwrap_or(false)
}

const INSTALL_HINT: &str = if cfg!(windows) {
    "powershell -ExecutionPolicy Bypass -c \"irm \
https://github.com/alphaXiv/OpenResearch/releases/latest/download/openresearch-cli-installer.ps1 | iex\""
} else {
    "curl --proto '=https' --tlsv1.2 -LsSf \
https://github.com/alphaXiv/OpenResearch/releases/latest/download/openresearch-cli-installer.sh | sh"
};

fn probe_writable(dir: &Path) -> std::io::Result<()> {
    let probe = dir.join(format!(".orx-update-probe-{}", uuid::Uuid::new_v4()));
    std::fs::File::create(&probe)?;
    let _ = std::fs::remove_file(&probe);
    Ok(())
}

pub(crate) enum Outcome {
    Installed,
    Done,
    Deferred,
}

pub enum UpdateTarget {
    Installer(Receipt),
    AppBundle(PathBuf),
    #[cfg(target_os = "linux")]
    AppImage(PathBuf),
    Portable(PathBuf),
}

pub fn preflight(force: bool) -> Result<UpdateTarget> {
    let exe = current_exe()?;
    let channel = detect_channel(&exe)?;
    let (receipt, prefix) = match channel {
        InstallChannel::AppBundle(root) => return Ok(UpdateTarget::AppBundle(root)),
        #[cfg(target_os = "linux")]
        InstallChannel::AppImage(file) => return Ok(UpdateTarget::AppImage(file)),
        InstallChannel::Portable(dir) => {
            probe_writable(&dir).map_err(|e| {
                anyhow!(
                    "No write permission for {} ({}). Move orx.exe somewhere you can write to.",
                    dir.display(),
                    e
                )
            })?;
            return Ok(UpdateTarget::Portable(dir));
        }
        InstallChannel::Nix => {
            return Err(anyhow!(
                "This orx is managed by Nix ({}). Update it through your Nix configuration.",
                exe.display()
            ))
        }
        InstallChannel::Homebrew => {
            return Err(anyhow!(
                "This orx looks Homebrew-managed ({}). Update it with `brew upgrade`.",
                exe.display()
            ))
        }
        InstallChannel::Cargo | InstallChannel::Unknown => {
            return Err(anyhow!(
                "orx was not installed by the installer script (no receipt at {}),\n\
                 so `orx update` won't touch it. Update it the way it was installed:\n\
                 - cargo: cargo install --path crates/orx (or your original cargo install invocation)\n\
                 - or reinstall with the installer: {}",
                receipt_path().display(),
                INSTALL_HINT
            ))
        }
        InstallChannel::Installer { receipt, prefix } => (receipt, prefix),
    };

    if !exe_matches_prefix(&exe, &prefix) && !force {
        return Err(anyhow!(
            "The running orx is at {} but the installer's receipt says it installed to {}.\n\
             Are multiple copies of orx installed? Pass --force to update the receipt's copy anyway.",
            exe.display(),
            prefix.display()
        ));
    }
    let current = current_version();
    if receipt.version != current.to_string() && !force {
        return Err(anyhow!(
            "The running orx is {} but the install receipt records {} — something other than\n\
             the installer (likely `cargo install`) overwrote {}. Updating would clobber it.\n\
             Pass --force to proceed anyway.",
            current,
            receipt.version,
            exe.display()
        ));
    }

    if let Some(bin_dir) = exe.parent() {
        probe_writable(bin_dir).map_err(|e| {
            anyhow!(
                "No write permission for {} ({}). If orx was installed with sudo,\n\
                 update it the same way or reinstall per-user.",
                bin_dir.display(),
                e
            )
        })?;
    }

    Ok(UpdateTarget::Installer(receipt))
}

const ATTEMPT_BACKOFF_MIN: Duration = Duration::from_secs(60 * 60);
const ATTEMPT_BACKOFF_MAX: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Debug, Default, Serialize, Deserialize)]
struct CheckCache {
    checked_at: u64,
    latest: String,
    #[serde(default)]
    latest_tag: String,
    #[serde(default)]
    attempted_at: u64,
    #[serde(default)]
    failures: u32,
    #[serde(default)]
    installed_version: String,
    #[serde(default)]
    installed_tag: String,
    #[serde(default)]
    deferred_version: String,
    #[serde(default)]
    deferred_tag: String,
    #[serde(default)]
    compatible_releases: HashMap<String, String>,
    #[serde(default)]
    changes: HashMap<String, Changes>,
    /// Fields from a newer orx, kept across this version's saves.
    #[serde(flatten)]
    unknown: serde_json::Map<String, serde_json::Value>,
}

fn compatible_with_current(cache: &CheckCache, tag: &str) -> bool {
    release_compatibility(
        cache,
        tag,
        option_env!("ORX_DESKTOP_CANARY_TAG"),
        option_env!("ORX_DESKTOP_CANARY_SHA"),
        &format!("v{}", current_version()),
    )
}

fn release_compatibility(
    cache: &CheckCache,
    tag: &str,
    running_canary: Option<&str>,
    commit: Option<&str>,
    running_stable_tag: &str,
) -> bool {
    let proof = cache.compatible_releases.get(tag).map(String::as_str);
    match (running_canary, tag.starts_with("canary-")) {
        (None, true) => proof == Some(running_stable_tag),
        (Some(_), _) => commit.is_some_and(|sha| proof == Some(sha)),
        (None, false) => true,
    }
}

fn cache_checked_release(cache: &mut CheckCache, latest: &LatestRelease, identity: Option<&str>) {
    cache.checked_at = now_unix();
    cache.latest = latest.version.to_string();
    cache.latest_tag = latest.tag.clone();
    cache
        .compatible_releases
        .retain(|_, proof| Some(proof.as_str()) == identity);
    if latest.compatible {
        if let Some(identity) = identity {
            cache
                .compatible_releases
                .insert(latest.tag.clone(), identity.to_string());
        }
    } else if latest.tag != cache.installed_tag && latest.tag != cache.deferred_tag {
        cache.compatible_releases.remove(&latest.tag);
    }
}

fn current_changes(cache: &CheckCache) -> Option<Changes> {
    match option_env!("ORX_DESKTOP_CANARY_CHANGES") {
        Some(json) => serde_json::from_str(json).ok(),
        None => cache
            .changes
            .get(&format!("v{}", current_version()))
            .copied(),
    }
}

pub async fn refresh_changes() {
    if opted_out() {
        return;
    }
    let channel = account::updates::update_channel();
    let Some(cache) = read_cache() else {
        return;
    };
    let mut tags = vec![
        cache.latest_tag.clone(),
        cache.installed_tag.clone(),
        cache.deferred_tag.clone(),
    ];
    if option_env!("ORX_DESKTOP_CANARY_CHANGES").is_none() {
        tags.push(format!("v{}", current_version()));
    }
    tags.retain(|tag| !tag.is_empty());
    tags.sort();
    tags.dedup();
    let mut fetched = HashMap::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        for tag in tags.iter().filter(|tag| !cache.changes.contains_key(*tag)) {
            if let Ok(Some(changes)) = fetch_changes(tag, Duration::from_secs(5)).await {
                fetched.insert(tag.clone(), changes);
            }
        }
    })
    .await;
    if fetched.is_empty() {
        return;
    }
    mutate_cache_for(channel, |cache| {
        cache.changes.extend(fetched);
        cache.changes.retain(|tag, _| tags.contains(tag));
    });
}

pub(crate) fn record_checked_release(latest: &LatestRelease) {
    record_checked_release_for(latest, account::updates::update_channel());
}

fn record_checked_release_for(latest: &LatestRelease, channel: ReleaseChannel) {
    let stable_tag = format!("v{}", current_version());
    let identity = if option_env!("ORX_DESKTOP_CANARY_TAG").is_some() {
        option_env!("ORX_DESKTOP_CANARY_SHA")
    } else if latest.tag.starts_with("canary-") {
        Some(stable_tag.as_str())
    } else {
        None
    };
    mutate_cache_for(channel, |cache| {
        cache_checked_release(cache, latest, identity)
    });
}

fn cache_path() -> PathBuf {
    cache_path_for(account::updates::update_channel())
}

fn cache_path_for(release_channel: ReleaseChannel) -> PathBuf {
    // Per channel. The macOS app and a script-installed CLI share a config dir
    // but track different release trains, so one file would have each install
    // reading the other's `latest` (suppressing a real update) and the other's
    // `installed_version` — which is a restart banner for a bundle that was
    // never touched, and the one symptom here that does not self-heal.
    let install = current_channel().ok();
    let desktop = install.is_some_and(InstallChannel::has_release_channels);
    let channel = match install.map(InstallChannel::as_str) {
        Some("portable") if desktop => "windows-app",
        Some(channel) => channel,
        None => "unknown",
    };
    let suffix = if desktop && release_channel == ReleaseChannel::Canary {
        "-canary"
    } else {
        ""
    };
    system::paths::config_dir().join(format!("update-check-{channel}{suffix}.json"))
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn legacy_cache_path() -> PathBuf {
    system::paths::config_dir().join("update-check.json")
}

fn read_cache() -> Option<CheckCache> {
    read_cache_from(&cache_path(), &legacy_cache_path())
}

fn read_cache_from(path: &Path, legacy: &Path) -> Option<CheckCache> {
    let raw = std::fs::read_to_string(path)
        .or_else(|_| std::fs::read_to_string(legacy))
        .ok()?;
    serde_json::from_str(&raw).ok()
}

pub fn record_attempt(succeeded: bool) {
    mutate_cache(|cache| {
        cache.attempted_at = now_unix();
        cache.failures = if succeeded {
            0
        } else {
            cache.failures.saturating_add(1)
        };
    });
}

/// Note that an updater was already running, damping the spawn storm without
/// touching `failures`. Recording this as a *success* would reset the counter
/// the real updater is about to increment — and losing that race is most likely
/// precisely when the holder is slow because it is failing.
pub fn record_installed(version: &str, tag: &str) {
    mutate_cache(|cache| {
        cache.checked_at = now_unix();
        cache.latest = version.to_string();
        cache.latest_tag = tag.to_string();
        cache.installed_version = version.to_string();
        cache.installed_tag = tag.to_string();
        cache.deferred_version.clear();
        cache.deferred_tag.clear();
    });
}

pub fn updater_lock_path() -> PathBuf {
    let channel = current_channel()
        .map(InstallChannel::as_str)
        .unwrap_or("unknown");
    system::paths::config_dir().join(format!("update-{channel}.lock"))
}

static UPDATER: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub fn updater_running() -> bool {
    UPDATER.try_lock().is_err()
}

pub fn failure_count() -> u32 {
    read_cache().map_or(0, |cache| cache.failures)
}

pub fn record_deferred(version: &str, tag: &str) {
    mutate_cache(|cache| {
        cache.attempted_at = now_unix();
        cache.checked_at = now_unix();
        cache.latest = version.to_string();
        cache.latest_tag = tag.to_string();
        cache.deferred_version = version.to_string();
        cache.deferred_tag = tag.to_string();
    });
}

const STAGED_RELEASE: &str = "release";

pub(crate) fn write_staged_release(stage: &Path, version: &Version, tag: &str) -> Result<()> {
    let path = stage.join(STAGED_RELEASE);
    std::fs::write(&path, format!("{version}\n{tag}"))
        .map_err(|e| anyhow!("Could not write {}: {}", path.display(), e))
}

pub(crate) fn staged_release(stage: &Path, current: &Version) -> Option<(Version, String)> {
    staged_release_in(
        stage,
        &read_cache().unwrap_or_default(),
        current,
        account::updates::update_channel(),
    )
}

fn staged_release_in(
    stage: &Path,
    cache: &CheckCache,
    current: &Version,
    channel: ReleaseChannel,
) -> Option<(Version, String)> {
    let raw = std::fs::read_to_string(stage.join(STAGED_RELEASE)).ok()?;
    let (version, tag) = raw.split_once('\n')?;
    let version = Version::parse(version).ok()?;
    (valid_desktop_tag(channel, tag)
        && release_available(current, &version, tag)
        && compatible_with_current(cache, tag))
    .then(|| (version, tag.to_string()))
}

fn desktop_install_pending(
    cache: &CheckCache,
    current: &Version,
    running: Option<&str>,
    commit: Option<&str>,
) -> bool {
    Version::parse(&cache.installed_version).is_ok_and(|version| {
        desktop_release_available(current, &version, running, &cache.installed_tag)
            && release_compatibility(
                cache,
                &cache.installed_tag,
                running,
                commit,
                &format!("v{current}"),
            )
    })
}

pub(crate) fn channel_change_blocked_by_installed() -> bool {
    read_cache().is_some_and(|cache| {
        desktop_install_pending(
            &cache,
            &current_version(),
            option_env!("ORX_DESKTOP_CANARY_TAG"),
            option_env!("ORX_DESKTOP_CANARY_SHA"),
        )
    })
}

pub(crate) fn clear_deferred_update() {
    mutate_cache(|cache| {
        cache.deferred_version.clear();
        cache.deferred_tag.clear();
    });
}

fn attempt_backoff(failures: u32) -> Duration {
    ATTEMPT_BACKOFF_MIN
        .saturating_mul(1 << failures.min(31))
        .min(ATTEMPT_BACKOFF_MAX)
}

fn attempt_due(cache: Option<&CheckCache>) -> bool {
    let Some(cache) = cache else {
        return true;
    };
    now_unix().saturating_sub(cache.attempted_at) >= attempt_backoff(cache.failures).as_secs()
}

fn spawn_background_update() {
    let Ok(in_flight) = UPDATER.try_lock() else {
        return;
    };
    let Ok(mut cmd) = updater_command() else {
        return;
    };
    cmd.stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    if let Ok(mut child) = cmd.spawn() {
        tokio::spawn(async move {
            let _in_flight = in_flight;
            let _ = child.wait().await;
        });
    }
}

fn updater_command() -> Result<tokio::process::Command> {
    let mut cmd = system::process::tokio_command(system::paths::spawnable_exe()?);
    cmd.args(["update", "--background"]);
    // Own process group, so a Ctrl-C — or an agent killing the group it spawned
    // `orx` in — can't land between the two renames that swap the binary.
    #[cfg(unix)]
    cmd.process_group(0);
    #[cfg(windows)]
    cmd.creation_flags(
        windows_sys::Win32::System::Threading::CREATE_NEW_PROCESS_GROUP
            | windows_sys::Win32::System::Threading::CREATE_NO_WINDOW,
    );
    Ok(cmd)
}

fn mutate_cache(f: impl FnOnce(&mut CheckCache)) {
    mutate_cache_for(account::updates::update_channel(), f);
}

fn mutate_cache_for(channel: ReleaseChannel, f: impl FnOnce(&mut CheckCache)) {
    mutate_cache_at(&cache_path_for(channel), &legacy_cache_path(), f);
}

fn mutate_cache_at(path: &Path, legacy: &Path, f: impl FnOnce(&mut CheckCache)) {
    let Some(parent) = path.parent() else {
        return;
    };
    let _ = std::fs::create_dir_all(parent);
    let Ok(lock) = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path.with_extension("lock"))
    else {
        return;
    };
    if lock.lock().is_err() {
        return;
    }
    let _lock = system::lock::FileLock::new(lock);
    let mut cache = read_cache_from(path, legacy).unwrap_or_default();
    f(&mut cache);
    let Ok(body) = serde_json::to_string(&cache) else {
        return;
    };
    let tmp = parent.join(format!(".update-check.{}.tmp", uuid::Uuid::new_v4()));
    if std::fs::write(&tmp, body).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return;
    }
    if std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return;
    }
    let _ = std::fs::remove_file(legacy);
}

pub fn periodic_check_interval() -> Duration {
    let team = crate::config::linear_bug_reports().unwrap_or_else(|error| {
        eprintln!("orx up: {error:#}; checking for updates on the channel's schedule");
        false
    });
    let minutes = if team {
        30
    } else if account::updates::update_channel() == ReleaseChannel::Canary {
        3 * 60
    } else {
        6 * 60
    };
    Duration::from_secs(minutes * 60)
}

#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStatus {
    pub current: String,
    pub latest: Option<String>,
    pub latest_tag: Option<String>,
    #[schemars(extend("enum" = ["installer", "app-bundle", "appimage", "portable", "cargo", "homebrew", "nix", "unknown"]))]
    pub channel: &'static str,
    pub release_channel: ReleaseChannel,
    pub release_channels_available: bool,
    pub waiting_for_stable: bool,
    pub waiting_for_canary: bool,
    pub self_updates: bool,
    pub auto_update: bool,
    pub env_disabled: bool,
    pub update_available: bool,
    pub changes: Option<Changes>,
    pub installed_version: Option<String>,
    pub installed_tag: Option<String>,
    pub restart_required: bool,
    pub can_restart: bool,
    pub instance: &'static str,
    pub build: &'static str,
    pub dashboard_protocol: u32,
}

fn restart_target<'a>(cache: &'a CheckCache, current: &Version) -> Option<(Version, &'a str)> {
    [
        (&cache.installed_version, &cache.installed_tag),
        (&cache.deferred_version, &cache.deferred_tag),
    ]
    .into_iter()
    .filter_map(|(version, tag)| Some((Version::parse(version).ok()?, tag.as_str())))
    .find(|(version, tag)| {
        release_available(current, version, tag) && compatible_with_current(cache, tag)
    })
}

pub fn status() -> UpdateStatus {
    let current = current_version();
    let cache = read_cache();
    let channel = current_channel().ok();
    let latest = cache.as_ref().and_then(|c| Version::parse(&c.latest).ok());
    let restart_target = cache.as_ref().and_then(|c| restart_target(c, &current));
    let desktop = channel.is_some_and(InstallChannel::has_release_channels);
    let changes = cache.as_ref().and_then(|cache| {
        let target = restart_target
            .as_ref()
            .map_or(cache.latest_tag.as_str(), |(_, tag)| *tag);
        cache.changes.get(target)?.since(current_changes(cache)?)
    });
    UpdateStatus {
        changes,
        waiting_for_stable: desktop
            && option_env!("ORX_DESKTOP_CANARY_TAG").is_some()
            && account::updates::update_channel() == ReleaseChannel::Stable
            && !cache
                .as_ref()
                .is_some_and(|cache| compatible_with_current(cache, &cache.latest_tag)),
        waiting_for_canary: desktop
            && account::updates::update_channel() == ReleaseChannel::Canary
            && cache.as_ref().is_some_and(|cache| {
                cache.latest_tag.starts_with("canary-")
                    && Version::parse(&cache.latest).is_ok_and(|version| {
                        release_available(&current, &version, &cache.latest_tag)
                    })
                    && !compatible_with_current(cache, &cache.latest_tag)
            }),
        update_available: latest.as_ref().is_some_and(|latest| {
            cache
                .as_ref()
                .is_some_and(|cache| compatible_with_current(cache, &cache.latest_tag))
                && release_available(
                    &current,
                    latest,
                    cache.as_ref().map_or("", |c| &c.latest_tag),
                )
        }),
        restart_required: restart_target.is_some(),
        can_restart: true,
        instance: instance_id(),
        build: current_build_id(),
        dashboard_protocol: remote_app::gateway::DASHBOARD_PROTOCOL,
        installed_tag: restart_target
            .as_ref()
            .and_then(|(_, tag)| (!tag.is_empty()).then(|| tag.to_string())),
        installed_version: restart_target.map(|(version, tag)| {
            if tag.starts_with("canary-") {
                tag.to_string()
            } else {
                version.to_string()
            }
        }),
        latest_tag: latest
            .as_ref()
            .and(cache.as_ref())
            .and_then(|c| (!c.latest_tag.is_empty()).then(|| c.latest_tag.clone())),
        latest: latest.map(|v| {
            let tag = cache.as_ref().map_or("", |c| c.latest_tag.as_str());
            if tag.starts_with("canary-") {
                tag.to_string()
            } else {
                v.to_string()
            }
        }),
        channel: channel.map(InstallChannel::as_str).unwrap_or("unknown"),
        release_channel: account::updates::update_channel(),
        release_channels_available: desktop,
        self_updates: channel.map(InstallChannel::self_updates).unwrap_or(false),
        auto_update: !opted_out() && auto_update_enabled(),
        env_disabled: opted_out(),
        current: if desktop {
            current_build_id().to_string()
        } else {
            current.to_string()
        },
    }
}

pub async fn updated_exe_on_disk() -> bool {
    // This process runs from the AppImage's mount, but the updater renames a new
    // `.AppImage` over the file, so ask whether that file was replaced instead.
    #[cfg(all(desktop_app, target_os = "linux"))]
    if let Some(appimage) = running_appimage() {
        return STARTUP_APPIMAGE
            .get()
            .copied()
            .flatten()
            .is_some_and(|start| file_identity(&appimage) != Some(start));
    }
    let Ok(exe) = system::paths::spawnable_exe() else {
        return false;
    };
    if current_channel().is_ok_and(InstallChannel::has_release_channels) {
        let Ok(out) = system::process::tokio_command(exe)
            .args(["--no-telemetry", "version", "--build-id"])
            .output()
            .await
        else {
            return false;
        };
        let on_disk = String::from_utf8_lossy(&out.stdout);
        return out.status.success()
            && !on_disk.trim().is_empty()
            && on_disk.trim() != current_build_id();
    }
    let Ok(out) = system::process::tokio_command(exe)
        .arg("--version")
        .output()
        .await
    else {
        return false;
    };
    String::from_utf8_lossy(&out.stdout)
        .trim()
        .strip_prefix("orx ")
        .and_then(|v| Version::parse(v).ok())
        .is_some_and(|on_disk| is_outdated(&current_version(), &on_disk))
}

#[cfg(all(desktop_app, target_os = "linux"))]
static STARTUP_APPIMAGE: OnceLock<Option<(u64, u64)>> = OnceLock::new();

pub fn note_startup_image() {
    #[cfg(all(desktop_app, target_os = "linux"))]
    STARTUP_APPIMAGE.get_or_init(|| running_appimage().as_deref().and_then(file_identity));
}

#[cfg(all(desktop_app, target_os = "linux"))]
fn file_identity(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path)
        .ok()
        .map(|meta| (meta.dev(), meta.ino()))
}

pub fn deferred_update_due() -> bool {
    let current = current_version();
    read_cache().is_some_and(|cache| {
        Version::parse(&cache.deferred_version).is_ok_and(|v| {
            compatible_with_current(&cache, &cache.deferred_tag)
                && release_available(&current, &v, &cache.deferred_tag)
        }) && (cache.failures == 0 || attempt_due(Some(&cache)))
    }) && !updater_running()
}

pub fn backend_lock_path() -> Option<PathBuf> {
    let target = match current_channel().ok()? {
        InstallChannel::AppBundle(root) => root.clone(),
        #[cfg(target_os = "linux")]
        InstallChannel::AppImage(root) => root.clone(),
        _ => current_exe().ok()?,
    };
    Some(target.parent()?.join(BACKEND_LOCK))
}

const BACKEND_LOCK: &str = ".orx-backend.lock";

fn target_lock_path(target: &UpdateTarget) -> Option<PathBuf> {
    let dir = match target {
        UpdateTarget::Installer(receipt) => {
            let prefix = PathBuf::from(&receipt.install_prefix);
            let bin = prefix.join("bin");
            if bin.is_dir() {
                bin
            } else {
                prefix
            }
        }
        UpdateTarget::AppBundle(file) => file.parent()?.into(),
        #[cfg(target_os = "linux")]
        UpdateTarget::AppImage(file) => file.parent()?.into(),
        UpdateTarget::Portable(dir) => dir.clone(),
    };
    Some(dir.join(BACKEND_LOCK))
}

fn open_lock(path: Option<PathBuf>) -> Option<std::fs::File> {
    std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path?)
        .ok()
}

pub struct BackendLock {
    _file: system::lock::FileLock,
}

impl BackendLock {
    pub fn acquire(path: Option<PathBuf>) -> Option<Self> {
        let file = open_lock(path)?;
        file.lock_shared().ok()?;
        Some(Self {
            _file: system::lock::FileLock::new(file),
        })
    }
}

pub struct InstallClaim {
    _file: Option<system::lock::FileLock>,
}

pub fn claim_install(target: &UpdateTarget) -> Option<InstallClaim> {
    let Some(file) = open_lock(target_lock_path(target)) else {
        return Some(InstallClaim { _file: None });
    };
    match file.try_lock() {
        Ok(()) => Some(InstallClaim {
            _file: Some(system::lock::FileLock::new(file)),
        }),
        Err(std::fs::TryLockError::WouldBlock) => None,
        Err(std::fs::TryLockError::Error(_)) => Some(InstallClaim { _file: None }),
    }
}

pub(crate) fn swap_locked<T>(
    target: &UpdateTarget,
    step: impl FnOnce(bool) -> Result<T>,
) -> Result<T> {
    let path = updater_lock_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| anyhow!("Could not create {}: {e}", parent.display()))?;
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|e| anyhow!("Could not open {}: {e}", path.display()))?;
    file.lock()
        .map_err(|e| anyhow!("Could not lock {}: {e}", path.display()))?;
    let _lock = system::lock::FileLock::new(file);

    let claim = claim_install(target);
    step(claim.is_none())
}

pub(crate) enum Settled {
    Installed(Version),
    Deferred(Version),
    Superseded,
}

pub(crate) const PROTOCOL_PIN_NONCE_ENV: &str = "ORX_PROTOCOL_PIN_NONCE";

#[derive(Serialize, Deserialize)]
struct PinnedProtocol {
    protocol: u32,
    until: u64,
    nonce: String,
}

fn current_install_key() -> Option<PathBuf> {
    match current_channel().ok()? {
        InstallChannel::AppBundle(root) => Some(root.clone()),
        #[cfg(target_os = "linux")]
        InstallChannel::AppImage(root) => Some(root.clone()),
        InstallChannel::Portable(dir) => Some(dir.clone()),
        _ => current_exe().ok(),
    }
}

fn target_install_key(target: &UpdateTarget) -> Option<PathBuf> {
    match target {
        UpdateTarget::AppBundle(file) => Some(file.clone()),
        #[cfg(target_os = "linux")]
        UpdateTarget::AppImage(file) => Some(file.clone()),
        UpdateTarget::Portable(dir) => Some(dir.clone()),
        UpdateTarget::Installer(receipt) => {
            let prefix = PathBuf::from(&receipt.install_prefix);
            let bin = prefix.join("bin");
            let dir = if bin.is_dir() { bin } else { prefix };
            Some(dir.join(if cfg!(windows) { "orx.exe" } else { "orx" }))
        }
    }
}

fn protocol_pin_path(install_key: &Path) -> PathBuf {
    use sha2::{Digest as _, Sha256};
    let normalized = match (install_key.parent(), install_key.file_name()) {
        (Some(parent), Some(name)) => system::paths::canonicalize(parent)
            .unwrap_or_else(|_| parent.to_path_buf())
            .join(name),
        _ => system::paths::canonicalize(install_key).unwrap_or_else(|_| install_key.to_path_buf()),
    };
    let digest = Sha256::digest(normalized.as_os_str().as_encoded_bytes());
    let mut hex = String::with_capacity(16);
    for byte in &digest[..8] {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    updater_lock_path().with_file_name(format!("required-protocol-{hex}.json"))
}

fn lock_protocol_pin() -> Result<system::lock::FileLock> {
    let path = updater_lock_path().with_file_name("required-protocol.lock");
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| anyhow!("Could not create {}: {error}", parent.display()))?;
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|error| anyhow!("Could not open {}: {error}", path.display()))?;
    file.lock()
        .map_err(|error| anyhow!("Could not lock {}: {error}", path.display()))?;
    Ok(system::lock::FileLock::new(file))
}

#[cfg(unix)]
pub(crate) fn pin_required_protocol(protocol: u32) -> Result<String> {
    let install_key = current_install_key().ok_or_else(|| {
        anyhow!("Could not locate the install path for this OpenResearch binary.")
    })?;
    let path = protocol_pin_path(&install_key);
    let _lock = lock_protocol_pin()?;
    let nonce = uuid::Uuid::new_v4().to_string();
    let body = serde_json::to_vec(&PinnedProtocol {
        protocol,
        until: now_unix().saturating_add(APPLY_NOW_TIMEOUT.as_secs() + 60),
        nonce: nonce.clone(),
    })?;
    system::paths::atomic_write_with_mode(&path, &body, Some(0o600))?;
    Ok(nonce)
}

pub(crate) fn clear_required_protocol_pin_for_nonce(nonce: &str) -> Result<()> {
    let install_key = current_install_key().ok_or_else(|| {
        anyhow!("Could not locate the install path for this OpenResearch binary.")
    })?;
    let path = protocol_pin_path(&install_key);
    let _lock = lock_protocol_pin()?;
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(anyhow!("Could not read {}: {error}", path.display()));
        }
    };
    let pin: PinnedProtocol = serde_json::from_slice(&bytes)
        .map_err(|error| anyhow!("Could not parse {}: {error}", path.display()))?;
    if pin.nonce == nonce {
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(anyhow!("Could not remove {}: {error}", path.display()));
            }
        }
    }
    Ok(())
}

pub(crate) fn clear_required_protocol_pin_from_env() {
    let Ok(nonce) = std::env::var(PROTOCOL_PIN_NONCE_ENV) else {
        return;
    };
    // SAFETY: Rust code reads the environment only through std, which locks it. This does not
    // cover a C library reading it on another thread at the same moment.
    unsafe { std::env::remove_var(PROTOCOL_PIN_NONCE_ENV) };
    if let Err(error) = clear_required_protocol_pin_for_nonce(&nonce) {
        eprintln!("orx up: could not clear required update protocol pin: {error:#}");
    }
}

fn active_required_protocol(target: &UpdateTarget) -> Option<u32> {
    let install_key = target_install_key(target)?;
    let path = protocol_pin_path(&install_key);
    let bytes = std::fs::read(&path).ok()?;
    let pin: PinnedProtocol = serde_json::from_slice(&bytes).ok()?;
    (pin.until >= now_unix()).then_some(pin.protocol)
}

const PROTOCOL_PROBE_TIMEOUT: Duration = Duration::from_secs(15);

pub(crate) fn check_required_dashboard_protocol(
    executable: &Path,
    prefix_args: &[&str],
    required: Option<u32>,
) -> Result<()> {
    let Some(required) = required else {
        return Ok(());
    };
    let mut child = system::process::command(executable)
        .args(prefix_args)
        .args(["--no-telemetry", "version", "--dashboard-protocol"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|error| {
            anyhow!(
                "Could not verify the dashboard protocol of {}: {error}. Nothing was installed.",
                executable.display()
            )
        })?;
    let stdout = child.stdout.take();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        use std::io::Read as _;
        let mut out = String::new();
        let result = match stdout {
            Some(mut pipe) => pipe.read_to_string(&mut out).map(|_| out),
            None => Ok(out),
        };
        let _ = tx.send(result);
    });
    let deadline = std::time::Instant::now() + PROTOCOL_PROBE_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if std::time::Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(anyhow!(
                    "Timed out verifying the dashboard protocol of {}. Nothing was installed.",
                    executable.display()
                ));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(anyhow!(
                    "Could not wait for {} while verifying its dashboard protocol: {error}. \
                     Nothing was installed.",
                    executable.display()
                ));
            }
        }
    };
    if !status.success() {
        return Err(anyhow!(
            "Could not verify the dashboard protocol of {}. Nothing was installed.",
            executable.display()
        ));
    }
    let remaining = deadline.saturating_duration_since(std::time::Instant::now());
    let stdout = match rx.recv_timeout(remaining) {
        Ok(Ok(stdout)) => stdout,
        Ok(Err(error)) => {
            return Err(anyhow!(
                "Could not read the dashboard protocol output of {}: {error}. Nothing was installed.",
                executable.display()
            ));
        }
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            return Err(anyhow!(
                "Timed out reading the dashboard protocol of {}. Nothing was installed.",
                executable.display()
            ));
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => String::new(),
    };
    let actual = stdout
        .lines()
        .find_map(|line| line.trim().strip_prefix("ORX_DASHBOARD_PROTOCOL="))
        .and_then(|value| value.parse::<u32>().ok())
        .ok_or_else(|| {
            anyhow!(
                "Could not read the dashboard protocol of {}. Nothing was installed.",
                executable.display()
            )
        })?;
    if actual != required {
        return Err(anyhow!(
            "The downloaded OpenResearch uses dashboard protocol {actual}, which does not match \
             the required protocol {required}. Nothing was installed."
        ));
    }
    Ok(())
}

pub(crate) fn settle_stage(
    target: &UpdateTarget,
    staged: &Path,
    scratch: Option<&Path>,
    current: &Version,
    required_protocol: Option<u32>,
    verify_staged: impl Fn(&Path, Option<u32>) -> Result<()>,
    install: impl FnOnce() -> Result<()>,
) -> Result<Settled> {
    let settled = swap_locked(target, |backend_running| {
        let required = required_protocol.or_else(|| active_required_protocol(target));
        if let Some(scratch) = scratch {
            verify_staged(scratch, required)?;
            publish_stage(scratch, staged, current)?;
        }

        let Some((version, tag)) = staged_release(staged, current) else {
            return Ok(Settled::Superseded);
        };
        if installed_at_least(current, &version, &tag) {
            let _ = std::fs::remove_dir_all(staged);
            return Ok(Settled::Superseded);
        }
        verify_staged(staged, required)?;
        if backend_running {
            record_deferred(&version.to_string(), &tag);
            return Ok(Settled::Deferred(version));
        }

        install()?;
        let _ = std::fs::remove_dir_all(staged);
        record_installed(&version.to_string(), &tag);
        Ok(Settled::Installed(version))
    });
    if let Some(scratch) = scratch {
        let _ = std::fs::remove_dir_all(scratch);
    }
    settled
}

fn publish_stage(scratch: &Path, staged: &Path, current: &Version) -> Result<()> {
    let Some((version, tag)) = staged_release(scratch, current) else {
        return Ok(());
    };
    let held = staged_release(staged, current);
    if held.is_some_and(|(held, held_tag)| !newer_release(&version, &tag, &held, &held_tag)) {
        return Ok(());
    }
    let _ = std::fs::remove_dir_all(staged);
    std::fs::rename(scratch, staged)
        .map_err(|e| anyhow!("Could not stage the update at {}: {e}", staged.display()))
}

pub(crate) fn installed_at_least(current: &Version, version: &Version, tag: &str) -> bool {
    let cache = read_cache().unwrap_or_default();
    Version::parse(&cache.installed_version).is_ok_and(|installed| {
        release_available(current, &installed, &cache.installed_tag)
            && !newer_release(version, tag, &installed, &cache.installed_tag)
    })
}

fn newer_release(version: &Version, tag: &str, than: &Version, than_tag: &str) -> bool {
    let running = than_tag.starts_with("canary-").then_some(than_tag);
    desktop_release_available(than, version, running, tag)
}

pub(crate) fn sweep_stale(dir: &Path, ours: impl Fn(&str) -> bool) {
    const MIN_AGE: Duration = Duration::from_secs(60 * 60);
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if !ours(&entry.file_name().to_string_lossy()) {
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

fn instance_id() -> &'static str {
    static ID: OnceLock<String> = OnceLock::new();
    ID.get_or_init(|| uuid::Uuid::new_v4().to_string())
}

#[cfg(desktop_app)]
pub const APP_RELAUNCH_PORT_ENV: &str = "ORX_APP_RELAUNCH_PORT";

#[cfg(unix)]
pub fn relaunch() -> std::io::Error {
    relaunch_with(None)
}

#[cfg(unix)]
pub fn relaunch_with(binary: Option<PathBuf>) -> std::io::Error {
    let args = relaunch_args(std::env::args_os().skip(1));
    if let Some(exe) = binary {
        let mut server = system::process::command(&exe);
        if exe
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.to_ascii_lowercase().ends_with(".appimage"))
        {
            system::shell_env::restore_host_gui_env(&mut server);
            server.arg("server");
        }
        return crate::commands::up::exec(server.args(args));
    }
    #[cfg(all(desktop_app, target_os = "linux"))]
    if let Some(appimage) = running_appimage() {
        let mut server = system::process::command(appimage);
        // Or the new AppRun would save this image's GTK settings as the session's.
        system::shell_env::restore_host_gui_env(&mut server);
        return crate::commands::up::exec(server.arg("server").args(args));
    }
    // Not the canonical helper: the launch path is what the installer swapped
    // under, and canonicalizing a replaced binary would pin the old inode.
    let Ok(exe) = system::paths::spawnable_exe() else {
        return std::io::Error::other("could not resolve the running executable");
    };
    crate::commands::up::exec(system::process::command(exe).args(args))
}

#[cfg(windows)]
pub fn relaunch() -> std::io::Error {
    windows::relaunch(relaunch_args(std::env::args_os().skip(1)))
}

fn relaunch_args(args: impl Iterator<Item = std::ffi::OsString>) -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> = args.collect();
    if !args.iter().any(|arg| arg == "--no-browser") {
        args.push("--no-browser".into());
    }
    args
}

pub async fn fetch_latest_for_channel(timeout: Duration) -> Result<Option<LatestRelease>> {
    #[cfg(windows)]
    let mut canary_asset = None;
    let candidate = match current_channel() {
        Ok(InstallChannel::AppBundle(_)) => macos_app::fetch_manifest(timeout)
            .await?
            .map(|m| (m.version, m.tag, m.ancestors)),
        #[cfg(target_os = "linux")]
        Ok(InstallChannel::AppImage(_)) => linux_app::fetch_manifest(timeout)
            .await?
            .map(|m| (m.version, m.tag, m.ancestors)),
        #[cfg(windows)]
        Ok(channel) if channel.has_release_channels() => {
            if account::updates::update_channel() == ReleaseChannel::Canary {
                windows::fetch_manifest(timeout).await?.map(|m| {
                    canary_asset = Some(account::updates::ReleaseAsset {
                        asset: m.asset,
                        sha256: m.sha256,
                    });
                    (m.version, m.tag, m.ancestors)
                })
            } else {
                let latest = fetch_latest(timeout).await?;
                Some((latest.version.to_string(), latest.tag, Vec::new()))
            }
        }
        _ => return Ok(Some(fetch_latest(timeout).await?)),
    };
    let Some((version, tag, ancestors)) = candidate else {
        return Ok(None);
    };
    Ok(Some(LatestRelease {
        version: Version::parse(&version)?,
        compatible: release_is_compatible(&tag, &ancestors, timeout).await?,
        tag,
        #[cfg(windows)]
        canary_asset,
    }))
}

pub async fn apply_now(wait_for_in_flight: bool) -> Result<()> {
    apply_now_with_options(wait_for_in_flight, None, None).await
}

pub async fn apply_now_with_options(
    wait_for_in_flight: bool,
    required_dashboard_protocol: Option<u32>,
    channel: Option<&str>,
) -> Result<()> {
    if opted_out() {
        return Err(anyhow!(
            "Updates are switched off for this install (ORX_NO_UPDATE_CHECK / \
             OPENRESEARCH_CLI_DISABLE_UPDATE)."
        ));
    }
    let mut cmd = updater_command()?;
    if let Some(protocol) = required_dashboard_protocol {
        cmd.args(["--require-dashboard-protocol", &protocol.to_string()]);
    }
    if let Some(channel) = channel {
        cmd.args(["--channel", channel]);
    }
    cmd.stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let run = async {
        let in_flight = if wait_for_in_flight {
            Some(UPDATER.lock().await)
        } else {
            UPDATER.try_lock().ok()
        };
        let child = cmd
            .spawn()
            .map_err(|e| anyhow!("Could not start the updater: {e}"))?;
        let (done, out) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let _in_flight = in_flight;
            let _ = done.send(child.wait_with_output().await);
        });
        out.await
            .map_err(|_| anyhow!("The updater's output was lost."))?
            .map_err(|e| anyhow!("Could not wait for the updater: {e}"))
    };
    let out = tokio::time::timeout(APPLY_NOW_TIMEOUT, run)
        .await
        .map_err(|_| {
            anyhow!(
                "The update is still running after {} minutes. It will finish in the background; \
                 reopen Settings to see the result.",
                APPLY_NOW_TIMEOUT.as_secs() / 60
            )
        })??;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let detail = stderr.trim();
        return Err(anyhow!(
            "The update failed{}",
            if detail.is_empty() {
                ".".to_string()
            } else {
                format!(": {detail}")
            }
        ));
    }
    refresh_changes().await;
    Ok(())
}

const APPLY_NOW_TIMEOUT: Duration = Duration::from_secs(300);

pub async fn periodic_update_pass() {
    if opted_out() {
        return;
    }
    let selected = account::updates::update_channel();
    if let Ok(Some(latest)) = fetch_latest_for_channel(Duration::from_secs(10)).await {
        if selected != account::updates::update_channel() {
            return;
        }
        record_checked_release_for(&latest, selected);
    }
    if selected != account::updates::update_channel() {
        return;
    }
    refresh_changes().await;
    if !auto_update_eligible() {
        return;
    }
    let cache = read_cache();
    let outdated = cache
        .as_ref()
        .and_then(|c| Version::parse(&c.latest).ok())
        .is_some_and(|latest| {
            cache
                .as_ref()
                .is_some_and(|cache| compatible_with_current(cache, &cache.latest_tag))
                && release_available(
                    &current_version(),
                    &latest,
                    cache.as_ref().map_or("", |c| &c.latest_tag),
                )
        });
    let due = cache.as_ref().is_some_and(|c| c.failures == 0) || attempt_due(cache.as_ref());
    if outdated && due {
        spawn_background_update();
    }
}

const WARNING_LABEL: &str = "Warning:";

pub(crate) fn opted_out() -> bool {
    std::env::var_os("ORX_NO_UPDATE_CHECK").is_some()
        || std::env::var_os("NO_UPDATE_NOTIFIER").is_some()
        || std::env::var("OPENRESEARCH_CLI_DISABLE_UPDATE").as_deref() == Ok("1")
}

fn stderr_supports_ansi() -> bool {
    std::env::var_os("NO_COLOR").is_none() && std::io::stderr().is_terminal()
}

fn bold(text: &str, enabled: bool) -> String {
    if enabled {
        format!("\x1b[1m{text}\x1b[22m")
    } else {
        text.to_string()
    }
}

fn render(message: &str, ansi: bool) -> String {
    let styled = match message.strip_prefix(WARNING_LABEL) {
        Some(rest) => format!("{}{rest}", bold(WARNING_LABEL, ansi)),
        None => message.to_string(),
    };
    format!("\n{styled}\n\n")
}

pub(crate) fn release_available(current: &Version, latest: &Version, tag: &str) -> bool {
    if current_channel().is_ok_and(InstallChannel::has_release_channels) {
        desktop_release_available(current, latest, option_env!("ORX_DESKTOP_CANARY_TAG"), tag)
    } else {
        is_outdated(current, latest)
    }
}

fn warning_for(
    current: &Version,
    latest: &Version,
    orx: &str,
    automatic: bool,
    tag: Option<&str>,
) -> Option<String> {
    if !is_outdated(current, latest) {
        return None;
    }
    let remedy = if automatic {
        format!("orx is updating to {latest} in the background; your next run will use it.")
    } else {
        format!("Run `{orx} update` to upgrade.")
    };
    let notes = tag
        .map(|tag| format!(" Release notes: {REPO_URL}/releases/tag/{tag}"))
        .unwrap_or_default();
    Some(format!(
        "{WARNING_LABEL} orx {current} is outdated (latest {latest}). A newer release is \
         available; upgrade to stay compatible with the API. {remedy}{notes}"
    ))
}

fn stale_up_warning() -> Option<String> {
    let served = crate::commands::remote_host::canonical_data_dir()
        .ok()
        .and_then(|data_dir| crate::commands::remote_host::served_version(&data_dir));
    let up_version = served
        .or_else(|| std::env::var(system::shell_env::UP_VERSION_ENV).ok())
        .and_then(|version| Version::parse(&version).ok());
    (matches!(system::shell_env::trusted_up_port(), Ok(Some(_)))
        && up_version.is_none_or(|version| is_outdated(&version, &current_version())))
    .then(|| {
        format!(
            "{WARNING_LABEL} this session's `orx up` is older than orx {} and still runs its \
             old code, so runs it launches and sandboxes it builds miss this version's fixes. \
             Ask the user to restart `orx up` (or click Restart in the dashboard's update \
             banner) once no chats are running.",
            current_version()
        )
    })
}

pub struct UpdateWarning {
    refresh: Option<tokio::task::JoinHandle<()>>,
}

impl UpdateWarning {
    pub fn start(may_update: bool) -> UpdateWarning {
        if let Some(message) = stale_up_warning() {
            let _ = write!(
                std::io::stderr(),
                "{}",
                render(&message, stderr_supports_ansi())
            );
        }
        if opted_out() {
            return UpdateWarning { refresh: None };
        }
        let in_chat = system::shell_env::in_local_session();

        let current = current_version();
        let cache = read_cache();
        let cached_latest = cache.as_ref().and_then(|c| Version::parse(&c.latest).ok());
        let available = cached_latest.as_ref().is_some_and(|latest| {
            cache.as_ref().is_some_and(|cache| {
                compatible_with_current(cache, &cache.latest_tag)
                    && release_available(&current, latest, &cache.latest_tag)
            })
        });
        let automatic = available && !in_chat && auto_update_eligible();

        if let Some(message) = cached_latest
            .as_ref()
            .filter(|_| available)
            .and_then(|latest| {
                warning_for(
                    &current,
                    latest,
                    system::shell_env::orx(),
                    automatic,
                    cache
                        .as_ref()
                        .map(|c| c.latest_tag.as_str())
                        .filter(|tag| !tag.is_empty()),
                )
            })
        {
            // Infallible: a closed/broken stderr (e.g. `2>&-`, or a reader that
            // already exited) must not panic the process before the command even
            // runs. `eprintln!` would; a swallowed `writeln!` won't.
            let _ = write!(
                std::io::stderr(),
                "{}",
                render(&message, stderr_supports_ansi())
            );
        }

        if may_update && automatic && attempt_due(cache.as_ref()) {
            spawn_background_update();
        }

        let stale = cache
            .as_ref()
            .map(|c| now_unix().saturating_sub(c.checked_at) >= CHECK_TTL.as_secs())
            .unwrap_or(true);
        if !stale || in_chat {
            return UpdateWarning { refresh: None };
        }

        let prev_latest = cache.map(|c| (c.latest, c.latest_tag));
        let selected = account::updates::update_channel();
        let handle = tokio::spawn(async move {
            let latest = fetch_latest_for_channel(Duration::from_secs(3))
                .await
                .ok()
                .flatten();
            if selected != account::updates::update_channel() {
                return;
            }
            if let Some(latest) = latest {
                record_checked_release_for(&latest, selected);
                return;
            }
            let value = prev_latest.unwrap_or_else(|| (current.to_string(), String::new()));
            mutate_cache_for(selected, |cache| {
                cache.checked_at = now_unix();
                cache.latest = value.0;
                cache.latest_tag = value.1;
            });
        });

        UpdateWarning {
            refresh: Some(handle),
        }
    }

    pub async fn finish(self) {
        let Some(handle) = self.refresh else {
            return;
        };
        if !std::io::stderr().is_terminal() {
            return;
        }
        let _ = tokio::time::timeout(Duration::from_millis(250), handle).await;
    }
}
