use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path as AxumPath, State};
use axum::http::{header, StatusCode};
use axum::response::IntoResponse;
use serde_json::{json, Map, Value};

use super::{
    blocking, decode_path, json_ok, read_json_object, sha256_hex, write_atomic, NotesBridge,
    NotesError, NotesRes,
};

const MAX_BODY: usize = 4 << 20;
const MAX_VERSIONS: usize = 10;
const RESERVED: &[&str] = &["chat-embed", "paper-reader", "chatembed", "papercard"];
const CORE_PLUGINS: &[&str] = &["chat", "paper"];

fn valid_id(id: &str) -> bool {
    let b = id.as_bytes();
    let ok = |c: &u8| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-' || *c == b'_';
    (2..=49).contains(&b.len())
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b[1..].iter().all(ok)
}
fn valid_pid(id: &str) -> bool {
    let b = id.as_bytes();
    let ok = |c: &u8| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-';
    (2..=49).contains(&b.len())
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter().all(ok)
}
fn check_id(raw: &str) -> NotesRes<String> {
    let id = decode_path(raw)?.trim().to_string();
    ensure!(!RESERVED.contains(&id.to_ascii_lowercase().as_str()) => NotesError::bad(format!("Reserved component id: {id}")));
    valid_id(&id)
        .then_some(id)
        .ok_or_else(|| NotesError::bad("Invalid component id."))
}
fn check_pid(raw: &str) -> NotesRes<String> {
    let id = decode_path(raw)?.trim().to_string();
    ensure!(!CORE_PLUGINS.contains(&id.as_str()) => NotesError::bad(format!("Core built-in plugin: {id}")));
    valid_pid(&id)
        .then_some(id)
        .ok_or_else(|| NotesError::bad("Invalid plugin id."))
}
fn nf(msg: &str) -> NotesError {
    NotesError::msg(StatusCode::NOT_FOUND, msg)
}
fn is_sym(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink())
}
fn str_of<'a>(m: &'a Map<String, Value>, k: &str) -> Option<&'a str> {
    m.get(k)?.as_str().map(str::trim).filter(|s| !s.is_empty())
}
fn parse_obj(bytes: &[u8]) -> Option<Map<String, Value>> {
    match serde_json::from_slice::<Value>(bytes).ok()? {
        Value::Object(m) => Some(m),
        _ => None,
    }
}
fn read_obj(p: &Path) -> Option<Map<String, Value>> {
    parse_obj(&std::fs::read(p).ok()?)
}
fn read_verified_plugin_file(plugin_dir: &Path, name: &str) -> NotesRes<Option<Vec<u8>>> {
    ensure!(
        !name.is_empty() && !name.contains('/') && !name.contains('\\') && name != "." && name != ".." =>
            NotesError::bad("Invalid plugin filename.")
    );
    let dir_meta = match std::fs::symlink_metadata(plugin_dir) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    if dir_meta.file_type().is_symlink() || !dir_meta.is_dir() {
        return Err(NotesError::msg(
            StatusCode::FORBIDDEN,
            "Plugin directory is not a regular directory.",
        ));
    }
    let canon_dir = system::paths::canonicalize(plugin_dir)?;
    let target = plugin_dir.join(name);
    let meta = match std::fs::symlink_metadata(&target) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    if meta.file_type().is_symlink() {
        return Err(NotesError::msg(
            StatusCode::FORBIDDEN,
            "Symlinked plugin files are not allowed.",
        ));
    }
    if !meta.is_file() {
        return Ok(None);
    }
    let canon_target = system::paths::canonicalize(&target)?;
    ensure!(
        canon_target.starts_with(&canon_dir) =>
            NotesError::msg(StatusCode::FORBIDDEN, "Path outside plugin directory.")
    );
    Ok(Some(std::fs::read(&canon_target)?))
}
fn dir_ids(dir: &Path, ok: fn(&str) -> bool) -> Vec<String> {
    let mut ids: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir() && !t.is_symlink()))
        .filter_map(|e| e.file_name().into_string().ok().filter(|n| ok(n)))
        .collect();
    ids.sort();
    ids
}
fn bump_patch(ver: Option<&str>) -> String {
    let p: Vec<&str> = ver.unwrap_or("").split('.').collect();
    let dig = |s: &str| !s.is_empty() && s.bytes().all(|x| x.is_ascii_digit());
    if let [a, b, c] = p.as_slice() {
        if dig(a) && dig(b) {
            if let Ok(n) = c.parse::<u64>() {
                return format!("{a}.{b}.{}", n + 1);
            }
        }
    }
    "1.0.1".into()
}
pub(super) fn compute_components_digest(dir: &Path) -> String {
    let mut buf = Vec::new();
    for id in dir_ids(dir, valid_id) {
        let d = dir.join(&id);
        let Ok(m) = std::fs::read(d.join("manifest.json")) else {
            continue;
        };
        buf.extend_from_slice(id.as_bytes());
        buf.push(0);
        buf.extend_from_slice(&m);
        buf.push(0);
        if let Ok(code) = std::fs::read(d.join("widget.html")) {
            buf.extend_from_slice(&code);
        }
        buf.push(b'\n');
    }
    sha256_hex(&buf)
}
fn push_file_sig(buf: &mut Vec<u8>, label: &str, p: &Path, include_bytes: bool) {
    buf.extend_from_slice(label.as_bytes());
    buf.push(0);
    if let Ok(m) = std::fs::symlink_metadata(p) {
        if !m.file_type().is_symlink() && m.is_file() {
            buf.push(1);
            buf.extend_from_slice(&m.len().to_le_bytes());
            let nanos = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0u128, |d| d.as_nanos());
            buf.extend_from_slice(&nanos.to_le_bytes());
            if include_bytes {
                if let Ok(bytes) = std::fs::read(p) {
                    buf.extend_from_slice(&bytes);
                }
            }
        }
    }
    buf.push(b'\n');
}
pub(super) fn compute_plugins_fingerprint(pdir: &Path) -> String {
    let mut buf = Vec::new();
    push_file_sig(&mut buf, "registry.json", &pdir.join("registry.json"), true);
    for id in dir_ids(pdir, valid_pid) {
        buf.extend_from_slice(id.as_bytes());
        buf.push(b':');
        let d = pdir.join(&id);
        for name in ["manifest.json", "index.js", "style.css"] {
            push_file_sig(&mut buf, name, &d.join(name), false);
        }
    }
    sha256_hex(&buf)
}
fn read_comp(dir: &Path, id: &str) -> Option<(Map<String, Value>, String)> {
    let d = valid_id(id).then(|| dir.join(id))?;
    let mut m = read_obj(&d.join("manifest.json"))?;
    m.insert("id".into(), json!(id));
    Some((
        m,
        std::fs::read_to_string(d.join("widget.html")).unwrap_or_default(),
    ))
}
fn read_comp_checked(dir: &Path, id: &str) -> NotesRes<Option<(Map<String, Value>, String)>> {
    let Some(d) = valid_id(id).then(|| dir.join(id)) else {
        return Ok(None);
    };
    let raw = match std::fs::read(d.join("manifest.json")) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let Value::Object(mut m) = serde_json::from_slice::<Value>(&raw).map_err(|e| {
        NotesError::msg(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("Stored component manifest is invalid JSON: {e}"),
        )
    })?
    else {
        return Err(NotesError::msg(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Stored component manifest must be a JSON object.",
        ));
    };
    m.insert("id".into(), json!(id));
    let code = match std::fs::read_to_string(d.join("widget.html")) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e.into()),
    };
    Ok(Some((m, code)))
}
pub(super) fn list_disk_components(dir: &Path) -> NotesRes<Vec<Value>> {
    system::paths::create_dir_all(dir)?;
    let mut items: Vec<_> = dir_ids(dir, valid_id)
        .into_iter()
        .filter_map(|id| read_comp(dir, &id))
        .map(|(m, c)| {
            (
                m.get("updatedAt").and_then(Value::as_i64).unwrap_or(0),
                json!({ "manifest": Value::Object(m), "code": c }),
            )
        })
        .collect();
    items.sort_by_key(|a| std::cmp::Reverse(a.0));
    Ok(items.into_iter().map(|(_, v)| v).collect())
}
pub(super) async fn list_components(State(b): State<Arc<NotesBridge>>) -> NotesRes {
    let dir = b.components_dir.clone();
    let comps = blocking(move || list_disk_components(&dir)).await?;
    let rt = b.runtime_snapshot(Some(comps.len()));
    let (cli_cmd, mcp_cmd) = NotesBridge::cli_commands();
    Ok(json_ok(&json!({
        "stateFile": b.path("notion-notes-dev.json").to_string_lossy(),
        "componentsDir": b.components_dir.to_string_lossy(),
        "cliCommand": cli_cmd,
        "mcpCommand": mcp_cmd,
        "components": comps,
        "runtime": rt,
    })))
}
pub(super) async fn put_component(
    State(b): State<Arc<NotesBridge>>,
    AxumPath(raw): AxumPath<String>,
    body: Body,
) -> NotesRes {
    let id = check_id(&raw)?;
    let pv = Value::Object(read_json_object(body, MAX_BODY, "Component payload").await?);
    let (inc, inc_code) = (
        pv["manifest"].as_object().cloned().unwrap_or_default(),
        pv["code"].as_str().map(String::from),
    );
    let b2 = Arc::clone(&b);
    let saved = blocking(move || {
        let dir = b2.components_dir.join(&id);
        let ex = read_comp_checked(&b2.components_dir, &id)?;
        let (cur, cur_code) = (ex.as_ref().map(|(m, _)| m), ex.as_ref().map_or("", |(_, c)| c.as_str()));
        let (next_code, cur_ver) = (inc_code.unwrap_or_else(|| cur_code.into()), cur.and_then(|m| str_of(m, "version")));
        if !cur_code.is_empty() && cur_code != next_code {
            let vdir = dir.join("versions");
            let pv: String = cur_ver.unwrap_or("1.0.0").chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' }).collect();
            write_atomic(&vdir.join(format!("{}_{pv}.html", system::now_ms())), cur_code.as_bytes())?;
            let mut snaps: Vec<_> = std::fs::read_dir(&vdir).into_iter().flatten().flatten().filter_map(|e| e.file_name().into_string().ok()).collect();
            snaps.sort();
            for s in snaps.iter().take(snaps.len().saturating_sub(MAX_VERSIONS)) { let _ = std::fs::remove_file(vdir.join(s)); }
        }
        let next_ver = match str_of(&inc, "version") { Some(v) if cur_ver != Some(v) => v.to_string(), _ if ex.is_some() => bump_patch(cur_ver), _ => "1.0.0".into() };
        let pick = |k, def: &str| -> String { str_of(&inc, k).or_else(|| cur.and_then(|c| str_of(c, k))).unwrap_or(def).into() };
        let obj = |k| inc.get(k).filter(|v| v.is_object()).or_else(|| cur?.get(k).filter(|v| v.is_object())).cloned();
        let h_in = inc.get("defaultHeight").and_then(Value::as_f64).filter(|h| h.is_finite() && *h > 0.0).map(|h| h.round() as i64);
        let height = h_in.or_else(|| cur?.get("defaultHeight")?.as_i64().filter(|h| *h > 0)).unwrap_or(180);
        let prev_ts = cur.and_then(|c| c.get("updatedAt")?.as_i64()).unwrap_or(0);
        let (slash_raw, mut m) = (pick("slashCommand", &id), cur.cloned().unwrap_or_default());
        let slash = slash_raw.trim_start_matches('/');
        m.extend(inc.clone());
        let fields = json!({
            "id": id, "name": pick("name", &id), "icon": pick("icon", "🧩"), "description": pick("description", ""),
            "slashCommand": if slash.is_empty() { id.as_str() } else { slash }, "version": next_ver,
            "defaultHeight": height, "defaultProps": obj("defaultProps").unwrap_or_else(|| json!({})), "updatedAt": system::now_ms().max(prev_ts + 1),
        });
        if let Some(f) = fields.as_object() { m.extend(f.clone()); }
        match obj("propsSchema") { Some(s) => { m.insert("propsSchema".into(), s); } None => { m.remove("propsSchema"); } }
        write_atomic(&dir.join("widget.html"), next_code.as_bytes())?;
        write_atomic(&dir.join("manifest.json"), serde_json::to_string_pretty(&m)?.as_bytes())?;
        if let Ok(mut g) = b2.last_self_comp_digest.lock() { *g = Some(compute_components_digest(&b2.components_dir)); }
        Ok(json!({ "manifest": Value::Object(m), "code": next_code }))
    }).await?;
    b.broadcast("components");
    Ok(json_ok(&json!({ "ok": true, "component": saved })))
}
pub(super) async fn delete_component(
    State(b): State<Arc<NotesBridge>>,
    AxumPath(raw): AxumPath<String>,
) -> NotesRes {
    let (id, b2) = (check_id(&raw)?, Arc::clone(&b));
    blocking(move || {
        if let Err(e) = std::fs::remove_dir_all(b2.components_dir.join(&id)) {
            ensure!(e.kind() == std::io::ErrorKind::NotFound => e.into());
        }
        if let Ok(mut g) = b2.last_self_comp_digest.lock() {
            *g = Some(compute_components_digest(&b2.components_dir));
        }
        Ok(())
    })
    .await?;
    b.broadcast("components");
    Ok(json_ok(&json!({ "ok": true })))
}
fn mtime_ms(p: &Path) -> i64 {
    let Ok(t) = std::fs::metadata(p).and_then(|m| m.modified()) else {
        return 0;
    };
    t.duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}
fn read_disabled_unlocked(pdir: &Path) -> NotesRes<BTreeSet<String>> {
    let Some(bytes) = read_verified_plugin_file(pdir, "registry.json")? else {
        return Ok(BTreeSet::new());
    };
    let Value::Object(m) = serde_json::from_slice::<Value>(&bytes)? else {
        return Err(NotesError::msg(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Invalid plugin registry JSON.",
        ));
    };
    let arr = m
        .get("disabled")
        .and_then(Value::as_array)
        .into_iter()
        .flatten();
    Ok(arr
        .filter_map(|v| v.as_str().filter(|id| valid_pid(id)).map(String::from))
        .collect())
}
fn set_disabled_unlocked(pdir: &Path, id: &str, disable: bool) -> NotesRes<BTreeSet<String>> {
    let mut dis = read_disabled_unlocked(pdir)?;
    let changed = if disable {
        dis.insert(id.into())
    } else {
        dis.remove(id)
    };
    if changed {
        let list: Vec<&str> = dis.iter().map(String::as_str).collect();
        write_atomic(
            &pdir.join("registry.json"),
            serde_json::to_string_pretty(&json!({ "disabled": list }))?.as_bytes(),
        )?;
    }
    Ok(dis)
}
fn catalog_dir() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("ORX_NOTES_CATALOG_DIR").filter(|v| !v.is_empty()) {
        let p = PathBuf::from(d);
        return p.is_dir().then_some(p);
    }
    let cwd = std::env::current_dir().ok()?;
    [
        cwd.join("note-extensions/dist"),
        cwd.join("note-extensions"),
    ]
    .into_iter()
    .find(|p| p.is_dir())
}
fn read_plugin(pdir: &Path, id: &str, dis: &BTreeSet<String>) -> Option<Value> {
    let d = valid_pid(id).then(|| pdir.join(id))?;
    let m_bytes = read_verified_plugin_file(&d, "manifest.json").ok()??;
    let mut m = parse_obj(&m_bytes)?;
    let _ep_bytes = read_verified_plugin_file(&d, "index.js").ok()??;
    m.insert("id".into(), json!(id));
    let (mp, ep, sp) = (
        d.join("manifest.json"),
        d.join("index.js"),
        d.join("style.css"),
    );
    let ev = mtime_ms(&ep).max(mtime_ms(&mp));
    let has_style = read_verified_plugin_file(&d, "style.css")
        .ok()
        .flatten()
        .is_some();
    let style = has_style.then(|| format!("/__notes/plugins/{id}/style.css?v={}", mtime_ms(&sp)));
    let entry = format!("/__notes/plugins/{id}/index.js?v={ev}");
    Some(
        json!({ "manifest": Value::Object(m), "enabled": !dis.contains(id), "updatedAt": ev, "entryUrl": entry, "styleUrl": style }),
    )
}
fn list_catalog(
    cdir: Option<&Path>,
    inst: &BTreeSet<String>,
    dis: &BTreeSet<String>,
) -> Vec<Value> {
    let Some(dir) = cdir else { return Vec::new() };
    let mut rows = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(fname) = e.file_name().into_string() else {
            continue;
        };
        if !fname.ends_with(".orxplugin") {
            continue;
        }
        let Ok(Some(bytes)) = read_verified_plugin_file(dir, &fname) else {
            continue;
        };
        let Some(pkg) = parse_obj(&bytes) else {
            continue;
        };
        let Some(mut m) = pkg.get("manifest").and_then(Value::as_object).cloned() else {
            continue;
        };
        let Some(id) = str_of(&m, "id").map(String::from) else {
            continue;
        };
        if !valid_pid(&id) || CORE_PLUGINS.contains(&id.as_str()) {
            continue;
        }
        m.insert("id".into(), json!(id));
        let ok = inst.contains(&id);
        rows.push((id.clone(), json!({ "manifest": Value::Object(m), "fileName": fname, "installed": ok, "enabled": ok && !dis.contains(&id) })));
    }
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    rows.into_iter().map(|(_, v)| v).collect()
}
impl NotesBridge {
    pub(crate) fn list_plugins_sync(&self) -> NotesRes<Value> {
        let pdir = self.path("notes-plugins");
        self.with_plugins_lock(false, || {
            system::paths::create_dir_all(&pdir)?;
            let (dis, ids) = (read_disabled_unlocked(&pdir)?, dir_ids(&pdir, valid_pid));
            let installed: Vec<Value> = ids
                .iter()
                .filter_map(|id| read_plugin(&pdir, id, &dis))
                .collect();
            let (inst, cdir) = (ids.into_iter().collect::<BTreeSet<_>>(), catalog_dir());
            let catalog = list_catalog(cdir.as_deref(), &inst, &dis);
            let cdir_s = cdir.map(|p| p.to_string_lossy().into_owned());
            Ok(json!({
                "pluginsDir": pdir.to_string_lossy(),
                "catalogDir": cdir_s,
                "installed": installed,
                "catalog": catalog,
            }))
        })
    }
    pub(crate) fn install_plugin_sync(&self, raw: Map<String, Value>) -> NotesRes<Value> {
        let pdir = self.path("notes-plugins");
        self.with_plugins_lock(true, || {
            system::paths::create_dir_all(&pdir)?;
            let pkg = if let Some(cid_raw) = str_of(&raw, "installFromCatalogId") {
                let cid = check_pid(cid_raw)?;
                let cdir = catalog_dir().ok_or_else(|| nf("Plugin catalog not found."))?;
                let bytes = read_verified_plugin_file(&cdir, &format!("{cid}.orxplugin"))?
                    .ok_or_else(|| nf("Catalog package not found."))?;
                parse_obj(&bytes)
                    .ok_or_else(|| NotesError::bad("Invalid catalog package JSON."))?
            } else {
                raw
            };
            ensure!(str_of(&pkg, "format").is_none_or(|f| f == "orxplugin/v1") => NotesError::bad("Unsupported plugin format."));
            let mut m = pkg
                .get("manifest")
                .and_then(Value::as_object)
                .cloned()
                .ok_or_else(|| NotesError::bad("Missing manifest."))?;
            let id = check_pid(str_of(&m, "id").unwrap_or(""))?;
            let js = pkg
                .get("entryJs")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| NotesError::bad("Missing entryJs."))?;
            m.insert("id".into(), json!(id));
            if str_of(&m, "name").is_none() {
                m.insert("name".into(), json!(id));
            }
            if str_of(&m, "version").is_none() {
                m.insert("version".into(), json!("1.0.0"));
            }
            let d = pdir.join(&id);
            ensure!(!is_sym(&d) => NotesError::msg(StatusCode::FORBIDDEN, "Plugin path cannot be a symlink."));
            let sp = d.join("style.css");
            write_atomic(&d.join("index.js"), js.as_bytes())?;
            if let Some(css) = pkg
                .get("styleCss")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            {
                write_atomic(&sp, css.as_bytes())?;
            } else if sp.exists() {
                let _ = std::fs::remove_file(&sp);
            }
            write_atomic(
                &d.join("manifest.json"),
                serde_json::to_string_pretty(&Value::Object(m))?.as_bytes(),
            )?;
            let dis = set_disabled_unlocked(&pdir, &id, false)?;
            if let Ok(mut g) = self.last_self_plugins_digest.lock() {
                *g = Some(compute_plugins_fingerprint(&pdir));
            }
            read_plugin(&pdir, &id, &dis).ok_or_else(|| {
                NotesError::msg(StatusCode::INTERNAL_SERVER_ERROR, "Plugin read failed.")
            })
        })
    }
    pub(crate) fn install_plugin_target_sync(&self, target: &str) -> NotesRes<Value> {
        let trimmed = target.trim();
        ensure!(!trimmed.is_empty() => NotesError::bad("Plugin file path or catalog id is required."));
        let path = Path::new(trimmed);
        if let Ok(meta) = std::fs::symlink_metadata(path) {
            ensure!(!meta.file_type().is_symlink() => NotesError::msg(StatusCode::FORBIDDEN, "Symlinked plugin package is not allowed."));
            if meta.is_file() {
                let bytes = std::fs::read(path)?;
                let pkg = parse_obj(&bytes)
                    .ok_or_else(|| NotesError::bad("Invalid .orxplugin package JSON."))?;
                return self.install_plugin_sync(pkg);
            }
        }
        ensure!(
            !trimmed.contains('/') && !trimmed.contains('\\') && !trimmed.ends_with(".orxplugin") =>
                nf(&format!("Plugin package not found: {trimmed}"))
        );
        let cid = check_pid(trimmed)?;
        let mut raw = Map::new();
        raw.insert("installFromCatalogId".into(), json!(cid));
        self.install_plugin_sync(raw)
    }
    pub(crate) fn set_plugin_enabled_sync(&self, raw_id: &str, enabled: bool) -> NotesRes<Value> {
        let id = check_pid(raw_id)?;
        let pdir = self.path("notes-plugins");
        self.with_plugins_lock(true, || {
            let d = pdir.join(&id);
            ensure!(
                read_verified_plugin_file(&d, "manifest.json")?.is_some() =>
                    nf("Plugin not installed.")
            );
            set_disabled_unlocked(&pdir, &id, !enabled)?;
            if let Ok(mut g) = self.last_self_plugins_digest.lock() {
                *g = Some(compute_plugins_fingerprint(&pdir));
            }
            Ok(json!({ "ok": true, "id": id, "enabled": enabled }))
        })
    }
    pub(crate) fn delete_plugin_sync(&self, raw_id: &str) -> NotesRes<Value> {
        let id = check_pid(raw_id)?;
        let pdir = self.path("notes-plugins");
        self.with_plugins_lock(true, || {
            let d = pdir.join(&id);
            if let Err(e) = std::fs::remove_dir_all(&d) {
                ensure!(e.kind() == std::io::ErrorKind::NotFound => e.into());
            }
            set_disabled_unlocked(&pdir, &id, false)?;
            if let Ok(mut g) = self.last_self_plugins_digest.lock() {
                *g = Some(compute_plugins_fingerprint(&pdir));
            }
            Ok(json!({ "ok": true, "id": id }))
        })
    }
}
pub(super) async fn list_plugins(State(b): State<Arc<NotesBridge>>) -> NotesRes {
    let out = blocking(move || b.list_plugins_sync()).await?;
    Ok(json_ok(&out))
}
pub(super) async fn get_plugin_file(
    State(b): State<Arc<NotesBridge>>,
    AxumPath((raw_id, raw_file)): AxumPath<(String, String)>,
) -> NotesRes {
    let (id, file) = (decode_path(&raw_id)?, decode_path(&raw_file)?);
    ensure!(valid_pid(&id) => NotesError::bad("Invalid plugin id."));
    let pkg_name = format!("{id}.orxplugin");
    let ct = match file.as_str() {
        "index.js" => "application/javascript; charset=utf-8",
        "style.css" => "text/css; charset=utf-8",
        "manifest.json" => "application/json; charset=utf-8",
        f if f == pkg_name => "application/json; charset=utf-8",
        _ => return Err(nf("Plugin file not found.")),
    };
    let bytes = blocking(move || {
        let pdir = b.path("notes-plugins");
        b.with_plugins_lock(false, || {
            let base = system::paths::canonicalize(&pdir).map_err(|_| nf("Plugin not found."))?;
            let d = pdir.join(&id);
            let d_meta = std::fs::symlink_metadata(&d).map_err(|_| nf("Plugin not found."))?;
            ensure!(!d_meta.file_type().is_symlink() && d_meta.is_dir() => nf("Plugin not found."));
            let canon_d = system::paths::canonicalize(&d)?;
            ensure!(canon_d.starts_with(&base) => NotesError::msg(StatusCode::FORBIDDEN, "Path outside plugins dir."));
            if let Some(raw) = read_verified_plugin_file(&d, &file)? {
                return Ok(raw);
            }
            if file == pkg_name {
                let m_bytes = read_verified_plugin_file(&d, "manifest.json")?
                    .ok_or_else(|| nf("Plugin not found."))?;
                let m = parse_obj(&m_bytes).ok_or_else(|| nf("Plugin not found."))?;
                let js_bytes = read_verified_plugin_file(&d, "index.js")?
                    .ok_or_else(|| nf("Plugin file not found."))?;
                let js = String::from_utf8(js_bytes)
                    .map_err(|_| NotesError::bad("Invalid UTF-8 in index.js."))?;
                let css = match read_verified_plugin_file(&d, "style.css")? {
                    Some(bs) => Some(
                        String::from_utf8(bs)
                            .map_err(|_| NotesError::bad("Invalid UTF-8 in style.css."))?,
                    ),
                    None => None,
                };
                return Ok(serde_json::to_vec_pretty(
                    &json!({ "format": "orxplugin/v1", "manifest": Value::Object(m), "entryJs": js, "styleCss": css }),
                )?);
            }
            Err(nf("Plugin file not found."))
        })
    })
    .await?;
    Ok((
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, ct),
            (header::CACHE_CONTROL, "no-store"),
        ],
        bytes,
    )
        .into_response())
}
pub(super) async fn install_plugin(State(b): State<Arc<NotesBridge>>, body: Body) -> NotesRes {
    let raw = read_json_object(body, MAX_BODY, "Plugin package").await?;
    let b2 = Arc::clone(&b);
    let installed = blocking(move || b2.install_plugin_sync(raw)).await?;
    b.broadcast("plugins");
    b.broadcast("components");
    Ok(json_ok(&json!({ "ok": true, "plugin": installed })))
}
pub(super) async fn patch_plugin(
    State(b): State<Arc<NotesBridge>>,
    AxumPath(raw_id): AxumPath<String>,
    body: Body,
) -> NotesRes {
    let obj = read_json_object(body, 64 << 10, "Plugin toggle").await?;
    let enabled = obj
        .get("enabled")
        .and_then(Value::as_bool)
        .ok_or_else(|| NotesError::bad("Field `enabled` required."))?;
    let b2 = Arc::clone(&b);
    let out = blocking(move || b2.set_plugin_enabled_sync(&raw_id, enabled)).await?;
    b.broadcast("plugins");
    b.broadcast("components");
    Ok(json_ok(&out))
}
pub(super) async fn delete_plugin(
    State(b): State<Arc<NotesBridge>>,
    AxumPath(raw_id): AxumPath<String>,
) -> NotesRes {
    let b2 = Arc::clone(&b);
    let out = blocking(move || b2.delete_plugin_sync(&raw_id)).await?;
    b.broadcast("plugins");
    b.broadcast("components");
    Ok(json_ok(&out))
}
