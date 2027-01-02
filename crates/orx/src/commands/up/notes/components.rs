use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path as AxumPath, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Map, Value};

use super::{
    blocking, decode_path, json_ok, read_json_object, sha256_hex, write_atomic, NotesBridge,
    NotesError,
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
fn check_id(raw: &str) -> Result<String, NotesError> {
    let id = decode_path(raw)?.trim().to_string();
    ensure!(!RESERVED.contains(&id.to_ascii_lowercase().as_str()) => NotesError::bad(format!("Reserved component id: {id}")));
    valid_id(&id)
        .then_some(id)
        .ok_or_else(|| NotesError::bad("Invalid component id."))
}
fn check_pid(raw: &str) -> Result<String, NotesError> {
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
fn read_obj(p: &Path) -> Option<Map<String, Value>> {
    match serde_json::from_str::<Value>(&std::fs::read_to_string(p).ok()?).ok()? {
        Value::Object(m) => Some(m),
        _ => None,
    }
}
fn dir_ids(dir: &Path, ok: fn(&str) -> bool) -> Vec<String> {
    let mut ids: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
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
fn read_comp(dir: &Path, id: &str) -> Option<(Map<String, Value>, String)> {
    let d = valid_id(id).then(|| dir.join(id))?;
    let mut m = read_obj(&d.join("manifest.json"))?;
    m.insert("id".into(), json!(id));
    Some((
        m,
        std::fs::read_to_string(d.join("widget.html")).unwrap_or_default(),
    ))
}
pub(super) fn list_disk_components(dir: &Path) -> Result<Vec<Value>, NotesError> {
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
pub(super) async fn list_components(
    State(b): State<Arc<NotesBridge>>,
) -> Result<Response, NotesError> {
    let dir = b.components_dir.clone();
    let comps = blocking(move || list_disk_components(&dir)).await?;
    let rt = b.runtime_snapshot(Some(comps.len()));
    Ok(json_ok(&json!({
        "stateFile": b.path("notion-notes-dev.json").to_string_lossy(), "componentsDir": b.components_dir.to_string_lossy(),
        "mcpServerPath": "ui/src/notes/mcp-server.mjs", "components": comps, "runtime": rt,
    })))
}
pub(super) async fn put_component(
    State(b): State<Arc<NotesBridge>>,
    AxumPath(raw): AxumPath<String>,
    body: Body,
) -> Result<Response, NotesError> {
    let id = check_id(&raw)?;
    let pv = Value::Object(read_json_object(body, MAX_BODY, "Component payload").await?);
    let (inc, inc_code) = (
        pv["manifest"].as_object().cloned().unwrap_or_default(),
        pv["code"].as_str().map(String::from),
    );
    let b2 = Arc::clone(&b);
    let saved = blocking(move || {
        let dir = b2.components_dir.join(&id);
        let ex = read_comp(&b2.components_dir, &id);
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
) -> Result<Response, NotesError> {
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
fn read_disabled(pdir: &Path) -> BTreeSet<String> {
    let Some(m) = read_obj(&pdir.join("registry.json")) else {
        return BTreeSet::new();
    };
    let arr = m
        .get("disabled")
        .and_then(Value::as_array)
        .into_iter()
        .flatten();
    arr.filter_map(|v| v.as_str().filter(|id| valid_pid(id)).map(String::from))
        .collect()
}
fn set_disabled(pdir: &Path, id: &str, disable: bool) -> Result<BTreeSet<String>, NotesError> {
    let mut dis = read_disabled(pdir);
    if if disable {
        dis.insert(id.into())
    } else {
        dis.remove(id)
    } {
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
    let (mp, ep, sp) = (
        d.join("manifest.json"),
        d.join("index.js"),
        d.join("style.css"),
    );
    if is_sym(&d) || !d.is_dir() || is_sym(&mp) || is_sym(&ep) || !ep.is_file() {
        return None;
    }
    let mut m = read_obj(&mp)?;
    m.insert("id".into(), json!(id));
    let ev = mtime_ms(&ep).max(mtime_ms(&mp));
    let style = (!is_sym(&sp) && sp.is_file())
        .then(|| format!("/__notes/plugins/{id}/style.css?v={}", mtime_ms(&sp)));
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
        let p = e.path();
        if is_sym(&p) || !p.is_file() || p.extension().and_then(|s| s.to_str()) != Some("orxplugin")
        {
            continue;
        }
        let Some(pkg) = read_obj(&p) else { continue };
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
        rows.push((id.clone(), json!({ "manifest": Value::Object(m), "fileName": e.file_name().to_string_lossy(), "installed": ok, "enabled": ok && !dis.contains(&id) })));
    }
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    rows.into_iter().map(|(_, v)| v).collect()
}
pub(super) async fn list_plugins(
    State(b): State<Arc<NotesBridge>>,
) -> Result<Response, NotesError> {
    let pdir = b.path("notes-plugins");
    let out = blocking(move || {
        system::paths::create_dir_all(&pdir)?;
        let (dis, ids) = (read_disabled(&pdir), dir_ids(&pdir, valid_pid));
        let installed: Vec<Value> = ids.iter().filter_map(|id| read_plugin(&pdir, id, &dis)).collect();
        let (inst, cdir) = (ids.into_iter().collect::<BTreeSet<_>>(), catalog_dir());
        let catalog = list_catalog(cdir.as_deref(), &inst, &dis);
        let cdir_s = cdir.map(|p| p.to_string_lossy().into_owned());
        Ok(json!({ "pluginsDir": pdir.to_string_lossy(), "catalogDir": cdir_s, "installed": installed, "catalog": catalog }))
    }).await?;
    Ok(json_ok(&out))
}
pub(super) async fn get_plugin_file(
    State(b): State<Arc<NotesBridge>>,
    AxumPath((raw_id, raw_file)): AxumPath<(String, String)>,
) -> Result<Response, NotesError> {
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
    let pdir = b.path("notes-plugins");
    let bytes = blocking(move || {
        let base = std::fs::canonicalize(&pdir).map_err(|_| nf("Plugin not found."))?;
        let d = pdir.join(&id);
        ensure!(!is_sym(&d) && d.is_dir() => nf("Plugin not found."));
        let target = d.join(&file);
        if file == pkg_name && !target.exists() {
            let m = read_obj(&d.join("manifest.json")).ok_or_else(|| nf("Plugin not found."))?;
            let (js, css) = (std::fs::read_to_string(d.join("index.js")).unwrap_or_default(), std::fs::read_to_string(d.join("style.css")).ok());
            return Ok(serde_json::to_vec_pretty(&json!({ "format": "orxplugin/v1", "manifest": Value::Object(m), "entryJs": js, "styleCss": css }))?);
        }
        ensure!(!is_sym(&target) && target.is_file() => nf("Plugin file not found."));
        let canon = std::fs::canonicalize(&target)?;
        ensure!(canon.starts_with(&base) => NotesError::msg(StatusCode::FORBIDDEN, "Path outside plugins dir."));
        Ok(std::fs::read(&canon)?)
    }).await?;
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
pub(super) async fn install_plugin(
    State(b): State<Arc<NotesBridge>>,
    body: Body,
) -> Result<Response, NotesError> {
    let (raw, pdir) = (
        read_json_object(body, MAX_BODY, "Plugin package").await?,
        b.path("notes-plugins"),
    );
    let installed = blocking(move || {
        let pkg = if let Some(cid_raw) = str_of(&raw, "installFromCatalogId") {
            let (cid, cdir) = (check_pid(cid_raw)?, catalog_dir().ok_or_else(|| nf("Plugin catalog not found."))?);
            let cf = cdir.join(format!("{cid}.orxplugin"));
            ensure!(!is_sym(&cf) && cf.is_file() => nf("Catalog package not found."));
            read_obj(&cf).ok_or_else(|| NotesError::bad("Invalid catalog package JSON."))?
        } else { raw };
        ensure!(str_of(&pkg, "format").is_none_or(|f| f == "orxplugin/v1") => NotesError::bad("Unsupported plugin format."));
        let mut m = pkg.get("manifest").and_then(Value::as_object).cloned().ok_or_else(|| NotesError::bad("Missing manifest."))?;
        let id = check_pid(str_of(&m, "id").unwrap_or(""))?;
        let js = pkg.get("entryJs").and_then(Value::as_str).filter(|s| !s.trim().is_empty()).ok_or_else(|| NotesError::bad("Missing entryJs."))?;
        m.insert("id".into(), json!(id));
        if str_of(&m, "name").is_none() { m.insert("name".into(), json!(id)); }
        if str_of(&m, "version").is_none() { m.insert("version".into(), json!("1.0.0")); }
        let (d, sp) = (pdir.join(&id), pdir.join(&id).join("style.css"));
        write_atomic(&d.join("index.js"), js.as_bytes())?;
        if let Some(css) = pkg.get("styleCss").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) { write_atomic(&sp, css.as_bytes())?; } else if sp.exists() { let _ = std::fs::remove_file(&sp); }
        write_atomic(&d.join("manifest.json"), serde_json::to_string_pretty(&Value::Object(m))?.as_bytes())?;
        let dis = set_disabled(&pdir, &id, false)?;
        read_plugin(&pdir, &id, &dis).ok_or_else(|| NotesError::msg(StatusCode::INTERNAL_SERVER_ERROR, "Plugin read failed."))
    }).await?;
    b.broadcast("plugins");
    b.broadcast("components");
    Ok(json_ok(&json!({ "ok": true, "plugin": installed })))
}
pub(super) async fn patch_plugin(
    State(b): State<Arc<NotesBridge>>,
    AxumPath(raw_id): AxumPath<String>,
    body: Body,
) -> Result<Response, NotesError> {
    let (id, obj) = (
        check_pid(&raw_id)?,
        read_json_object(body, 64 << 10, "Plugin toggle").await?,
    );
    let enabled = obj
        .get("enabled")
        .and_then(Value::as_bool)
        .ok_or_else(|| NotesError::bad("Field `enabled` required."))?;
    let (pdir, id2) = (b.path("notes-plugins"), id.clone());
    blocking(move || {
        ensure!(pdir.join(&id2).join("manifest.json").is_file() => nf("Plugin not installed."));
        set_disabled(&pdir, &id2, !enabled)?;
        Ok(())
    })
    .await?;
    b.broadcast("plugins");
    b.broadcast("components");
    Ok(json_ok(
        &json!({ "ok": true, "id": id, "enabled": enabled }),
    ))
}
pub(super) async fn delete_plugin(
    State(b): State<Arc<NotesBridge>>,
    AxumPath(raw_id): AxumPath<String>,
) -> Result<Response, NotesError> {
    let (id, pdir) = (check_pid(&raw_id)?, b.path("notes-plugins"));
    let id2 = id.clone();
    blocking(move || {
        if let Err(e) = std::fs::remove_dir_all(pdir.join(&id2)) {
            ensure!(e.kind() == std::io::ErrorKind::NotFound => e.into());
        }
        set_disabled(&pdir, &id2, false)?;
        Ok(())
    })
    .await?;
    b.broadcast("plugins");
    b.broadcast("components");
    Ok(json_ok(&json!({ "ok": true, "id": id })))
}
