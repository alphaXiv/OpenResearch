//! Vendor releases and agent runtimes that orx keeps in its cache.
//! The user's own install runs whenever it is at least as new; a copy here
//! stands in when that install is missing or cannot update itself. This module
//! fetches and places copies; `orx up`'s harness setup decides when.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures::StreamExt;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

use crate::error::{anyhow, bail, Context, Result};

mod catalog;
pub(crate) use catalog::{command, environment, key, node, preferred, select, supported};

pub(crate) fn harnesses() -> impl Iterator<Item = &'static str> {
    ["claude-code", "codex", "opencode"].into_iter().chain(
        catalog::AGENTS
            .iter()
            .map(|(id, _, _)| *id)
            .filter(|id| *id != "node"),
    )
}

/// The agent `harness` installs as its runtime, which comes and goes with it. Node.js stays
/// when an agent goes: it also runs agents the user installed.
pub(crate) fn runtime(harness: &str) -> Option<&'static str> {
    (harness == "pi-acp").then_some("pi")
}

const CLAUDE_RELEASES: &str = "https://downloads.claude.ai/claude-code-releases";
const CODEX_CHANNEL: &str = "https://releases.openai.com/codex/channels/latest";
const NPM_REGISTRY: &str = "https://registry.npmjs.org";

/// Chats and compactions hold it shared; replacing OpenCode's binary takes it
/// exclusively, so a new copy never retires a server that is mid-turn.
pub(crate) static OPENCODE_IN_USE: tokio::sync::RwLock<()> = tokio::sync::RwLock::const_new(());

/// The host a harness's releases come from, as the install dialog names it.
pub(crate) fn source(harness: &str) -> Option<&'static str> {
    match key(harness).as_str() {
        "claude-code" => Some("downloads.claude.ai"),
        "codex" => Some("releases.openai.com"),
        "opencode" => Some("registry.npmjs.org"),
        other => catalog::AGENTS
            .iter()
            .find(|(id, _, _)| *id == other)
            .map(|(_, host, _)| *host),
    }
}

/// Not in the data directory: every copy can be downloaded again.
fn root() -> PathBuf {
    crate::local::git::cache_root().join("managed-agents")
}

/// Hold across install decisions and removal so dashboards cannot race shared runtime cleanup.
pub(crate) fn lock_installations() -> Result<crate::file_lock::FileLock> {
    try_lock_installations()?.ok_or_else(|| {
        anyhow!("Another agent install or removal is in progress. Try again when it finishes.")
    })
}

/// [`lock_installations`], or `None` while another install or removal holds it.
pub(crate) fn try_lock_installations() -> Result<Option<crate::file_lock::FileLock>> {
    let root = crate::config::config_dir();
    std::fs::create_dir_all(&root)
        .with_context(|| format!("Couldn't create {}", root.display()))?;
    let path = root.join("managed-agents.lock");
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&path)
        .with_context(|| format!("Couldn't open {}", path.display()))?;
    match lock.try_lock() {
        Ok(()) => Ok(Some(crate::file_lock::FileLock::new(lock))),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(error)) => {
            Err(anyhow!("Couldn't lock {}: {error}", path.display()))
        }
    }
}

fn executable(harness: &str, release: &Path) -> PathBuf {
    let exe = |name: &str| format!("{name}{}", std::env::consts::EXE_SUFFIX);
    match harness {
        "codex" => release.join("bin").join(exe("codex")),
        "opencode" => release.join(exe("opencode")),
        "claude-code" => release.join(exe("claude")),
        other => catalog::executable(other, release),
    }
}

/// The newest copy on disk: its executable and version.
pub(crate) fn installed(harness: &str) -> Option<(PathBuf, semver::Version)> {
    let harness = key(harness);
    let harness = harness.as_str();
    source(harness)?;
    std::fs::read_dir(root().join(harness))
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let version = semver::Version::parse(entry.file_name().to_str()?).ok()?;
            // OpenCode 1 copies predate holding OpenCode to major 2.
            if harness == "opencode" && version.major != 2 {
                return None;
            }
            let bin = executable(harness, &entry.path());
            bin.is_file().then_some((bin, version))
        })
        .max_by(|a, b| a.1.cmp(&b.1))
}

/// The version of `bin` when it is one of orx's copies, read from its release directory.
pub(crate) fn version_of(bin: &Path) -> Option<semver::Version> {
    let root = root();
    let canonical = crate::paths::canonicalize(&root).ok();
    let relative = bin
        .strip_prefix(&root)
        .ok()
        .or_else(|| bin.strip_prefix(canonical.as_ref()?).ok())?;
    let mut parts = relative.components();
    let harness = parts.next()?.as_os_str().to_str()?;
    let release = parts.next()?.as_os_str().to_str()?;
    let version = semver::Version::parse(release).ok()?;
    let expected = executable(harness, &root.join(harness).join(release));
    (source(harness).is_some() && relative == expected.strip_prefix(&root).ok()?).then_some(version)
}

/// The first token of a `--version` line that reads as a version, `v` prefix allowed.
pub(crate) fn parse(line: &str) -> Option<semver::Version> {
    line.split_whitespace()
        .find_map(|token| catalog_version(token.rsplit('/').next()?))
}

fn catalog_version(token: &str) -> Option<semver::Version> {
    semver::Version::parse(token.trim_start_matches('v'))
        .ok()
        .or_else(|| {
            let (date, suffix) = token.split_once('-')?;
            let parts = date
                .split('.')
                .map(str::parse::<u64>)
                .collect::<std::result::Result<Vec<_>, _>>()
                .ok()?;
            (parts.len() == 3)
                .then(|| {
                    semver::Version::parse(&format!(
                        "{}.{}.{}-{suffix}",
                        parts[0], parts[1], parts[2]
                    ))
                    .ok()
                })
                .flatten()
        })
}

/// The user's own working install and its version, leaving orx's copies out.
pub(crate) async fn user_install(harness: &str) -> Option<(PathBuf, semver::Version)> {
    let harness = key(harness);
    if harness == "opencode" {
        let binary = crate::local::opencode::user_binary().await.ok()?;
        return Some((binary.path.clone(), parse(&binary.version)?));
    }
    match user_probe(&harness).await? {
        (bin, super::detect::BinProbe::Answered(Some(line))) => Some((bin, parse(&line)?)),
        _ => None,
    }
}

/// An install of the user's that is there but fails to run, which only orx's copy can stand in for.
pub(crate) async fn user_install_broken(harness: &str) -> bool {
    let harness = key(harness);
    // OpenCode's lookup does not tell a broken install from a missing one.
    harness != "opencode"
        && matches!(
            user_probe(&harness).await,
            Some((_, super::detect::BinProbe::Broken(_)))
        )
}

async fn user_probe(harness: &str) -> Option<(PathBuf, super::detect::BinProbe)> {
    let candidates = match harness {
        "claude-code" => super::claude::claude_candidates(),
        "codex" => super::codex::codex_candidates(),
        "cursor" => super::cursor::cursor_candidates(),
        "antigravity" => super::antigravity::agy_candidates(),
        other => crate::local::acp::user_executable_path(other)
            .into_iter()
            .collect(),
    };
    super::detect::select_working_from(candidates, None, None).await
}

/// A release built for this computer.
pub(crate) struct Release {
    pub(crate) version: semver::Version,
    url: String,
    sha256: String,
    format: Format,
}

#[derive(Clone)]
enum Format {
    /// The zstd-compressed executable, with the SHA-256 of the executable itself.
    Zstd(String),
    TarGz,
    Zip,
    Raw,
    Npm,
}

/// The newest release for this computer.
pub(crate) async fn latest(harness: &str) -> Result<Release> {
    let client = client()?;
    let harness = key(harness);
    let harness = harness.as_str();
    if catalog::AGENTS.iter().any(|(id, _, _)| *id == harness) {
        return catalog::latest(&client, harness).await;
    }
    let asset = asset(harness).ok_or_else(|| {
        anyhow!(
            "There is no {harness} release for {} on {}.",
            std::env::consts::ARCH,
            std::env::consts::OS
        )
    })?;
    match harness {
        "claude-code" => claude_release(&client, &asset).await,
        "codex" => {
            let release = get_json(&client, CODEX_CHANNEL).await?;
            let tag = release["tag_name"].as_str().unwrap_or_default();
            let version = semver::Version::parse(tag.trim_start_matches("rust-v"))
                .with_context(|| format!("Codex's latest release has an unexpected tag {tag:?}"))?;
            published_asset(&release, &asset, version, Format::TarGz)
        }
        "opencode" => opencode_release(&client, NPM_REGISTRY, &asset).await,
        _ => bail!("orx does not install {harness}."),
    }
}

/// OpenCode 2's npm packages, where GitHub's API would refuse a shared network
/// past 60 lookups an hour.
async fn opencode_release(
    client: &reqwest::Client,
    registry: &str,
    platform: &str,
) -> Result<Release> {
    let metadata = get_json(
        client,
        &format!("{registry}/@opencode%2fcli-{platform}/latest"),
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

/// Claude Code's own updater follows `autoUpdatesChannel`, so the copy follows it too.
async fn claude_release(client: &reqwest::Client, platform: &str) -> Result<Release> {
    let settings =
        crate::local::native_store::claude_home(crate::local::native_store::NativeStore::Legacy)
            .join("settings.json");
    let stable = std::fs::read(settings)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .is_some_and(|settings| settings["autoUpdatesChannel"] == "stable");
    let channel = if stable { "stable" } else { "latest" };
    let text = client
        .get(format!("{CLAUDE_RELEASES}/{channel}"))
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .context("Could not look up the latest Claude Code release")?
        .text()
        .await
        .context("Could not read the latest Claude Code release")?;
    let version = semver::Version::parse(text.trim())
        .context("downloads.claude.ai returned something other than a version")?;
    let manifest = get_json(
        client,
        &format!("{CLAUDE_RELEASES}/{version}/manifest.json"),
    )
    .await?;
    let compressed = get_json(
        client,
        &format!("{CLAUDE_RELEASES}/{version}/manifest.zst.json"),
    )
    .await?;
    let entry = &compressed["platforms"][platform];
    let (Some(executable_sha256), Some(file), Some(sha256)) = (
        manifest["platforms"][platform]["checksum"].as_str(),
        entry["binary"].as_str(),
        entry["checksum"].as_str(),
    ) else {
        bail!("Claude Code {version} has no {platform} build.");
    };
    Ok(Release {
        url: format!("{CLAUDE_RELEASES}/{version}/{platform}/{file}"),
        version,
        sha256: sha256.to_ascii_lowercase(),
        format: Format::Zstd(executable_sha256.to_ascii_lowercase()),
    })
}

/// An asset of a GitHub-shaped release, with the SHA-256 its publisher lists.
fn published_asset(
    release: &Value,
    name: &str,
    version: semver::Version,
    format: Format,
) -> Result<Release> {
    let asset = release["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|asset| asset["name"] == name)
        .ok_or_else(|| anyhow!("Release {version} has no {name}."))?;
    let (Some(url), Some(sha256)) = (
        asset["browser_download_url"].as_str(),
        asset["digest"]
            .as_str()
            .and_then(|digest| digest.strip_prefix("sha256:")),
    ) else {
        bail!("Release {version} lists no download or SHA-256 for {name}.");
    };
    Ok(Release {
        version,
        url: url.to_string(),
        sha256: sha256.to_ascii_lowercase(),
        format,
    })
}

/// The release for this computer: a Claude Code or OpenCode platform key, else a file name.
fn asset(harness: &str) -> Option<String> {
    let os = std::env::consts::OS;
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        _ => return None,
    };
    let musl = || {
        [
            "/etc/alpine-release",
            "/lib/libc.musl-x86_64.so.1",
            "/lib/libc.musl-aarch64.so.1",
        ]
        .iter()
        .any(|path| Path::new(path).exists())
    };
    match harness {
        "claude-code" => {
            let os = match os {
                "macos" => "darwin",
                "linux" => "linux",
                "windows" => "win32",
                _ => return None,
            };
            let libc = if os == "linux" && musl() { "-musl" } else { "" };
            Some(format!("{os}-{arch}{libc}"))
        }
        // Codex's Linux builds are static musl binaries that run on glibc too.
        "codex" => {
            let system = match os {
                "macos" => "apple-darwin",
                "linux" => "unknown-linux-musl",
                "windows" => "pc-windows-msvc",
                _ => return None,
            };
            Some(format!(
                "codex-package-{}-{system}.tar.gz",
                std::env::consts::ARCH
            ))
        }
        "opencode" => {
            let os = match os {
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
        _ => None,
    }
}

/// OpenCode's default x64 builds need AVX2.
fn avx2() -> bool {
    #[cfg(target_arch = "x86_64")]
    return std::is_x86_feature_detected!("avx2");
    #[cfg(not(target_arch = "x86_64"))]
    false
}

/// Download, check and unpack `release` beside any other copies, keeping the
/// previous one for processes still running it. Returns the new executable.
/// `progress` hears the bytes downloaded so far and the total, when known.
pub(crate) async fn install(
    harness: &str,
    release: &Release,
    progress: &mut (dyn FnMut(u64, Option<u64>) + Send),
    opencode_host: Option<&crate::local::opencode::AgentHost>,
) -> Result<PathBuf> {
    let harness = key(harness);
    let harness = harness.as_str();
    if matches!(release.format, Format::Npm) {
        let runtime = latest("node").await?;
        Box::pin(install("node", &runtime, progress, None)).await?;
    }
    if let Some(runtime) = runtime(harness) {
        let release = latest(runtime).await?;
        Box::pin(install(runtime, &release, progress, None)).await?;
    }
    let parent = root().join(harness);
    let target = parent.join(release.version.to_string());
    let bin = executable(harness, &target);
    if bin.is_file() && verify(harness, &bin, &release.version).await.is_ok() {
        return Ok(bin);
    }
    tokio::fs::create_dir_all(&parent)
        .await
        .with_context(|| format!("Could not create {}", parent.display()))?;
    let swept = parent.clone();
    let _ = tokio::task::spawn_blocking(move || sweep_staging(&swept)).await;
    let staging = parent.join(format!(".staging-{}", uuid::Uuid::new_v4().simple()));
    let result = async {
        tokio::fs::create_dir_all(&staging).await?;
        let lock = staging.join(STAGING_LOCK);
        let lock = std::fs::File::create(&lock)
            .and_then(|file| file.lock().map(|()| file))
            .with_context(|| format!("Could not lock {}", lock.display()))?;
        let _claim = crate::file_lock::FileLock::new(lock);
        let download = staging.join("download");
        let unpacked = staging.join("release");
        if matches!(release.format, Format::Npm) {
            progress(0, None);
            tokio::fs::create_dir_all(&unpacked).await?;
            catalog::npm_install(harness, release, &unpacked, progress).await?;
            if !executable(harness, &unpacked).is_file() {
                bail!("The package has no {harness} executable.");
            }
            return place(&unpacked, &target).await;
        }
        fetch(release, &download, progress).await?;
        let (from, into, format) = (download.clone(), unpacked.clone(), release.format.clone());
        let name = harness.to_string();
        tokio::task::spawn_blocking(move || unpack(&name, &format, &from, &into))
            .await
            .map_err(|error| anyhow!("Unpacking failed: {error}"))??;
        verify(harness, &executable(harness, &unpacked), &release.version).await?;
        let _activation = if harness == "opencode" {
            let guard = OPENCODE_IN_USE.try_write().map_err(|_| {
                anyhow!("OpenCode is in use. Retry the update after its active chats finish.")
            })?;
            Some(guard)
        } else {
            None
        };
        if target.exists() {
            tokio::fs::remove_dir_all(&target).await.with_context(|| {
                format!("Could not replace the broken copy at {}", target.display())
            })?;
        }
        if let Some(host) = opencode_host {
            host.retire_idle_children().await?;
        }
        place(&unpacked, &target).await
    }
    .await;
    let _ = tokio::fs::remove_dir_all(&staging).await;
    result?;
    // A process may still run the previous copy of this major; another major
    // speaks another protocol and goes.
    let mut kept_previous = false;
    for (version, path) in copies(harness).await {
        let previous =
            !kept_previous && version < release.version && version.major == release.version.major;
        kept_previous |= previous;
        if version != release.version && !previous {
            let _ = tokio::fs::remove_dir_all(path).await;
        }
    }
    Ok(executable(harness, &target))
}

/// Delete every copy, once the user's own install is current. One a running
/// process holds open on Windows stays until a later pass.
pub(crate) async fn remove_all(harness: &str) {
    for (_, path) in copies(harness).await {
        let _ = tokio::fs::remove_dir_all(path).await;
    }
}

pub(crate) fn removable_key(harness: &str) -> Result<String> {
    let key = key(harness);
    if matches!(key.as_str(), "claude-code" | "codex" | "opencode") {
        bail!("This agent supports other accounts and providers. Turn it off in Settings → Agents instead.");
    }
    let runtime_only = key == "node"
        || catalog::AGENTS
            .iter()
            .any(|(id, _, _)| runtime(id) == Some(key.as_str()));
    if runtime_only || !catalog::AGENTS.iter().any(|(id, _, _)| *id == key) {
        bail!("Choose an agent installed by OpenResearch to remove.");
    }
    Ok(key)
}

pub(crate) async fn uninstall(harness: &str) -> Result<()> {
    uninstall_at(&root(), harness).await
}

async fn uninstall_at(root: &Path, harness: &str) -> Result<()> {
    let key = removable_key(harness)?;
    if std::fs::symlink_metadata(root).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
        bail!("The managed agent directory is a link. Restore it before removing an agent.");
    }
    let keys: Vec<&str> = std::iter::once(key.as_str()).chain(runtime(&key)).collect();
    for key in &keys {
        let path = root.join(key);
        if std::fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.file_type().is_symlink())
        {
            bail!("The managed {key} directory is a link. Restore it before removing the agent.");
        }
    }
    for key in keys {
        let path = root.join(key);
        match tokio::fs::remove_dir_all(&path).await {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error).with_context(|| {
                    format!(
                        "Could not remove {}. Close other apps using this agent and try again.",
                        path.display()
                    )
                })
            }
        }
    }
    Ok(())
}

/// Release directories on disk, newest first.
async fn copies(harness: &str) -> Vec<(semver::Version, PathBuf)> {
    let mut releases = Vec::new();
    let Ok(mut entries) = tokio::fs::read_dir(root().join(harness)).await else {
        return releases;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        if let Some(version) = entry
            .file_name()
            .to_str()
            .and_then(|name| semver::Version::parse(name).ok())
        {
            releases.push((version, entry.path()));
        }
    }
    releases.sort_by(|a, b| b.0.cmp(&a.0));
    releases
}

/// Held by an install for its whole run, inside its staging folder.
const STAGING_LOCK: &str = "install.lock";

/// Remove the staging folders interrupted installs left behind. A folder whose lock nobody holds
/// is abandoned; one without a lock is an older orx's, perhaps still installing, so it gets an hour.
fn sweep_staging(parent: &Path) {
    let Ok(entries) = std::fs::read_dir(parent) else {
        return;
    };
    let older_than = |path: &Path, limit: Duration| {
        std::fs::metadata(path)
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age > limit)
    };
    for entry in entries.flatten() {
        if !entry.file_name().to_string_lossy().starts_with(".staging-") {
            continue;
        }
        let staging = entry.path();
        let lock = staging.join(STAGING_LOCK);
        let abandoned = match std::fs::File::open(&lock) {
            Ok(file) => match file.try_lock() {
                Ok(()) => {
                    drop(crate::file_lock::FileLock::new(file));
                    // An install creates its lock a moment before taking it.
                    older_than(&lock, Duration::from_secs(10))
                }
                Err(_) => false,
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                older_than(&staging, Duration::from_secs(60 * 60))
            }
            Err(_) => false,
        };
        if abandoned {
            let _ = std::fs::remove_dir_all(&staging);
        }
    }
}

async fn fetch(
    release: &Release,
    path: &Path,
    progress: &mut (dyn FnMut(u64, Option<u64>) + Send),
) -> Result<()> {
    let response = client()?
        .get(&release.url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .with_context(|| format!("Could not download {}", release.url))?;
    let total = response.content_length();
    let mut file = tokio::fs::File::create(path)
        .await
        .with_context(|| format!("Could not create {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut sha512 = sha2::Sha512::new();
    let mut received = 0;
    let mut body = response.bytes_stream();
    while let Some(chunk) = body.next().await {
        let chunk = chunk.context("The download was interrupted")?;
        hasher.update(&chunk);
        sha512.update(&chunk);
        file.write_all(&chunk).await?;
        received += chunk.len() as u64;
        progress(received, total);
    }
    file.flush().await?;
    let actual = if release.sha256.starts_with("sha512:") {
        format!("sha512:{:x}", sha512.finalize())
    } else {
        format!("{:x}", hasher.finalize())
    };
    if !release.sha256.is_empty() && actual != release.sha256 {
        bail!("The download does not match its published SHA-256.");
    }
    Ok(())
}

fn unpack(harness: &str, format: &Format, archive: &Path, into: &Path) -> Result<()> {
    std::fs::create_dir_all(into)?;
    let file = std::io::BufReader::new(std::fs::File::open(archive)?);
    let bin = executable(harness, into);
    match format {
        Format::Npm => bail!("npm packages require the managed runtime"),
        Format::Raw => {
            std::fs::copy(archive, &bin)?;
        }
        Format::Zstd(sha256) => {
            let mut decoder = ruzstd::decoding::StreamingDecoder::new(file)
                .map_err(|error| anyhow!("The download is not zstd: {error}"))?;
            let mut out = std::fs::File::create(&bin)?;
            let mut hasher = Sha256::new();
            let mut buffer = vec![0; 1 << 20];
            loop {
                let read = decoder.read(&mut buffer)?;
                if read == 0 {
                    break;
                }
                hasher.update(&buffer[..read]);
                out.write_all(&buffer[..read])?;
            }
            out.flush()?;
            if format!("{:x}", hasher.finalize()) != *sha256 {
                bail!("The unpacked executable does not match its published SHA-256.");
            }
        }
        Format::TarGz => tar::Archive::new(flate2::read::GzDecoder::new(file))
            .unpack(into)
            .context("Could not unpack the download")?,
        Format::Zip => zip::ZipArchive::new(file)
            .and_then(|mut archive| archive.extract(into))
            .context("Could not unpack the download")?,
    }
    if !bin.is_file() {
        let entries = std::fs::read_dir(into)?.collect::<std::io::Result<Vec<_>>>()?;
        if entries.len() == 1 && entries[0].path().is_dir() {
            let nested = entries[0].path();
            for entry in std::fs::read_dir(&nested)? {
                let entry = entry?;
                std::fs::rename(entry.path(), into.join(entry.file_name()))?;
            }
            std::fs::remove_dir(nested)?;
        }
        if harness == "antigravity" && into.join("antigravity").is_file() {
            std::fs::rename(into.join("antigravity"), &bin)?;
        }
        let packaged = into.join("bin").join(bin.file_name().unwrap());
        if harness == "opencode" && packaged.is_file() {
            std::fs::rename(packaged, &bin)?;
            std::fs::remove_dir(into.join("bin"))?;
        }
    }
    if !bin.is_file() {
        bail!("The download has no {}.", bin.display());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

/// Runs the unpacked executable, which must name the version it was downloaded as.
pub(crate) async fn verify(harness: &str, bin: &Path, version: &semver::Version) -> Result<()> {
    let reported = if harness == "opencode" {
        // OpenCode writes state on any run, so it answers in a scratch home.
        crate::local::opencode::resolve_binary_at(bin.to_path_buf())
            .await?
            .version
    } else {
        let home = crate::local::git::TemporaryDirectory::new("orx-agent-verify")?;
        let mut command = crate::process::tokio_command(bin);
        command
            .env("HOME", home.path())
            .env("USERPROFILE", home.path());
        for name in [
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "XDG_CACHE_HOME",
            "XDG_STATE_HOME",
        ] {
            command.env(name, home.path().join(name));
        }
        command
            .arg("--version")
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::null());
        let output = super::detect_spawn_output_timed(command, Duration::from_secs(60))
            .await
            .ok_or_else(|| anyhow!("The downloaded {harness} did not answer `--version`."))?
            .with_context(|| format!("Could not run the downloaded {harness}"))?;
        if !output.status.success() {
            bail!(
                "The downloaded {harness} failed `--version`: {}",
                output.status
            );
        }
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    if parse(&reported).as_ref() != Some(version) {
        bail!(
            "The downloaded {harness} reports {:?} instead of {version}.",
            reported.trim()
        );
    }
    Ok(())
}

/// Retried: antivirus and the search indexer briefly hold files that were just unpacked.
async fn place(unpacked: &Path, target: &Path) -> Result<()> {
    let mut attempt = 0;
    loop {
        match tokio::fs::rename(unpacked, target).await {
            Ok(()) => return Ok(()),
            // Another orx process finished the same release first.
            Err(_) if target.is_dir() => return Ok(()),
            Err(_) if attempt < 4 => {
                attempt += 1;
                tokio::time::sleep(Duration::from_millis(500 * attempt)).await;
            }
            Err(error) => {
                return Err(error).with_context(|| {
                    format!("Could not move the release into {}", target.display())
                })
            }
        }
    }
}

async fn get_json(client: &reqwest::Client, url: &str) -> Result<Value> {
    client
        .get(url)
        .header("accept", "application/json")
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .with_context(|| format!("Could not reach {url}"))?
        .json()
        .await
        .with_context(|| format!("Could not read {url}"))
}

fn client() -> Result<reqwest::Client> {
    crate::net::remote_client()
        .user_agent(crate::local::github::UA)
        .connect_timeout(Duration::from_secs(20))
        // Per read, not total: a slow link must still finish a 170 MB download.
        .read_timeout(Duration::from_secs(60))
        .build()
        .context("Could not create an HTTP client")
}
