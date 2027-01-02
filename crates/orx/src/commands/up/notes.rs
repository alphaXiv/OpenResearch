use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::{Query, Request, State};
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post, put};
use serde_json::{json, Map, Value};
use sha2::{Digest as _, Sha256};

macro_rules! ensure {
    ($($c:expr => $e:expr);+ $(;)?) => { $(if !($c) { return Err($e); })+ };
}
pub(super) mod assets;
pub(super) mod components;
pub(super) mod history;
pub(super) mod proxy;
pub(crate) mod storage;
pub(super) type Bridge = State<Arc<NotesBridge>>;
pub(super) type Q = Query<std::collections::HashMap<String, String>>;
pub(crate) type NotesRes<T = Response> = Result<T, NotesError>;
#[derive(Debug)]
pub(crate) struct NotesError(pub(super) StatusCode, pub(super) Value);
impl NotesError {
    pub(crate) fn msg(st: StatusCode, m: impl std::fmt::Display) -> Self {
        Self(st, json!({ "error": m.to_string() }))
    }
    pub(crate) fn bad(m: impl std::fmt::Display) -> Self {
        Self::msg(StatusCode::BAD_REQUEST, m)
    }
    pub(super) fn merge(mut self, ex: Value) -> Self {
        if let (Some(d), Value::Object(s)) = (self.1.as_object_mut(), ex) {
            for (k, v) in s {
                d.entry(k).or_insert(v);
            }
        }
        self
    }
}
impl std::fmt::Display for NotesError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.1["error"].as_str().unwrap_or("Notes error."))
    }
}
impl std::error::Error for NotesError {}
macro_rules! impl_err {
    ($($t:ty);*) => {$(impl From<$t> for NotesError {
        fn from(e: $t) -> Self { Self::msg(StatusCode::INTERNAL_SERVER_ERROR, e) }
    })*};
}
impl_err!(std::io::Error; serde_json::Error; axum::http::Error; anyhow::Error);
impl IntoResponse for NotesError {
    fn into_response(self) -> Response {
        let b = serde_json::to_string(&self.1).unwrap_or_else(|_| "{}".into());
        let ct = (header::CONTENT_TYPE, "application/json; charset=utf-8");
        (self.0, [ct, (header::CACHE_CONTROL, "no-store")], b).into_response()
    }
}
pub(super) fn json_ok(v: &Value) -> Response {
    NotesError(StatusCode::OK, v.clone()).into_response()
}
pub(super) fn hdr<'a>(h: &'a HeaderMap, k: &str) -> &'a str {
    h.get(k).and_then(|v| v.to_str().ok()).map_or("", str::trim)
}
pub(super) fn qstr<'a>(q: &'a std::collections::HashMap<String, String>, k: &str) -> &'a str {
    q.get(k).map_or("", String::as_str)
}
pub(super) async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> NotesRes<T> + Send + 'static,
) -> NotesRes<T> {
    let e = |e| NotesError::msg(StatusCode::INTERNAL_SERVER_ERROR, e);
    tokio::task::spawn_blocking(f).await.map_err(e)?
}
pub(super) fn write_atomic(path: &Path, bytes: &[u8]) -> NotesRes<()> {
    if let Some(p) = path.parent() {
        system::paths::create_dir_all(p)?;
    }
    Ok(system::paths::atomic_write_with_mode(path, bytes, None)?)
}
pub(super) fn decode_path(raw: &str) -> NotesRes<String> {
    let e = |_| NotesError::bad("Malformed URL path.");
    urlencoding::decode(raw).map(Into::into).map_err(e)
}
pub(super) fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
pub(super) fn is_safe_note_id(id: &str) -> bool {
    let ok = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'-';
    (1..=80).contains(&id.len()) && id.bytes().all(ok)
}
pub(super) async fn read_body_bounded(b: Body, max: usize, s: &str) -> NotesRes<Vec<u8>> {
    let err = |e: axum::Error| {
        let (p, r) = (StatusCode::PAYLOAD_TOO_LARGE, StatusCode::BAD_REQUEST);
        let big = e.to_string().contains("length limit");
        NotesError::msg(if big { p } else { r }, format!("{s}: {e}"))
    };
    Ok(axum::body::to_bytes(b, max).await.map_err(err)?.to_vec())
}
pub(super) async fn read_json_object(b: Body, max: usize, s: &str) -> NotesRes<Map<String, Value>> {
    match serde_json::from_slice(&read_body_bounded(b, max, s).await?) {
        Ok(Value::Object(m)) => Ok(m),
        Ok(_) => Err(NotesError::bad(format!("{s} must be a JSON object."))),
        Err(_) => Err(NotesError::bad("Invalid JSON request body.")),
    }
}
pub(crate) struct NotesBridge {
    state_dir: PathBuf,
    components_dir: PathBuf,
    started_at_ms: i64,
    state_gate: Mutex<()>,
    history_gate: Mutex<()>,
    plugins_gate: Mutex<()>,
    events: tokio::sync::broadcast::Sender<(&'static str, i64)>,
    last_self_notes_hash: Mutex<Option<String>>,
    last_self_comp_digest: Mutex<Option<String>>,
    last_self_plugins_digest: Mutex<Option<String>>,
    proxy_caches: proxy::ProxyCaches,
}
impl NotesBridge {
    pub(crate) fn from_env() -> Self {
        let env = |k| std::env::var_os(k).filter(|v| !v.is_empty());
        let def = || {
            system::paths::data_local_dir()
                .map_or_else(system::paths::data_dir, |d| d.join("openresearch"))
        };
        let sd = env("ORX_NOTES_STATE_DIR").map_or_else(def, PathBuf::from);
        let cd = env("ORX_NOTES_COMPONENTS_DIR");
        let cd = cd.map_or_else(|| sd.join("notes-components"), PathBuf::from);
        Self::new(sd, cd)
    }
    pub(crate) fn new(state_dir: PathBuf, components_dir: PathBuf) -> Self {
        let sf = state_dir.join("notion-notes-dev.json");
        let hash = std::fs::read(sf).ok().map(|b| sha256_hex(&b));
        let digest = components::compute_components_digest(&components_dir);
        let plugins_digest =
            components::compute_plugins_fingerprint(&state_dir.join("notes-plugins"));
        Self {
            state_dir,
            components_dir,
            started_at_ms: system::now_ms(),
            state_gate: Mutex::new(()),
            history_gate: Mutex::new(()),
            plugins_gate: Mutex::new(()),
            events: tokio::sync::broadcast::channel(128).0,
            last_self_notes_hash: Mutex::new(hash),
            last_self_comp_digest: Mutex::new(Some(digest)),
            last_self_plugins_digest: Mutex::new(Some(plugins_digest)),
            proxy_caches: proxy::ProxyCaches::default(),
        }
    }
    pub(crate) fn state_file(&self) -> PathBuf {
        self.path("notion-notes-dev.json")
    }
    pub(super) fn path(&self, name: &str) -> PathBuf {
        self.state_dir.join(name)
    }
    pub(super) fn cli_commands() -> (String, String) {
        let raw = system::paths::spawnable_exe()
            .or_else(|_| std::env::current_exe())
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| "orx".into());
        let plain = !raw.is_empty()
            && raw.bytes().all(|b| {
                b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'/' | b':')
            });
        let exe = if plain {
            raw
        } else {
            system::process::sh_quote(&raw)
        };
        (format!("{exe} notes"), format!("{exe} notes mcp"))
    }
    fn with_file_lock<T>(
        &self,
        gate: &Mutex<()>,
        lock_name: &str,
        exclusive: bool,
        f: impl FnOnce() -> NotesRes<T>,
    ) -> NotesRes<T> {
        let _mem = gate
            .lock()
            .map_err(|_| NotesError::msg(StatusCode::INTERNAL_SERVER_ERROR, "Lock poisoned."))?;
        system::paths::create_dir_all(&self.state_dir)?;
        let mut oo = std::fs::OpenOptions::new();
        oo.create(true).read(true).write(true);
        let mut lock = fd_lock::RwLock::new(oo.open(self.path(lock_name))?);
        if exclusive {
            let _os = lock.write()?;
            f()
        } else {
            let _os = lock.read()?;
            f()
        }
    }
    pub(super) fn with_state_lock<T>(
        &self,
        exclusive: bool,
        f: impl FnOnce() -> NotesRes<T>,
    ) -> NotesRes<T> {
        self.with_file_lock(&self.state_gate, ".notes-state.lock", exclusive, f)
    }
    pub(super) fn with_history_lock<T>(
        &self,
        exclusive: bool,
        f: impl FnOnce() -> NotesRes<T>,
    ) -> NotesRes<T> {
        self.with_file_lock(&self.history_gate, ".notes-history.lock", exclusive, f)
    }
    pub(super) fn with_plugins_lock<T>(
        &self,
        exclusive: bool,
        f: impl FnOnce() -> NotesRes<T>,
    ) -> NotesRes<T> {
        self.with_file_lock(&self.plugins_gate, ".notes-plugins.lock", exclusive, f)
    }
    fn broadcast(&self, kind: &'static str) {
        let _ = self.events.send((kind, system::now_ms()));
    }
    fn runtime_snapshot(&self, comp_count: Option<usize>) -> Value {
        let sf = self.path("notion-notes-dev.json");
        let meta = std::fs::metadata(&sf).ok();
        let mtime = meta.as_ref().and_then(|m| {
            let t = m.modified().ok()?;
            i64::try_from(t.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis()).ok()
        });
        let cnt = comp_count.unwrap_or_else(|| {
            components::list_disk_components(&self.components_dir).map_or(0, |v| v.len())
        });
        let (cli_cmd, mcp_cmd) = Self::cli_commands();
        json!({
            "ok": true, "mode": "embedded", "uiMode": "embedded", "version": env!("CARGO_PKG_VERSION"), "gitSha": Value::Null, "gitBranch": Value::Null, "stateDir": self.state_dir.to_string_lossy(),
            "stateFile": sf.to_string_lossy(), "stateExists": meta.as_ref().is_some_and(std::fs::Metadata::is_file), "stateBytes": meta.as_ref().map_or(0, std::fs::Metadata::len), "stateMtimeMs": mtime,
            "assetsDir": self.path("notes-assets").to_string_lossy(), "componentsDir": self.components_dir.to_string_lossy(), "historyDir": self.path("notes-history").to_string_lossy(),
            "papersCacheDir": self.path("notes-papers").to_string_lossy(), "componentCount": cnt, "cliCommand": cli_cmd, "mcpCommand": mcp_cmd, "omniEnabled": false, "pid": std::process::id(), "startedAt": self.started_at_ms, "uptimeMs": (system::now_ms() - self.started_at_ms).max(0),
        })
    }
}
pub(crate) fn router(bridge: Arc<NotesBridge>) -> axum::Router {
    use {assets::*, components::*, history::*, proxy::*, storage::*};
    let hlth = || async {
        let v = json!({ "ok": true, "uiMode": "embedded", "version": env!("CARGO_PKG_VERSION"), "pid": std::process::id() });
        json_ok(&v)
    };
    let rt = |State(b): Bridge| async move {
        let c = Arc::clone(&b);
        let s = blocking(move || Ok(c.runtime_snapshot(None))).await;
        json_ok(&s.unwrap_or_else(|_| b.runtime_snapshot(Some(0))))
    };
    let (pc, dc, dh) = (put_component, delete_component, delete_history_version);
    axum::Router::new()
        .route("/health", get(hlth))
        .route("/runtime", get(rt))
        .route("/events", get(events))
        .route("/state", get(get_state).put(put_state).post(put_state))
        .route("/note", post(post_note))
        .route("/note/{id}", get(get_note))
        .route("/assets", post(post_asset))
        .route("/assets/{*name}", get(get_asset))
        .route("/components", get(list_components))
        .route("/components/{id}", put(pc).delete(dc))
        .route("/plugins", get(list_plugins).post(install_plugin))
        .route("/plugins/{id}", patch(patch_plugin).delete(delete_plugin))
        .route("/plugins/{id}/{*file}", get(get_plugin_file))
        .route("/history", get(get_history_root).post(post_history_root))
        .route("/history/{note_id}", get(get_history).post(post_history))
        .route("/history/{note_id}/{version_id}", delete(dh))
        .route("/paper-pdf", get(paper_pdf))
        .route("/paper-overview", get(paper_overview))
        .route("/unfurl", get(unfurl))
        .route("/favicon", get(favicon))
        .fallback(|| async { NotesError::msg(StatusCode::NOT_FOUND, "Notes route not found.") })
        .layer(axum::middleware::from_fn(same_origin_guard))
        .layer(axum::extract::DefaultBodyLimit::disable())
        .with_state(bridge)
}
async fn same_origin_guard(req: Request, next: axum::middleware::Next) -> Response {
    let (h, m) = (req.headers(), req.method());
    let fob = |x| NotesError::msg(StatusCode::FORBIDDEN, x).into_response();
    let s = hdr(h, "sec-fetch-site");
    if !s.is_empty() && !s.eq_ignore_ascii_case("same-origin") && !s.eq_ignore_ascii_case("none") {
        return fob("Cross-origin access denied.");
    }
    let (orig, rh) = (hdr(h, "origin"), hdr(h, "host"));
    if !orig.is_empty() && !matches!(*m, Method::GET | Method::HEAD | Method::OPTIONS) {
        let ok = url::Url::parse(orig).ok().and_then(|u| {
            let (sc, host) = (u.scheme(), u.host_str()?);
            let auth = u
                .port()
                .map_or_else(|| host.into(), |p| format!("{host}:{p}"));
            let sfx = if sc == "https" { ":443" } else { ":80" };
            let a = auth.strip_suffix(sfx).unwrap_or(&auth);
            let b = rh.strip_suffix(sfx).unwrap_or(rh);
            Some(matches!(sc, "http" | "https") && !rh.is_empty() && a.eq_ignore_ascii_case(b))
        });
        if ok != Some(true) {
            return fob("Origin mismatch.");
        }
    }
    next.run(req).await
}
