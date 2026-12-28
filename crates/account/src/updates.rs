use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::Duration;

use semver::Version;
use serde::{Deserialize, Serialize};

use system::error::{anyhow, Result};
use system::settings::ReleaseChannel;

pub const REPO_URL: &str = "https://github.com/alphaXiv/OpenResearch";

pub const APP_NAME: &str = "openresearch-cli";

pub(crate) fn current_release_channel() -> ReleaseChannel {
    if option_env!("ORX_DESKTOP_CANARY_TAG").is_some() {
        ReleaseChannel::Canary
    } else {
        ReleaseChannel::Stable
    }
}

static CHANNEL_OVERRIDE: OnceLock<ReleaseChannel> = OnceLock::new();

pub fn set_channel_override(channel: ReleaseChannel) {
    let _ = CHANNEL_OVERRIDE.set(channel);
}

pub fn update_channel() -> ReleaseChannel {
    if let Some(&channel) = CHANNEL_OVERRIDE.get() {
        return channel;
    }
    match system::settings::read() {
        Ok(settings) => settings
            .update_channel()
            .unwrap_or_else(current_release_channel),
        Err(error) => {
            eprintln!("orx: using this build's release channel: {error:#}");
            current_release_channel()
        }
    }
}

pub fn current_build_id() -> &'static str {
    option_env!("ORX_DESKTOP_CANARY_TAG").unwrap_or(env!("CARGO_PKG_VERSION"))
}

pub fn build_is_newer(ours: (&Version, &str), version: &str, build_id: Option<&str>) -> bool {
    let (our_version, our_build) = ours;
    let canary = |id: &str| id.strip_prefix("canary-").and_then(canary_id);
    match (canary(our_build), build_id.and_then(canary)) {
        (Some(ours), Some(theirs)) => ours > theirs,
        (ours, theirs) => Version::parse(version).is_ok_and(|version| {
            is_outdated(&version, our_version)
                || (version == *our_version && ours.is_some() && theirs.is_none())
        }),
    }
}

pub fn desktop_release_available(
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

pub fn valid_desktop_tag(channel: ReleaseChannel, tag: &str) -> bool {
    match channel {
        ReleaseChannel::Stable => tag
            .strip_prefix('v')
            .is_some_and(|version| Version::parse(version).is_ok()),
        ReleaseChannel::Canary => tag.strip_prefix("canary-").and_then(canary_id).is_some(),
    }
}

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
    CLIENT.get_or_init(|| system::net::remote_client().build().expect("http client"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Changes {
    pub features: u32,
    pub fixes: u32,
    pub other: u32,
}

impl Changes {
    pub fn since(self, base: Changes) -> Option<Changes> {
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
    pub canary_asset: Option<ReleaseAsset>,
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
pub struct CanaryManifest {
    pub version: String,
    pub tag: String,
    pub commit: String,
    pub ancestors: Vec<String>,
    pub assets: HashMap<String, ReleaseAsset>,
    #[serde(default)]
    pub changes: Option<Changes>,
    #[serde(default)]
    notes: Option<ManifestNotes>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ReleaseAsset {
    pub asset: String,
    pub sha256: String,
}

pub async fn fetch_canary_manifest(timeout: Duration) -> Result<Option<CanaryManifest>> {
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

pub async fn latest_canary_tag(timeout: Duration) -> Result<String> {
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

pub fn canary_cli_url(tag: &str, target: &str) -> String {
    release_asset_url(tag, &format!("{tag}--OpenResearch-cli-{target}.tar.gz"))
}

pub async fn published_sha256(url: &str) -> Result<Option<String>> {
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

pub(crate) async fn fetch_build_notes() -> Result<Option<BuildNotes>> {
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

pub async fn fetch_changes(tag: &str, timeout: Duration) -> Result<Option<Changes>> {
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

pub async fn release_is_compatible(
    tag: &str,
    ancestors: &[String],
    timeout: Duration,
) -> Result<bool> {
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

pub fn compatibility_wait_message(tag: &str) -> &'static str {
    if tag.starts_with("canary-") {
        "Canary will be available after it includes this build."
    } else {
        "Stable will be available after it includes this canary build."
    }
}

pub async fn fetch_app_manifest<T: serde::de::DeserializeOwned>(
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

pub fn is_outdated(current: &Version, latest: &Version) -> bool {
    precedence(latest) > precedence(current)
}
