use std::future::Future;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::kit::copies::{installed, version_of, ManagedCopy};

pub(super) const VERSION_TIMEOUT: Duration = Duration::from_secs(10);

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

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum HarnessAuthState {
    Ready,
    NeedsLogin,
    #[default]
    Unknown,
    Unsupported,
}

pub enum ModelView {}

impl schemars::JsonSchema for ModelView {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "HarnessModel".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let choices = generator.subschema_for::<Vec<super::options::OptionChoice>>();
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
                "icon": generator.subschema_for::<crate::kit::profiles::IconImage>(),
                "parsed": generator.subschema_for::<crate::kit::model_names::ModelName>(),
            },
            "required": ["id", "parsed"],
        })
    }
}

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
#[serde(remote = "Self", rename_all = "camelCase")]
pub struct ModelInfo {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_levels: Option<Vec<super::options::OptionChoice>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_reasoning_level: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub service_tiers: Option<Vec<super::options::OptionChoice>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_input: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved_model: Option<String>,
    #[serde(default, skip_serializing)]
    pub free: Option<bool>,
}

impl Serialize for ModelInfo {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Wire<'a> {
            #[serde(flatten, with = "ModelInfo")]
            info: &'a ModelInfo,
            free: bool,
        }
        Wire {
            info: self,
            free: self.is_free(),
        }
        .serialize(serializer)
    }
}

impl<'de> serde::Deserialize<'de> for ModelInfo {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        ModelInfo::deserialize(deserializer)
    }
}

impl ModelInfo {
    pub(super) fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            context_window: None,
            reasoning_levels: None,
            display_name: None,
            description: None,
            default_reasoning_level: None,
            service_tiers: None,
            image_input: None,
            resolved_model: None,
            free: None,
        }
    }

    pub fn is_free(&self) -> bool {
        self.free
            .unwrap_or_else(|| crate::kit::model_names::free(&self.id))
    }

    pub(super) fn with_free(mut self, free: bool) -> Self {
        self.free = Some(free);
        self
    }

    pub(super) fn with_reasoning_default(mut self, ids: &[&str], default: &str) -> Self {
        self.reasoning_levels = Some(super::options::reasoning_tiers(ids));
        self.default_reasoning_level = ids.contains(&default).then(|| default.to_string());
        self
    }

    pub(super) fn with_label(
        mut self,
        display_name: Option<&str>,
        description: Option<&str>,
    ) -> Self {
        self.display_name = display_name.map(str::to_string);
        self.description = description.map(str::to_string);
        self
    }

    pub(super) fn with_reasoning(mut self, ids: &[&str]) -> Self {
        self.reasoning_levels = Some(if ids.is_empty() {
            Vec::new()
        } else {
            super::options::reasoning_choices(ids)
        });
        self
    }

    pub(super) fn with_image_input(mut self, image_input: Option<bool>) -> Self {
        self.image_input = image_input;
        self
    }

    pub(super) fn with_service_tiers(mut self, tiers: Vec<super::options::OptionChoice>) -> Self {
        self.service_tiers = Some(tiers);
        self
    }
}

type StaticStr = &'static str;

fn deserialize_auth_method<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<StaticStr>, D::Error> {
    let raw = Option::<String>::deserialize(d)?;
    Ok(["oauth", "apiKey", "thirdParty", "local"]
        .into_iter()
        .find(|&m| raw.as_deref() == Some(m)))
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct HarnessInfo {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<crate::kit::profiles::ProfileIdentity>,
    pub name: String,
    pub installed: bool,
    pub install_broken: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bin_path: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub managed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub authenticated: bool,
    pub auth_state: HarnessAuthState,
    #[serde(
        deserialize_with = "deserialize_auth_method",
        skip_serializing_if = "Option::is_none"
    )]
    pub auth_method: Option<StaticStr>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auth_provider: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub login_eligible: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub auth_check_failed: bool,
    #[serde(skip)]
    pub auth_observation: Option<AuthProbe>,
    #[serde(skip)]
    pub cursor_status_error: Option<CursorStatusError>,
    #[serde(skip)]
    pub models_failed: bool,
    #[serde(skip)]
    pub disconnected_providers: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub org: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    pub agent_ready: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_note: Option<String>,
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub setup_url: Option<StaticStr>,
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub auth_env_key: Option<StaticStr>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub needs_connection_adapter: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub adapter_missing: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub logo: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub needs_config_repair: bool,
    pub supports_steering: bool,
    pub supports_compaction: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub catalog_pending: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub catalog_empty: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
    #[serde(skip)]
    pub configured_model: Option<String>,
    pub models: Vec<ModelInfo>,
    pub options: super::options::HarnessOptions,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub found_providers: Vec<FoundProvider>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthProbe {
    pub state: HarnessAuthState,
    pub method: Option<&'static str>,
    pub provider: Option<String>,
    pub(crate) subscription_type: Option<String>,
    pub sequence: u64,
    pub failed_check: bool,
    pub(crate) reported_method_present: bool,
    pub(crate) token: bool,
    pub credential_conflict: bool,
}

impl AuthProbe {
    pub(crate) fn unknown(sequence: u64) -> Self {
        Self {
            state: HarnessAuthState::Unknown,
            method: None,
            provider: None,
            subscription_type: None,
            sequence,
            failed_check: true,
            reported_method_present: false,
            token: false,
            credential_conflict: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorStatusError {
    Timeout,
    Process,
    UnsuccessfulExit,
    InvalidJson,
    MissingVerdict,
}

impl CursorStatusError {
    pub const ALL: [Self; 5] = [
        Self::Timeout,
        Self::Process,
        Self::UnsuccessfulExit,
        Self::InvalidJson,
        Self::MissingVerdict,
    ];

    pub fn excerpt(self) -> &'static str {
        match self {
            Self::Timeout => "Cursor status probe timed out",
            Self::Process => "Cursor status process could not run",
            Self::UnsuccessfulExit => "Cursor status exited without a usable response",
            Self::InvalidJson => "Cursor status did not return JSON",
            Self::MissingVerdict => "Cursor status response had no login verdict",
        }
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FoundProvider {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub npm: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub env: Vec<String>,
    #[serde(default)]
    pub sources: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_path: Option<PathBuf>,
    #[serde(default)]
    pub removable: bool,
}

impl HarnessInfo {
    pub(super) fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            ..Self::default()
        }
    }

    pub(super) fn with_models(mut self, models: Vec<ModelInfo>) -> Self {
        self.models = models;
        self
    }

    pub(super) fn record_bin(&mut self, copy: &ManagedCopy, bin: &Path, probe: BinProbe) {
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

    pub(super) fn ready(&self) -> bool {
        self.installed && !self.install_broken && self.authenticated
    }

    pub(super) fn broken_note(&self, fix: &str) -> String {
        format!(
            "{} is installed but failed to run. {fix}, then re-check this agent.",
            self.name
        )
    }
}

/// Dereference symlinks to the real installed binary. Installers commonly drop
/// a lone symlink into `~/.local/bin`, but some CLIs locate sibling helper
/// executables relative to the path they were *invoked as*, without resolving
/// symlinks — codex >= 0.144 launches `codex-code-mode-host` this way and every
/// command fails with "No such file or directory" when codex is spawned via the
/// symlink. Spawning the resolved path keeps helpers real siblings. Best-effort:
/// a path that can't be resolved is returned unchanged.
pub(super) fn resolve_symlinks(path: PathBuf) -> PathBuf {
    system::paths::canonicalize(&path).unwrap_or(path)
}

pub(super) async fn select_working(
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

pub(super) fn remember_selected(key: &'static str, path: &Path) {
    selected_bins()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(key, path.to_path_buf());
}

pub(super) fn selected_bin(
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

pub(super) fn remembered_bin(key: &str) -> Option<PathBuf> {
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

pub(super) async fn select_working_from(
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
        BinProbe::Answered(Some(line)) => crate::kit::copies::parse(line),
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

pub(super) async fn select_and_speculate<F, Fut, Out>(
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

pub(super) async fn record_selected(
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
pub(super) enum BinProbe {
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

pub(super) fn is_broken_spawn_io(error: &std::io::Error) -> bool {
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

pub(super) async fn probe_bin(bin: &Path, copy: Option<&ManagedCopy>) -> BinProbe {
    let managed = copy.is_some_and(|copy| version_of(copy, bin).is_some());
    if !managed {
        if let Some(version) = path_version(bin).or_else(|| pe_version(bin)) {
            return BinProbe::Answered(Some(version));
        }
    }
    let mut cmd = system::process::tokio_command(bin);
    cmd.arg("--version").stdin(std::process::Stdio::null());
    crate::kit::prepare_env(&mut cmd);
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

pub(super) async fn bin_version(bin: &Path, copy: &ManagedCopy) -> Option<String> {
    match probe_bin(bin, Some(copy)).await {
        BinProbe::Answered(version) => version,
        BinProbe::Broken(_) | BinProbe::Unknown => None,
    }
}

pub(super) fn api_key(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .or_else(|| system::synced_env::synced_env_var(key))
}

pub(super) fn read_json(path: PathBuf) -> Option<Value> {
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

pub(super) fn nonempty_str(v: &Value, key: &str) -> Option<String> {
    v.get(key)?
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

pub(super) fn jwt_payload(token: &str) -> Option<Value> {
    use base64::Engine as _;
    let payload = token.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload)
        .ok()?;
    serde_json::from_slice(&bytes).ok()
}

pub(super) fn parse_version(version: &str) -> Option<(u64, u64, u64)> {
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

pub(super) fn title_case(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}
