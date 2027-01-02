use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Path as P, Query, State};
use axum::http::{header, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use futures::StreamExt as _;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use super::{
    blocking, components, history, is_safe_note_id, json_ok, qstr, read_json_object, sha256_hex,
    write_atomic, Bridge, NotesBridge, NotesError, NotesRes, Q,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct StateRev {
    notes: HashMap<String, String>,
    folders: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CasPut {
    baseline: StateRev,
    updated_note_ids: HashSet<String>,
    deleted_note_ids: HashSet<String>,
    notes: Vec<Value>,
    folders: Vec<Value>,
}
fn cols_ok(m: &Map<String, Value>) -> bool {
    ["notes", "folders"]
        .iter()
        .all(|k| m.get(*k).is_none_or(Value::is_array))
}
fn notes_arr(r: &Map<String, Value>) -> &[Value] {
    match r.get("notes") {
        Some(Value::Array(v)) => v,
        _ => &[],
    }
}
fn rev_of(v: &Value) -> String {
    sha256_hex(serde_json::to_string(v).unwrap_or_default().as_bytes())
}
pub(super) fn get_note_id(n: &Value) -> Option<&str> {
    n["id"].as_str()
}
fn read_state(path: &Path) -> NotesRes<(bool, Map<String, Value>)> {
    let raw = match std::fs::read_to_string(path) {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let m = Map::from_iter([("folders".into(), json!([])), ("notes".into(), json!([]))]);
            return Ok((false, m));
        }
        Err(e) => return Err(e.into()),
    };
    let ise = |m: &str| NotesError::msg(StatusCode::INTERNAL_SERVER_ERROR, m);
    let Value::Object(mut root) = serde_json::from_str(&raw)? else {
        return Err(ise("Invalid state root."));
    };
    ensure!(cols_ok(&root) => ise("Invalid notes state."));
    for k in ["folders", "notes"] {
        root.entry(k).or_insert_with(|| json!([]));
    }
    Ok((true, root))
}
fn state_rev(root: &Map<String, Value>) -> StateRev {
    let pair = |n: &Value| Some((get_note_id(n)?.into(), rev_of(n)));
    let empty = Value::Array(Vec::new());
    StateRev {
        notes: notes_arr(root).iter().filter_map(pair).collect(),
        folders: rev_of(root.get("folders").unwrap_or(&empty)),
    }
}
fn commit_state(b: &NotesBridge, root: &Map<String, Value>) -> NotesRes<()> {
    let text = serde_json::to_string_pretty(&Value::Object(root.clone()))?;
    if let Ok(mut g) = b.last_self_notes_hash.lock() {
        *g = Some(sha256_hex(text.as_bytes()));
    }
    write_atomic(&b.path("notion-notes-dev.json"), text.as_bytes())
}
async fn mutate_state<T: Send + 'static>(
    b: &Arc<NotesBridge>,
    op: impl FnOnce(&NotesBridge) -> NotesRes<(T, Vec<Value>)> + Send + 'static,
) -> NotesRes<T> {
    let b2 = Arc::clone(b);
    let res = blocking(move || {
        let (res, changed) = b2.with_state_lock(true, || op(&b2))?;
        for n in &changed {
            let _ = history::maybe_append_note_snapshot(&b2, n, "auto", None);
        }
        Ok(res)
    })
    .await?;
    b.broadcast("notes");
    Ok(res)
}
fn inline_text(v: &Value, out: &mut String) {
    if let Some(s) = v.as_str() {
        out.push_str(s);
        return;
    }
    for o in v.as_array().into_iter().flatten() {
        let m = (o["type"] == "inlineMath")
            .then_some(&o["props"]["latex"])
            .and_then(Value::as_str);
        if let Some(s) = m.or_else(|| o["text"].as_str()) {
            out.push_str(s);
        } else {
            inline_text(&o["content"], out);
        }
    }
}
pub(crate) fn block_text(b: &Value, full: bool) -> String {
    let k = b["type"].as_str().unwrap_or("");
    let spec = match (k, full) {
        ("math", _) => "latex",
        ("widget", _) => "componentId",
        ("mediaAsset", true) => "caption name sourceLabel summary platform linkUrl src",
        ("mediaAsset", false) => "caption name",
        ("chatEmbed", true) => "customTitle title sessionId",
        ("chatEmbed", false) => "customTitle title",
        ("paperCard", true) => "title paperId userNote url",
        ("paperCard", false) => "title paperId userNote",
        _ => {
            let mut s = String::new();
            inline_text(&b["content"], &mut s);
            return s.trim().into();
        }
    };
    let mut parts = Vec::new();
    for x in spec.split(' ') {
        let val = b["props"][x].as_str().map(str::trim).unwrap_or("");
        if !val.is_empty() {
            if !full && k == "chatEmbed" {
                return val.into();
            }
            parts.push(val);
        }
    }
    parts.join(" ")
}
fn has_content(b: &Value) -> bool {
    let ch = b["children"].as_array();
    !block_text(b, true).is_empty() || ch.is_some_and(|c| c.iter().any(has_content))
}
pub(super) fn count_note_stats(blocks: &[Value]) -> (usize, usize) {
    let (mut cnt, mut chars) = (0, 0);
    for b in blocks.iter().filter(|v| v.is_object()) {
        cnt += 1;
        let t = block_text(b, false);
        chars += t.chars().filter(|c| !c.is_whitespace()).count();
        if let Some(ch) = b["children"].as_array() {
            let (c, n) = count_note_stats(ch);
            (cnt, chars) = (cnt + c, chars + n);
        }
    }
    (cnt, chars)
}
pub(super) async fn get_state(State(b): Bridge, Query(q): Q) -> NotesRes {
    let (exists, mut root) = blocking(move || {
        let sf = b.path("notion-notes-dev.json");
        b.with_state_lock(false, || read_state(&sf))
    })
    .await?;
    let rev = serde_json::to_value(state_rev(&root))?;
    if qstr(&q, "view") == "index" {
        let (dns, req) = (notes_arr(&root), qstr(&q, "activeId"));
        let hit = dns
            .iter()
            .find(|n| !req.is_empty() && get_note_id(n) == Some(req));
        let active = hit
            .or_else(|| dns.first())
            .and_then(get_note_id)
            .unwrap_or("");
        let mut notes = Vec::with_capacity(dns.len());
        for n in dns {
            if get_note_id(n) == Some(active) {
                notes.push(n.clone());
                continue;
            }
            let mut o = n.as_object().cloned().unwrap_or_default();
            let has = matches!(&n["blocks"], Value::Array(v) if v.iter().any(has_content));
            o.insert("blocks".into(), json!([]));
            o.insert("hasContent".into(), json!(has));
            o.insert("blocksOmitted".into(), json!(true));
            notes.push(Value::Object(o));
        }
        let folders = root.get("folders").cloned().unwrap_or_else(|| json!([]));
        let body = json!({ "folders": folders, "notes": notes, "exists": exists, "revision": rev, "partial": true });
        return Ok(json_ok(&body));
    }
    root.extend([("exists".into(), json!(exists)), ("revision".into(), rev)]);
    Ok(json_ok(&Value::Object(root)))
}
pub(super) async fn put_state(State(b): Bridge, body: Body) -> NotesRes {
    let inc = read_json_object(body, 10 << 20, "Notes state payload").await?;
    ensure!(cols_ok(&inc) => NotesError::bad("Invalid notes state: must be an array."));
    let (merged, rev) = mutate_state(&b, move |b| apply_put(b, inc)).await?;
    let v = json!({ "ok": true, "mergedExternal": merged, "revision": rev });
    Ok(json_ok(&v))
}
fn apply_cas(
    disk: &Map<String, Value>,
    dmap: &HashMap<&str, &Value>,
    inc: Map<String, Value>,
) -> NotesRes<(Map<String, Value>, HashSet<String>)> {
    let bad = NotesError::bad;
    let cas: CasPut =
        serde_json::from_value(Value::Object(inc)).map_err(|_| bad("Invalid baseline."))?;
    let (u, d, base) = (&cas.updated_note_ids, &cas.deleted_note_ids, &cas.baseline);
    let mut imap = HashMap::with_capacity(cas.notes.len());
    for n in &cas.notes {
        let Some(id) = get_note_id(n).filter(|s| !s.is_empty()) else {
            return Err(bad("Invalid note."));
        };
        ensure!(imap.insert(id, n).is_none() => bad("Duplicate note id."));
    }
    let has = |i: &str| imap.contains_key(i);
    let ok = u.iter().all(|i| has(i) && !d.contains(i))
        && d.iter().all(|i| !has(i) && base.notes.contains_key(i))
        && imap
            .keys()
            .all(|&i| base.notes.contains_key(i) || dmap.contains_key(i) || u.contains(i));
    let drev = state_rev(disk);
    let clash = |id: &String| {
        let s = id.as_str();
        let miss = dmap.contains_key(s) && !has(s) && !d.contains(id);
        drev.notes.get(id) != base.notes.get(id) || miss
    };
    let stale =
        drev.folders != base.folders || drev.notes.keys().chain(base.notes.keys()).any(clash);
    let cm = "Notes changed since the browser loaded them.";
    ensure!(ok => bad("Invalid note update or deletion."); !stale => NotesError::msg(StatusCode::CONFLICT, cm));
    let pick = |n: &Value| {
        let id = get_note_id(n)?;
        if u.contains(id) {
            Some(n.clone())
        } else {
            dmap.get(id).copied().cloned()
        }
    };
    let mut root = disk.clone();
    root.insert("folders".into(), Value::Array(cas.folders));
    root.insert(
        "notes".into(),
        Value::Array(cas.notes.iter().filter_map(pick).collect()),
    );
    Ok((root, cas.updated_note_ids))
}
fn apply_put(b: &NotesBridge, inc: Map<String, Value>) -> NotesRes<((bool, StateRev), Vec<Value>)> {
    let (exists, disk) = read_state(&b.path("notion-notes-dev.json"))?;
    let dnotes = notes_arr(&disk);
    let dmap: HashMap<&str, &Value> = dnotes
        .iter()
        .filter_map(|n| Some((get_note_id(n)?, n)))
        .collect();
    let mut merged = false;
    let (next, cids) = if inc.contains_key("baseline") {
        let (r, ids) = apply_cas(&disk, &dmap, inc)?;
        (r, Some(ids))
    } else {
        ensure!(inc.get("notes").is_some_and(Value::is_array) => NotesError::bad("Missing notes array."));
        let mut root = disk.clone();
        root.extend(inc);
        if exists {
            let ts = |n: &Value| n["updatedAt"].as_f64().map_or(0, |f| f as i64);
            let (mut out, mut sent) = (Vec::new(), HashSet::new());
            for n in notes_arr(&root) {
                let pick = get_note_id(n).and_then(|id| {
                    sent.insert(id.to_string());
                    dmap.get(id).filter(|s| ts(s) > ts(n)).copied()
                });
                merged |= pick.is_some();
                out.push(pick.unwrap_or(n).clone());
            }
            for s in dnotes {
                let del = !s["deletedAt"].is_null() && s["deletedAt"].as_i64() != Some(0);
                if get_note_id(s).is_some_and(|id| !del && !sent.contains(id)) {
                    out.push(s.clone());
                    merged = true;
                }
            }
            root.insert("notes".into(), Value::Array(out));
        }
        (root, None)
    };
    commit_state(b, &next)?;
    let keep = |n: &&Value| {
        cids.as_ref()
            .is_none_or(|s| get_note_id(n).is_some_and(|i| s.contains(i)))
    };
    let ch: Vec<Value> = notes_arr(&next).iter().filter(keep).cloned().collect();
    Ok(((merged, state_rev(&next)), ch))
}
pub(super) async fn get_note(State(b): Bridge, P(raw): P<String>) -> NotesRes {
    let id = raw.trim().to_string();
    ensure!(is_safe_note_id(&id) => NotesError::bad("Invalid note id."));
    let (_, root) = blocking(move || {
        let sf = b.path("notion-notes-dev.json");
        b.with_state_lock(false, || read_state(&sf))
    })
    .await?;
    let nf = || NotesError::msg(StatusCode::NOT_FOUND, format!("Note not found: {id}"));
    let hit = notes_arr(&root)
        .iter()
        .find(|n| get_note_id(n) == Some(id.as_str()));
    let note = hit.cloned().ok_or_else(nf)?;
    let v = json!({ "ok": true, "revision": rev_of(&note), "note": note });
    Ok(json_ok(&v))
}
pub(super) async fn post_note(State(b): Bridge, body: Body) -> NotesRes {
    let mut obj = read_json_object(body, 4 << 20, "Note payload").await?;
    let mut note = match obj.remove("note") {
        Some(Value::Object(i)) => i,
        Some(_) => return Err(NotesError::bad("Note payload must be a JSON object.")),
        None => obj,
    };
    let raw_id = note.get("id").and_then(Value::as_str).unwrap_or("").trim();
    let id = if raw_id.is_empty() {
        let sfx = &uuid::Uuid::new_v4().simple().to_string()[..8];
        let id = format!("note_{}_{sfx}", system::now_ms());
        note.insert("id".into(), json!(id));
        id
    } else {
        ensure!(is_safe_note_id(raw_id) => NotesError::bad("Invalid note id."));
        raw_id.into()
    };
    for (k, v) in [("title", json!("")), ("blocks", json!([]))] {
        note.entry(k).or_insert(v);
    }
    if !note.get("updatedAt").is_some_and(Value::is_number) {
        note.insert("updatedAt".into(), json!(system::now_ms()));
    }
    let (val, id2) = (Value::Object(note), id.clone());
    let vs = val.clone();
    let full = mutate_state(&b, move |b| {
        let (_, mut root) = read_state(&b.path("notion-notes-dev.json"))?;
        let mut notes = notes_arr(&root).to_vec();
        let pos = notes
            .iter()
            .position(|n| get_note_id(n) == Some(id2.as_str()));
        match pos {
            Some(i) => notes[i] = vs.clone(),
            None => notes.insert(0, vs.clone()),
        }
        root.insert("notes".into(), Value::Array(notes));
        commit_state(b, &root)?;
        Ok((state_rev(&root), vec![vs]))
    })
    .await?;
    let rev = full.notes.get(&id).cloned().unwrap_or_else(|| rev_of(&val));
    let v = json!({ "ok": true, "note": val, "revision": rev, "stateRevision": full });
    Ok(json_ok(&v))
}
pub(super) async fn events(State(bridge): Bridge) -> Response {
    use std::convert::Infallible;
    let ready = futures::stream::once(async {
        Ok::<Event, Infallible>(Event::default().event("ready").data("{}"))
    });
    let live = futures::stream::unfold(bridge.events.subscribe(), |mut rx| async move {
        let (ev, ts) = match rx.recv().await {
            Ok(p) => p,
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => ("notes", system::now_ms()),
            Err(_) => return None,
        };
        let ev = Event::default().event(ev).data(format!(r#"{{"ts":{ts}}}"#));
        Some((Ok::<Event, Infallible>(ev), rx))
    });
    let d = Duration::from_secs(20);
    let ka = KeepAlive::new().interval(d).text("ping");
    let cc = (header::CACHE_CONTROL, "no-cache, no-transform");
    let xb = (
        axum::http::HeaderName::from_static("x-accel-buffering"),
        "no",
    );
    ([cc, xb], Sse::new(ready.chain(live)).keep_alive(ka)).into_response()
}
fn swap_if_new(slot: &Mutex<Option<String>>, next: String) -> bool {
    let Ok(mut g) = slot.lock() else { return false };
    let ch = g.as_deref() != Some(next.as_str());
    if ch {
        *g = Some(next);
    }
    ch
}
impl NotesBridge {
    pub(crate) fn read_state_sync(&self) -> NotesRes<Map<String, Value>> {
        let sf = self.path("notion-notes-dev.json");
        self.with_state_lock(false, || read_state(&sf).map(|(_, root)| root))
    }
    pub(crate) fn mutate_state_sync<T>(
        &self,
        history_source: &str,
        history_label: Option<&str>,
        op: impl FnOnce(&mut Map<String, Value>) -> NotesRes<(T, Vec<Value>)>,
    ) -> NotesRes<T> {
        let sf = self.path("notion-notes-dev.json");
        let (res, snaps) = self.with_state_lock(true, || {
            let (_, mut root) = read_state(&sf)?;
            let (res, snaps) = op(&mut root)?;
            commit_state(self, &root)?;
            Ok((res, snaps))
        })?;
        for n in &snaps {
            history::maybe_append_note_snapshot(self, n, history_source, history_label)?;
        }
        Ok(res)
    }
    pub(crate) fn spawn_watcher(self: &Arc<Self>, stopping: Arc<AtomicBool>) {
        let b = Arc::clone(self);
        tokio::spawn(async move {
            let sf = b.path("notion-notes-dev.json");
            let sig = || -> Option<_> {
                let m = std::fs::metadata(&sf).ok()?;
                Some((m.len(), m.modified().ok()?))
            };
            let (mut last, mut tick) = (sig(), 0u64);
            loop {
                tokio::time::sleep(Duration::from_millis(500)).await;
                if stopping.load(Ordering::SeqCst) {
                    break;
                }
                let next = sig();
                tick = tick.wrapping_add(1);
                let (nd, cd) = (next != last, tick.is_multiple_of(2));
                last = next;
                let b2 = Arc::clone(&b);
                let run = move || {
                    let nc = nd && b2.poll_external_notes_change();
                    let cc = cd
                        && swap_if_new(
                            &b2.last_self_comp_digest,
                            components::compute_components_digest(&b2.components_dir),
                        );
                    let pc = swap_if_new(
                        &b2.last_self_plugins_digest,
                        components::compute_plugins_fingerprint(&b2.path("notes-plugins")),
                    );
                    (nc, cc, pc)
                };
                let (nc, cc, pc) = tokio::task::spawn_blocking(run)
                    .await
                    .unwrap_or((false, false, false));
                if nc {
                    b.broadcast("notes");
                }
                if pc {
                    b.broadcast("plugins");
                }
                if cc || pc {
                    b.broadcast("components");
                }
            }
        });
    }
    pub(super) fn poll_external_notes_change(&self) -> bool {
        let Ok(raw) = std::fs::read_to_string(self.path("notion-notes-dev.json")) else {
            return false;
        };
        if !swap_if_new(&self.last_self_notes_hash, sha256_hex(raw.as_bytes())) {
            return false;
        }
        if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw) {
            for n in notes_arr(&map) {
                let _ = history::maybe_append_note_snapshot(self, n, "auto", None);
            }
        }
        true
    }
}
