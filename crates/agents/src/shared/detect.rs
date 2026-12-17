use std::future::Future;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use crate::accounts::installs::{installed, version_of, ManagedCopy};
use crate::contract::HarnessInfo;

pub(crate) const VERSION_TIMEOUT: Duration = Duration::from_secs(10);

fn detect_spawn() -> &'static tokio::sync::Semaphore {
    static SPAWN: std::sync::OnceLock<tokio::sync::Semaphore> = std::sync::OnceLock::new();
    SPAWN.get_or_init(|| {
        let lanes = std::env::var("ORX_DETECT_MAX_SPAWNS")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .filter(|&n| n > 0)
            .unwrap_or(8);
        tokio::sync::Semaphore::new(lanes)
    })
}

pub async fn detect_spawn_permit() -> tokio::sync::SemaphorePermit<'static> {
    detect_spawn()
        .acquire()
        .await
        .expect("detect spawn semaphore never closes")
}

pub async fn spawn_with_permit(
    mut cmd: tokio::process::Command,
    permit: tokio::sync::SemaphorePermit<'static>,
) -> std::io::Result<(tokio::process::Child, tokio::sync::SemaphorePermit<'static>)> {
    cmd.kill_on_drop(true);
    tokio::task::spawn_blocking(move || {
        spawn_retrying_busy(|| cmd.spawn()).map(|child| (child, permit))
    })
    .await?
}

/// On Unix, `execve` reports ETXTBSY while the target inode has an open
/// writer anywhere — a sibling fork still holding an inherited fd, a
/// just-written file, an installer replacing the binary in place. The window
/// is milliseconds; wait out ~0.8s of escalating beats rather than report a
/// healthy binary as broken. Only `ExecutableFileBusy` retries: other kinds
/// are either conclusive (NotFound/PermissionDenied) or mean real resource
/// pressure a tight retry would worsen.
pub fn spawn_retrying_busy<T>(mut spawn: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    let mut backoff = Duration::from_millis(25);
    let mut retries = 5;
    loop {
        match spawn() {
            Err(e) if e.kind() == ErrorKind::ExecutableFileBusy && retries > 0 => {
                retries -= 1;
                std::thread::sleep(backoff);
                backoff *= 2;
            }
            result => return result,
        }
    }
}

pub async fn detect_spawn_output_timed(
    mut cmd: tokio::process::Command,
    within: Duration,
) -> Option<std::io::Result<std::process::Output>> {
    tokio::spawn(async move {
        let permit = detect_spawn_permit().await;
        let deadline = tokio::time::Instant::now() + within;
        // `Command::output` implied these; `spawn` leaves them inherited.
        cmd.stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        match tokio::time::timeout_at(deadline, spawn_with_permit(cmd, permit)).await {
            Ok(Ok((child, _permit))) => system::process::agent_output_by(child, deadline).await,
            Ok(Err(error)) => Some(Err(error)),
            Err(_) => None,
        }
    })
    .await
    .unwrap_or_else(|error| Some(Err(std::io::Error::other(error))))
}

pub enum ModelView {}

impl schemars::JsonSchema for ModelView {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "HarnessModel".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let choices = generator.subschema_for::<Vec<crate::options::OptionChoice>>();
        schemars::json_schema!({
            "type": "object",
            "properties": {
                "id": { "type": "string" },
                "contextWindow": { "type": "integer" },
                "reasoningLevels": choices,
                "displayName": { "type": "string" },
                "description": { "type": "string" },
                "defaultReasoningLevel": { "type": "string" },
                "serviceTiers": choices,
                "imageInput": { "type": "boolean" },
                "resolvedModel": { "type": "string" },
                "free": { "type": "boolean" },
                "icon": generator.subschema_for::<crate::accounts::profiles::IconImage>(),
                "parsed": generator.subschema_for::<crate::models::names::ModelName>(),
            },
            "required": ["id", "parsed"],
        })
    }
}

impl HarnessInfo {
    pub(crate) fn record_bin(&mut self, copy: &ManagedCopy, bin: &Path, probe: BinProbe) {
        self.installed = true;
        self.bin_path = Some(bin.to_string_lossy().into_owned());
        self.managed = version_of(copy, bin).is_some();
        match probe {
            BinProbe::Answered(version) => self.version = version,
            BinProbe::Broken(evidence) => {
                self.install_broken = true;
                eprintln!("orx up: {} --version failed: {evidence}", bin.display());
            }
            BinProbe::Unknown => {}
        }
    }
}

/// Dereference symlinks to the real installed binary. Installers commonly drop
/// a lone symlink into `~/.local/bin`, but some CLIs locate sibling helper
/// executables relative to the path they were *invoked as*, without resolving
/// symlinks — codex >= 0.144 launches `codex-code-mode-host` this way and every
/// command fails with "No such file or directory" when codex is spawned via the
/// symlink. Spawning the resolved path keeps helpers real siblings. Best-effort:
/// a path that can't be resolved is returned unchanged.
pub(crate) fn resolve_symlinks(path: PathBuf) -> PathBuf {
    system::paths::canonicalize(&path).unwrap_or(path)
}

pub(crate) async fn select_working(
    copy: &'static ManagedCopy,
    candidates: Vec<PathBuf>,
    minimum: Option<(u64, u64, u64)>,
) -> Option<(PathBuf, BinProbe)> {
    let selected = select_working_from(candidates, minimum, Some(copy), installed(copy)).await;
    if let Some((path, _)) = &selected {
        remember_selected(copy.key, path);
    }
    selected
}

pub(crate) fn remember_selected(key: &'static str, path: &Path) {
    selected_bins()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(key, path.to_path_buf());
}

pub(crate) fn selected_bin(
    key: &str,
    copy: Option<&ManagedCopy>,
    candidates: Vec<PathBuf>,
) -> Option<PathBuf> {
    let managed = copy.and_then(installed).map(|(bin, _)| bin);
    remembered_bin(key)
        .filter(|path| candidates.contains(path) || managed.as_ref() == Some(path))
        .or(managed)
        .or_else(|| candidates.into_iter().next())
}

pub(crate) fn remembered_bin(key: &str) -> Option<PathBuf> {
    selected_bins()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(key)
        .cloned()
        .filter(|path| path.exists())
}

fn selected_bins() -> &'static std::sync::Mutex<std::collections::HashMap<&'static str, PathBuf>> {
    static SELECTED: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<&'static str, PathBuf>>,
    > = std::sync::OnceLock::new();
    SELECTED.get_or_init(Default::default)
}

pub(crate) async fn select_working_from(
    candidates: Vec<PathBuf>,
    minimum: Option<(u64, u64, u64)>,
    copy: Option<&ManagedCopy>,
    managed: Option<(PathBuf, semver::Version)>,
) -> Option<(PathBuf, BinProbe)> {
    let candidates = unique(candidates);
    let probes = futures::future::join_all(candidates.iter().map(|c| probe_bin(c, copy))).await;
    let mut fallback: Option<(PathBuf, BinProbe)> = None;
    let mut working = None;
    for (candidate, probe) in candidates.into_iter().zip(probes) {
        let version = match &probe {
            BinProbe::Answered(version) => version.as_deref().and_then(parse_version),
            BinProbe::Unknown | BinProbe::Broken(_) => {
                fallback.get_or_insert((candidate, probe));
                continue;
            }
        };
        if minimum.is_some_and(|min| version.is_none_or(|version| version < min)) {
            if !matches!(fallback, Some((_, BinProbe::Answered(_)))) {
                fallback = Some((candidate, probe));
            }
            continue;
        }
        working = Some((candidate, probe));
        break;
    }
    let Some((managed, version)) = managed else {
        return working.or(fallback);
    };
    let own = working.as_ref().and_then(|(_, probe)| match probe {
        BinProbe::Answered(Some(line)) => crate::accounts::installs::parse(line),
        _ => None,
    });
    if own.is_some_and(|own| own >= version) {
        return working;
    }
    let probe = probe_bin(&managed, copy).await;
    match probe {
        BinProbe::Answered(_) => Some((managed, probe)),
        _ => working.or(fallback).or(Some((managed, probe))),
    }
}

pub fn unique(mut candidates: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen = std::collections::HashSet::new();
    candidates.retain(|path| {
        seen.insert(system::paths::canonicalize(path).unwrap_or_else(|_| path.clone()))
    });
    candidates
}

pub(crate) async fn select_and_speculate<F, Fut, Out>(
    copy: &'static ManagedCopy,
    candidates: Vec<PathBuf>,
    minimum: Option<(u64, u64, u64)>,
    probes: F,
) -> (Option<(PathBuf, BinProbe)>, Option<Out>)
where
    F: Fn(PathBuf) -> Fut,
    Fut: Future<Output = Out>,
{
    let key = copy.key;
    let spec_bin = selected_bin(key, Some(copy), candidates.clone());
    let speculated = spec_bin.clone().map(&probes);
    let (selected, speculated) = tokio::join!(
        timed_probe(key, "select", select_working(copy, candidates, minimum)),
        async move {
            match speculated {
                Some(fut) => Some(timed_probe(key, "spec", fut).await),
                None => None,
            }
        },
    );
    match selected {
        Some((bin, probe)) => {
            let hit = spec_bin.as_ref() == Some(&bin);
            if detect_timing() {
                eprintln!(
                    "orx detect: {key} spec {} (spec={:?} selected={:?})",
                    if hit { "hit" } else { "miss" },
                    spec_bin,
                    bin
                );
            }
            let out = match speculated.filter(|_| hit) {
                Some(out) => Some(out),
                None => Some(timed_probe(key, "spec", probes(bin.clone())).await),
            };
            (Some((bin, probe)), out)
        }
        None => (None, None),
    }
}

pub(crate) async fn record_selected(
    info: &mut HarnessInfo,
    snapshot: bool,
    copy: &'static ManagedCopy,
    discover: impl FnOnce() -> Option<PathBuf>,
    working: impl Future<Output = Option<(PathBuf, BinProbe)>>,
) {
    let selected = if snapshot {
        discover().map(|bin| (bin, BinProbe::Unknown))
    } else {
        timed_probe(copy.key, "select", working).await
    };
    if let Some((bin, probe)) = selected {
        remember_selected(copy.key, &bin);
        info.record_bin(copy, &bin, probe);
    }
}

#[derive(Debug)]
pub(crate) enum BinProbe {
    Answered(Option<String>),
    Broken(String),
    Unknown,
}

pub fn detect_timing() -> bool {
    std::env::var_os("ORX_DETECT_TIMING").is_some()
}

pub async fn timed_probe<T>(
    harness: &'static str,
    probe: &'static str,
    fut: impl Future<Output = T>,
) -> T {
    let timing = detect_timing();
    let start_ms = timing.then(|| detect_epoch().elapsed().as_millis());
    let start = std::time::Instant::now();
    let out = fut.await;
    if timing {
        eprintln!(
            "orx detect: probe {harness} {probe} took {}ms (start {}ms)",
            start.elapsed().as_millis(),
            start_ms.unwrap_or(0),
        );
    }
    out
}

fn detect_epoch() -> std::time::Instant {
    static EPOCH: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    *EPOCH.get_or_init(std::time::Instant::now)
}

fn path_version(bin: &Path) -> Option<String> {
    let bin_dir = bin.parent()?.file_name()?.to_str()?;
    if !bin_dir.eq_ignore_ascii_case("bin") {
        return None;
    }
    let release = bin.parent()?.parent()?.file_name()?.to_str()?;
    let (version, _triple) = release.split_once('-')?;
    semver::Version::parse(version).ok()?;
    Some(version.to_string())
}

#[cfg(windows)]
fn pe_version(bin: &Path) -> Option<String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW, VS_FIXEDFILEINFO,
    };
    if !bin
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.to_ascii_lowercase().starts_with("claude"))
    {
        return None;
    }
    let wide: Vec<u16> = bin.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: `wide` and `root` are NUL-terminated and `data` is a buffer of the size Windows
    // reported, all outliving the calls; VerQueryValueW points `info` into `data`, and the read
    // below happens only after checking `info` is non-null with room for a VS_FIXEDFILEINFO.
    unsafe {
        let size = GetFileVersionInfoSizeW(wide.as_ptr(), std::ptr::null_mut());
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        if GetFileVersionInfoW(wide.as_ptr(), 0, size, data.as_mut_ptr().cast()) == 0 {
            return None;
        }
        let mut info: *mut core::ffi::c_void = std::ptr::null_mut();
        let mut len = 0u32;
        let root: Vec<u16> = "\\".encode_utf16().chain(Some(0)).collect();
        if VerQueryValueW(data.as_ptr().cast(), root.as_ptr(), &mut info, &mut len) == 0
            || info.is_null()
            || (len as usize) < size_of::<VS_FIXEDFILEINFO>()
        {
            return None;
        }
        let ffi = std::ptr::read_unaligned(info as *const VS_FIXEDFILEINFO);
        let ms = ffi.dwFileVersionMS;
        let ls = ffi.dwFileVersionLS;
        Some(format!("{}.{}.{}", ms >> 16, ms & 0xffff, ls >> 16))
    }
}

#[cfg(not(windows))]
fn pe_version(_bin: &Path) -> Option<String> {
    None
}

pub(crate) fn is_broken_spawn_io(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::NotFound | ErrorKind::PermissionDenied | ErrorKind::IsADirectory
    ) || {
        #[cfg(unix)]
        {
            error.raw_os_error() == Some(libc::ENOEXEC)
        }
        #[cfg(windows)]
        {
            error.raw_os_error() == Some(193)
        }
        #[cfg(not(any(unix, windows)))]
        {
            false
        }
    }
}

pub(crate) async fn probe_bin(bin: &Path, copy: Option<&ManagedCopy>) -> BinProbe {
    let managed = copy.is_some_and(|copy| version_of(copy, bin).is_some());
    if !managed {
        if let Some(version) = path_version(bin).or_else(|| pe_version(bin)) {
            return BinProbe::Answered(Some(version));
        }
    }
    let mut cmd = system::process::tokio_command(bin);
    cmd.arg("--version").stdin(std::process::Stdio::null());
    crate::shared::prepare_env(&mut cmd);
    cmd.env("NO_COLOR", "1");
    let Some(result) = detect_spawn_output_timed(cmd, VERSION_TIMEOUT).await else {
        return BinProbe::Unknown;
    };
    let out = match result {
        Ok(out) => out,
        Err(error) => {
            return if is_broken_spawn_io(&error) {
                broken(&error.to_string())
            } else {
                BinProbe::Unknown
            };
        }
    };
    if managed && !out.status.success() {
        return broken(&String::from_utf8_lossy(&out.stderr));
    }
    let version = String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()
        .map(str::trim)
        .filter(|line| line.chars().any(|c| c.is_ascii_digit()))
        .map(str::to_string);
    if version.is_none() && !out.status.success() {
        return broken(&String::from_utf8_lossy(&out.stderr));
    }
    BinProbe::Answered(version)
}

fn broken(evidence: &str) -> BinProbe {
    BinProbe::Broken(
        evidence
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("no output")
            .to_string(),
    )
}

pub(crate) async fn bin_version(bin: &Path, copy: &ManagedCopy) -> Option<String> {
    match probe_bin(bin, Some(copy)).await {
        BinProbe::Answered(version) => version,
        BinProbe::Broken(_) | BinProbe::Unknown => None,
    }
}

pub(crate) fn api_key(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

pub(crate) fn read_json(path: PathBuf) -> Option<Value> {
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

pub(crate) fn nonempty_str(v: &Value, key: &str) -> Option<String> {
    v.get(key)?
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

pub(crate) fn jwt_payload(token: &str) -> Option<Value> {
    use base64::Engine as _;
    let payload = token.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload)
        .ok()?;
    serde_json::from_slice(&bytes).ok()
}

pub(crate) fn parse_version(version: &str) -> Option<(u64, u64, u64)> {
    version.split_whitespace().find_map(|token| {
        let mut parts = token.splitn(3, '.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next()?.parse().ok()?;
        let patch = parts
            .next()?
            .split(|c: char| !c.is_ascii_digit())
            .next()?
            .parse()
            .ok()?;
        Some((major, minor, patch))
    })
}
