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

use crate::error::{anyhow, Result};

#[cfg(target_os = "linux")]
pub mod linux_app;
pub mod macos_app;
#[cfg(windows)]
pub(crate) mod windows;

pub const REPO_URL: &str = "https://github.com/alphaXiv/OpenResearch";

pub const APP_NAME: &str = "openresearch-cli";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ReleaseChannel {
    Stable,
    Canary,
}

pub fn current_release_channel() -> ReleaseChannel {
    if option_env!("ORX_DESKTOP_CANARY_TAG").is_some() {
        ReleaseChannel::Canary
    } else {
        ReleaseChannel::Stable
    }
}

pub(crate) fn current_build_id() -> &'static str {
    option_env!("ORX_DESKTOP_CANARY_TAG").unwrap_or(env!("CARGO_PKG_VERSION"))
}

pub(crate) fn build_is_newer(
    ours: (&Version, &str),
    version: &str,
    build_id: Option<&str>,
) -> bool {
    let (our_version, our_build) = ours;
    let canary = |id: &str| id.strip_prefix("canary-").and_then(canary_id);
    match (canary(our_build), build_id.and_then(canary)) {
        (Some(ours), Some(theirs)) => ours > theirs,
        _ => Version::parse(version).is_ok_and(|theirs| is_outdated(&theirs, our_version)),
    }
}

fn desktop_release_available(
    current: &Version,
    latest: &Version,
    running: Option<&str>,
    tag: &str,
) -> bool {
    match (running, tag.strip_prefix("canary-")) {
        (Some(current_tag), Some(latest_id)) => {
            let current_id = current_tag.strip_prefix("canary-").unwrap_or_default();
            canary_id(latest_id) > canary_id(current_id)
        }
        (Some(_), None) => true,
        (None, Some(latest_id)) => canary_id(latest_id).is_some(),
        (None, None) => is_outdated(current, latest),
    }
}

fn canary_id(id: &str) -> Option<(u32, u64)> {
    let (date, sequence) = id.split_once('.')?;
    if date.len() != 8 || !date.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    if sequence.starts_with('0') {
        return None;
    }
    Some((date.parse().ok()?, sequence.parse().ok()?))
}

fn valid_desktop_tag(channel: ReleaseChannel, tag: &str) -> bool {
    match channel {
        ReleaseChannel::Stable => tag
            .strip_prefix('v')
            .is_some_and(|version| Version::parse(version).is_ok()),
        ReleaseChannel::Canary => tag.strip_prefix("canary-").and_then(canary_id).is_some(),
    }
}

const CHECK_TTL: Duration = Duration::from_secs(24 * 60 * 60);

/// Sent on requests to GitHub — some CDNs reject the default (empty) UA.
const UA: &str = concat!("openresearch-cli/", env!("CARGO_PKG_VERSION"));

pub fn desktop_app_download_url() -> String {
    let asset = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", _) => "OpenResearch.dmg",
        ("windows", _) => "OpenResearch-Setup.exe",
        ("linux", "x86_64") => "OpenResearch-x86_64.AppImage",
        ("linux", "aarch64") => "OpenResearch-aarch64.AppImage",
        _ => return format!("{REPO_URL}/releases/latest"),
    };
    format!("{REPO_URL}/releases/latest/download/{asset}")
}

pub fn current_version() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("CARGO_PKG_VERSION is valid semver")
}

fn http() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| crate::net::remote_client().build().expect("http client"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(rename = "UpdateChanges")]
pub struct Changes {
    pub features: u32,
    pub fixes: u32,
    pub other: u32,
}

impl Changes {
    fn since(self, base: Changes) -> Option<Changes> {
        Some(Changes {
            features: self.features.checked_sub(base.features)?,
            fixes: self.fixes.checked_sub(base.fixes)?,
            other: self.other.checked_sub(base.other)?,
        })
    }
}

#[derive(Debug, Clone)]
pub struct LatestRelease {
    pub version: Version,
    pub tag: String,
    pub compatible: bool,
    #[cfg(windows)]
    pub(crate) canary_asset: Option<ReleaseAsset>,
}

#[derive(Debug, Deserialize)]
pub struct SingleAssetManifest {
    pub version: String,
    pub tag: String,
    pub asset: String,
    pub sha256: String,
    #[serde(default)]
    pub ancestors: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct CanaryManifest {
    version: String,
    tag: String,
    commit: String,
    ancestors: Vec<String>,
    assets: HashMap<String, ReleaseAsset>,
    #[serde(default)]
    changes: Option<Changes>,
    #[serde(default)]
    notes: Option<ManifestNotes>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct ReleaseAsset {
    pub(crate) asset: String,
    pub(crate) sha256: String,
}

async fn fetch_canary_manifest(timeout: Duration) -> Result<Option<CanaryManifest>> {
    let response = http()
        .get(format!(
            "{REPO_URL}/releases/download/canary/desktop-canary-v2.json"
        ))
        .header("user-agent", UA)
        .timeout(timeout)
        .send()
        .await?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let manifest: CanaryManifest = response.error_for_status()?.json().await?;
    if !valid_desktop_tag(ReleaseChannel::Canary, &manifest.tag) {
        return Err(anyhow!(
            "The app update belongs to a different release channel."
        ));
    }
    if manifest.ancestors.first() != Some(&manifest.commit)
        || manifest
            .ancestors
            .iter()
            .any(|sha| sha.len() != 40 || !sha.bytes().all(|byte| byte.is_ascii_hexdigit()))
    {
        return Err(anyhow!("The canary update has invalid source ancestry."));
    }
    Ok(Some(manifest))
}

pub(crate) async fn latest_canary_tag(timeout: Duration) -> Result<String> {
    let manifest = fetch_canary_manifest(timeout).await?.ok_or_else(|| {
        anyhow!(
            "No canary release is published yet. Build this branch for the remote machine instead."
        )
    })?;
    Ok(manifest.tag)
}

#[derive(Deserialize)]
struct DistManifest {
    announcement_tag: String,
    #[serde(default)]
    releases: Vec<ManifestRelease>,
    #[serde(default)]
    orx_changes: Option<Changes>,
}

#[derive(Deserialize)]
struct ManifestRelease {
    app_name: String,
    app_version: String,
}

fn parse_manifest(body: &str) -> Result<LatestRelease> {
    let manifest: DistManifest = serde_json::from_str(body)?;
    let release = manifest
        .releases
        .iter()
        .find(|r| r.app_name == APP_NAME)
        .ok_or_else(|| anyhow!("Release manifest has no entry for {APP_NAME}"))?;
    let version = Version::parse(&release.app_version)
        .map_err(|e| anyhow!("Could not parse version {:?}: {}", release.app_version, e))?;
    Ok(LatestRelease {
        version,
        tag: manifest.announcement_tag,
        compatible: true,
        #[cfg(windows)]
        canary_asset: None,
    })
}

pub async fn fetch_latest(timeout: Duration) -> Result<LatestRelease> {
    let url = format!("{REPO_URL}/releases/latest/download/dist-manifest.json");
    let res = http()
        .get(&url)
        .header("user-agent", UA)
        .timeout(timeout)
        .send()
        .await
        .map_err(|e| anyhow!("Could not fetch the release manifest from {REPO_URL}: {e}"))?;
    let status = res.status();
    if !status.is_success() {
        let reason = status.canonical_reason().unwrap_or("");
        return Err(anyhow!(
            "Release manifest request failed ({} {})",
            status.as_u16(),
            reason
        ));
    }
    let body = res.text().await?;
    parse_manifest(&body)
}

pub async fn fetch_release_asset(tag: &str, asset: &str, timeout: Duration) -> Result<Vec<u8>> {
    let url = release_asset_url(tag, asset);
    let res = http()
        .get(&url)
        .header("user-agent", UA)
        .timeout(timeout)
        .send()
        .await
        .map_err(|e| anyhow!("Could not download {url}: {e}"))?;
    let status = res.status();
    if !status.is_success() {
        let reason = status.canonical_reason().unwrap_or("");
        return Err(anyhow!(
            "Download of {} failed ({} {})",
            url,
            status.as_u16(),
            reason
        ));
    }
    Ok(res.bytes().await?.to_vec())
}

fn release_asset_url(tag: &str, asset: &str) -> String {
    let release = if tag.starts_with("canary-") {
        "canary"
    } else {
        tag
    };
    format!("{REPO_URL}/releases/download/{release}/{asset}")
}

pub(crate) fn canary_cli_url(tag: &str, target: &str) -> String {
    release_asset_url(tag, &format!("{tag}--OpenResearch-cli-{target}.tar.gz"))
}

pub(crate) async fn published_sha256(url: &str) -> Result<Option<String>> {
    let url = format!("{url}.sha256");
    let unreachable = |error: reqwest::Error| {
        anyhow!("Can't check {url} from this computer: {error}. Check this computer's internet connection, then try again.")
    };
    let response = http()
        .get(&url)
        .header("user-agent", UA)
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(unreachable)?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let body = response
        .error_for_status()
        .map_err(unreachable)?
        .text()
        .await
        .map_err(unreachable)?;
    let digest = body.split_whitespace().next().unwrap_or_default();
    if digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(anyhow!("{url} doesn't hold a SHA-256 digest."));
    }
    Ok(Some(digest.to_ascii_lowercase()))
}

#[derive(Debug, Deserialize)]
pub struct Receipt {
    pub install_prefix: String,
    pub version: String,
    #[serde(default)]
    #[cfg_attr(windows, allow(dead_code))]
    pub modify_path: bool,
}

pub fn receipt_path() -> PathBuf {
    // Through `shell_env`, like `config::config_dir()`: in macOS app mode the
    // user's real XDG_CONFIG_HOME lives only in this process.
    let base = crate::config::env_path("XDG_CONFIG_HOME").unwrap_or_else(|| {
        #[cfg(windows)]
        if let Some(local) = crate::config::env_path("LOCALAPPDATA") {
            return local;
        }
        crate::config::home_dir()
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
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    AppImage(PathBuf),
    #[cfg_attr(not(windows), allow(dead_code))]
    Portable(PathBuf),
    Cargo,
    Homebrew,
    Nix,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
#[schemars(rename = "InstallChannel")]
pub enum InstallKind {
    Installer,
    #[serde(rename = "app-bundle")]
    AppBundle,
    AppImage,
    Portable,
    Cargo,
    Homebrew,
    Nix,
    Unknown,
}

impl InstallChannel {
    pub fn kind(&self) -> InstallKind {
        match self {
            InstallChannel::Installer { .. } => InstallKind::Installer,
            InstallChannel::AppBundle(_) => InstallKind::AppBundle,
            InstallChannel::AppImage(_) => InstallKind::AppImage,
            InstallChannel::Portable(_) => InstallKind::Portable,
            InstallChannel::Cargo => InstallKind::Cargo,
            InstallChannel::Homebrew => InstallKind::Homebrew,
            InstallChannel::Nix => InstallKind::Nix,
            InstallChannel::Unknown => InstallKind::Unknown,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            InstallChannel::Installer { .. } => "installer",
            InstallChannel::AppBundle(_) => "app-bundle",
            InstallChannel::AppImage(_) => "appimage",
            InstallChannel::Portable(_) => "portable",
            InstallChannel::Cargo => "cargo",
            InstallChannel::Homebrew => "homebrew",
            InstallChannel::Nix => "nix",
            InstallChannel::Unknown => "unknown",
        }
    }

    pub fn self_updates(&self) -> bool {
        matches!(
            self,
            InstallChannel::Installer { .. }
                | InstallChannel::AppBundle(_)
                | InstallChannel::AppImage(_)
                | InstallChannel::Portable(_)
        )
    }

    pub fn has_release_channels(&self) -> bool {
        match self {
            InstallChannel::AppBundle(_) | InstallChannel::AppImage(_) => true,
            #[cfg(windows)]
            InstallChannel::Portable(dir) => dir.join("OpenResearch.exe").is_file(),
            _ => false,
        }
    }
}

fn app_bundle_root(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    if !macos.ends_with("Contents/MacOS") {
        return None;
    }
    macos.parent()?.parent().map(Path::to_path_buf)
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn appimage_file(
    exe: &Path,
    appdir: Option<&std::ffi::OsStr>,
    appimage: Option<&std::ffi::OsStr>,
) -> Option<PathBuf> {
    let appimage = appimage?;
    crate::paths::in_appimage_mount(exe, appdir).then(|| PathBuf::from(appimage))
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
    if let Some(root) = app_bundle_root(exe) {
        return Ok(InstallChannel::AppBundle(root));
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
    #[cfg(windows)]
    if let Some(dir) = portable_dir(exe).filter(|dir| dir.join("OpenResearch.exe").is_file()) {
        return Ok(InstallChannel::Portable(dir));
    }
    if let Some(receipt) = load_receipt()? {
        let prefix = PathBuf::from(&receipt.install_prefix);
        let prefix = crate::paths::canonicalize(&prefix).unwrap_or(prefix);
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
    if let Some(dir) = portable_dir(exe) {
        return Ok(InstallChannel::Portable(dir));
    }
    Ok(InstallChannel::Unknown)
}

#[cfg_attr(not(windows), allow(dead_code))]
fn portable_dir(exe: &Path) -> Option<PathBuf> {
    if exe.file_name().is_none_or(|name| name != "orx.exe") {
        return None;
    }
    let dir = exe.parent()?;
    (!package_manager_owns(dir)).then(|| dir.to_path_buf())
}

#[cfg_attr(not(windows), allow(dead_code))]
fn portable_outside_prefix(exe: &Path, prefix: &Path) -> Option<PathBuf> {
    if exe_matches_prefix(exe, prefix) {
        return None;
    }
    portable_dir(exe)
}

#[cfg_attr(not(windows), allow(dead_code))]
fn package_manager_owns(dir: &Path) -> bool {
    let lower = dir.to_string_lossy().to_ascii_lowercase();
    [
        "\\scoop\\",
        "\\chocolatey\\",
        "\\winget\\",
        "\\program files",
        "\\target\\",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

/// Where a replaced Windows binary is parked: `orx.exe.<id>.old` beside it. The
/// id is fresh per update, so a server still mapping the last one never blocks
/// the next; [`remove_retired_exes`] sweeps them all.
#[cfg_attr(not(windows), allow(dead_code))]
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

#[cfg_attr(not(windows), allow(dead_code))]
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
    crate::paths::canonicalize(std::env::current_exe()?)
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

pub fn auto_update_eligible() -> bool {
    !opted_out()
        && crate::config::auto_update_enabled()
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
    Done,
    Deferred,
}

pub enum UpdateTarget {
    Installer(Receipt),
    AppBundle(PathBuf),
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    AppImage(PathBuf),
    #[cfg_attr(not(windows), allow(dead_code))]
    Portable(PathBuf),
}

pub fn preflight(force: bool) -> Result<UpdateTarget> {
    let exe = current_exe()?;
    let channel = detect_channel(&exe)?;
    let (receipt, prefix) = match channel {
        InstallChannel::AppBundle(root) => return Ok(UpdateTarget::AppBundle(root)),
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
                 - cargo: cargo install --path . (or your original cargo install invocation)\n\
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

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct BuildNotes {
    pub base: String,
    pub commits: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct ManifestNotes {
    base: String,
    commits: Vec<ManifestCommit>,
}

#[derive(Debug, Deserialize)]
struct ManifestCommit {
    sha: String,
    title: String,
}

pub async fn fetch_build_notes() -> Result<Option<BuildNotes>> {
    let Some(head) = option_env!("ORX_DESKTOP_CANARY_SHA") else {
        return Ok(None);
    };
    let Some(notes) = fetch_canary_manifest(Duration::from_secs(15))
        .await?
        .and_then(|manifest| manifest.notes)
    else {
        return Ok(None);
    };
    let Some(start) = notes.commits.iter().position(|commit| commit.sha == head) else {
        return Ok(None);
    };
    Ok(Some(BuildNotes {
        base: notes.base,
        commits: notes
            .commits
            .into_iter()
            .skip(start)
            .map(|commit| commit.title)
            .collect(),
    }))
}

async fn fetch_changes(tag: &str, timeout: Duration) -> Result<Option<Changes>> {
    if tag.starts_with("canary-") {
        return Ok(fetch_canary_manifest(timeout)
            .await?
            .filter(|manifest| manifest.tag == tag)
            .and_then(|manifest| manifest.changes));
    }
    let res = http()
        .get(format!(
            "{REPO_URL}/releases/download/{tag}/dist-manifest.json"
        ))
        .header("user-agent", UA)
        .timeout(timeout)
        .send()
        .await?;
    if res.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let manifest: DistManifest = res.error_for_status()?.json().await?;
    Ok(manifest.orx_changes)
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
    let channel = crate::telemetry::update_channel();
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
    record_checked_release_for(latest, crate::telemetry::update_channel());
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
    cache_path_for(crate::telemetry::update_channel())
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
    crate::config::config_dir().join(format!("update-check-{channel}{suffix}.json"))
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn legacy_cache_path() -> PathBuf {
    crate::config::config_dir().join("update-check.json")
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
    crate::config::config_dir().join(format!("update-{channel}.lock"))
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
        crate::telemetry::update_channel(),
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
    let mut cmd = crate::process::tokio_command(crate::paths::spawnable_exe()?);
    cmd.args(["update", "--background"])
        .stdin(std::process::Stdio::null());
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
    mutate_cache_for(crate::telemetry::update_channel(), f);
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
    let _lock = crate::file_lock::FileLock::new(lock);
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
    } else if crate::telemetry::update_channel() == ReleaseChannel::Canary {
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
    pub channel: InstallKind,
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
            && crate::telemetry::update_channel() == ReleaseChannel::Stable
            && !cache
                .as_ref()
                .is_some_and(|cache| compatible_with_current(cache, &cache.latest_tag)),
        waiting_for_canary: desktop
            && crate::telemetry::update_channel() == ReleaseChannel::Canary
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
        channel: channel.map_or(InstallKind::Unknown, InstallChannel::kind),
        release_channel: crate::telemetry::update_channel(),
        release_channels_available: desktop,
        self_updates: channel.map(InstallChannel::self_updates).unwrap_or(false),
        auto_update: !opted_out() && crate::config::auto_update_enabled(),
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
    let Ok(exe) = crate::paths::spawnable_exe() else {
        return false;
    };
    if current_channel().is_ok_and(InstallChannel::has_release_channels) {
        let Ok(out) = crate::process::tokio_command(exe)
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
    let Ok(out) = crate::process::tokio_command(exe)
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
        InstallChannel::AppBundle(root) | InstallChannel::AppImage(root) => root.clone(),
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
        UpdateTarget::AppBundle(file) | UpdateTarget::AppImage(file) => file.parent()?.into(),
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
    _file: crate::file_lock::FileLock,
}

impl BackendLock {
    pub fn acquire(path: Option<PathBuf>) -> Option<Self> {
        let file = open_lock(path)?;
        file.lock_shared().ok()?;
        Some(Self {
            _file: crate::file_lock::FileLock::new(file),
        })
    }
}

pub struct InstallClaim {
    _file: Option<crate::file_lock::FileLock>,
}

pub fn claim_install(target: &UpdateTarget) -> Option<InstallClaim> {
    let Some(file) = open_lock(target_lock_path(target)) else {
        return Some(InstallClaim { _file: None });
    };
    match file.try_lock() {
        Ok(()) => Some(InstallClaim {
            _file: Some(crate::file_lock::FileLock::new(file)),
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
    let _lock = crate::file_lock::FileLock::new(file);

    let claim = claim_install(target);
    step(claim.is_none())
}

pub(crate) enum Settled {
    Installed(Version),
    Deferred(Version),
    Superseded,
}

pub(crate) fn settle_stage(
    target: &UpdateTarget,
    staged: &Path,
    scratch: Option<&Path>,
    current: &Version,
    install: impl FnOnce() -> Result<()>,
) -> Result<Settled> {
    let settled = swap_locked(target, |backend_running| {
        if let Some(scratch) = scratch {
            publish_stage(scratch, staged, current)?;
        }

        let Some((version, tag)) = staged_release(staged, current) else {
            return Ok(Settled::Superseded);
        };
        if installed_at_least(current, &version, &tag) {
            let _ = std::fs::remove_dir_all(staged);
            return Ok(Settled::Superseded);
        }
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
    let args = relaunch_args(std::env::args_os().skip(1));
    #[cfg(all(desktop_app, target_os = "linux"))]
    if let Some(appimage) = running_appimage() {
        let mut server = crate::process::command(appimage);
        // Or the new AppRun would save this image's GTK settings as the session's.
        crate::local::shell_env::restore_host_gui_env(&mut server);
        return crate::commands::up::exec(server.arg("server").args(args));
    }
    // Not the canonical helper: the launch path is what the installer swapped
    // under, and canonicalizing a replaced binary would pin the old inode.
    let Ok(exe) = crate::paths::spawnable_exe() else {
        return std::io::Error::other("could not resolve the running executable");
    };
    crate::commands::up::exec(crate::process::command(exe).args(args))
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
            if crate::telemetry::update_channel() == ReleaseChannel::Canary {
                windows::fetch_manifest(timeout).await?.map(|m| {
                    canary_asset = Some(ReleaseAsset {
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

async fn release_is_compatible(tag: &str, ancestors: &[String], timeout: Duration) -> Result<bool> {
    let running_canary = option_env!("ORX_DESKTOP_CANARY_TAG");
    if !tag.starts_with("canary-") && running_canary.is_none() {
        return Ok(true);
    }
    if tag.starts_with("canary-") {
        if running_canary.is_some() {
            return Ok(option_env!("ORX_DESKTOP_CANARY_SHA")
                .is_some_and(|sha| ancestors.iter().any(|ancestor| ancestor == sha)));
        }
        let stable_tag = format!("v{}", current_version());
        let url = format!("{REPO_URL}/releases/download/{stable_tag}/desktop-ancestry.json");
        let response = http()
            .get(url)
            .header("user-agent", UA)
            .timeout(timeout)
            .send()
            .await?;
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(false);
        }
        let stable_ancestors: Vec<String> = response.error_for_status()?.json().await?;
        return Ok(canary_includes_stable(ancestors, &stable_ancestors));
    }
    let Some(sha) = option_env!("ORX_DESKTOP_CANARY_SHA") else {
        return Ok(false);
    };
    let url = format!("{REPO_URL}/releases/download/{tag}/desktop-ancestry.json");
    let response = http()
        .get(url)
        .header("user-agent", UA)
        .timeout(timeout)
        .send()
        .await?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(false);
    }
    let ancestors: Vec<String> = response.error_for_status()?.json().await?;
    Ok(ancestors.iter().any(|ancestor| ancestor == sha))
}

fn canary_includes_stable(canary_ancestors: &[String], stable_ancestors: &[String]) -> bool {
    stable_ancestors
        .first()
        .is_some_and(|stable_commit| canary_ancestors.contains(stable_commit))
}

pub(crate) fn compatibility_wait_message(tag: &str) -> &'static str {
    if tag.starts_with("canary-") {
        "Canary will be available after it includes this build."
    } else {
        "Stable will be available after it includes this canary build."
    }
}

async fn fetch_app_manifest<T: serde::de::DeserializeOwned>(
    asset: &str,
    timeout: Duration,
) -> Result<Option<T>> {
    let url = format!("{REPO_URL}/releases/latest/download/{asset}");
    let res = http()
        .get(&url)
        .header("user-agent", UA)
        .timeout(timeout)
        .send()
        .await
        .map_err(|e| anyhow!("Could not fetch {asset}: {e}"))?;
    if res.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let status = res.status();
    if !status.is_success() {
        return Err(anyhow!(
            "{asset} request failed ({} {})",
            status.as_u16(),
            status.canonical_reason().unwrap_or("")
        ));
    }
    Ok(Some(serde_json::from_str(&res.text().await?)?))
}

pub async fn apply_now(wait_for_in_flight: bool) -> Result<()> {
    if opted_out() {
        return Err(anyhow!(
            "Updates are switched off for this install (ORX_NO_UPDATE_CHECK / \
             OPENRESEARCH_CLI_DISABLE_UPDATE)."
        ));
    }
    let mut cmd = updater_command()?;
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
    let selected = crate::telemetry::update_channel();
    if let Ok(Some(latest)) = fetch_latest_for_channel(Duration::from_secs(10)).await {
        if selected != crate::telemetry::update_channel() {
            return;
        }
        record_checked_release_for(&latest, selected);
    }
    if selected != crate::telemetry::update_channel() {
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

fn opted_out() -> bool {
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

/// Version-precedence key: everything that orders two releases *except* build
/// metadata. Per the SemVer spec build metadata is not part of precedence
/// (`1.0.0+a` and `1.0.0+b` are the same release), but `semver::Version`'s `Ord`
/// compares it anyway — so two builds of the same release would otherwise read
/// as "outdated". Comparing this key instead avoids that false positive.
/// `Prerelease`'s own `Ord` already encodes the spec rule that a release sorts
/// above its pre-releases (empty pre-release is the greatest).
fn precedence(v: &Version) -> (u64, u64, u64, &semver::Prerelease) {
    (v.major, v.minor, v.patch, &v.pre)
}

pub(crate) fn is_outdated(current: &Version, latest: &Version) -> bool {
    precedence(latest) > precedence(current)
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
        .or_else(|| std::env::var(crate::local::chat::UP_VERSION_ENV).ok())
        .and_then(|version| Version::parse(&version).ok());
    (matches!(crate::local::chat::trusted_up_port(), Ok(Some(_)))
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
        let in_chat = crate::local::chat::in_local_session();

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
                    crate::invocation::orx(),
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
        let selected = crate::telemetry::update_channel();
        let handle = tokio::spawn(async move {
            let latest = fetch_latest_for_channel(Duration::from_secs(3))
                .await
                .ok()
                .flatten();
            if selected != crate::telemetry::update_channel() {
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
