use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path as P, Query, State};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::storage::{count_note_stats, get_note_id};
use super::{
    blocking, decode_path, is_safe_note_id, json_ok, qstr, read_json_object, write_atomic, Bridge,
    NotesBridge, NotesError, NotesRes, Q,
};

const TRANSIENT: &[&str] = &["heightPx", "widthPx", "collapsed", "sideMapOpen"];

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct NoteVersionSnapshot {
    pub(super) id: String,
    note_id: String,
    ts: i64,
    source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    title: String,
    blocks: Vec<Value>,
    chars: usize,
    block_count: usize,
    content_hash: String,
}

fn valid_id(raw: &str) -> NotesRes<String> {
    let id = decode_path(raw)?;
    is_safe_note_id(&id)
        .then_some(id)
        .ok_or_else(|| NotesError::bad("Invalid note id."))
}

fn strip_layout(val: &Value) -> Value {
    match val {
        Value::Object(m) => {
            let it = m.iter().filter(|(k, _)| !TRANSIENT.contains(&k.as_str()));
            Value::Object(it.map(|(k, v)| (k.clone(), strip_layout(v))).collect())
        }
        Value::Array(a) => Value::Array(a.iter().map(strip_layout).collect()),
        other => other.clone(),
    }
}

fn compute_note_content_fingerprint(title: &str, blocks: &[Value]) -> String {
    let (mut h, mut len) = (0x811c_9dc5u32, 0usize);
    let mut feed = |s: &str| {
        for u in s.encode_utf16() {
            len += 1;
            h = (h ^ u32::from(u)).wrapping_mul(0x0100_0193);
        }
    };
    feed(title);
    feed("\0[");
    for (i, b) in blocks.iter().enumerate() {
        if i > 0 {
            feed(",");
        }
        feed(&serde_json::to_string(&strip_layout(b)).unwrap_or_default());
    }
    feed("]");
    format!("{h:08x}_{len}")
}

fn read_history_unlocked(dir: &Path, id: &str) -> NotesRes<Vec<NoteVersionSnapshot>> {
    match std::fs::read_to_string(dir.join(format!("{id}.json"))) {
        Ok(raw) => Ok(serde_json::from_str(&raw)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e.into()),
    }
}

fn prune_note_history_versions(
    versions: Vec<NoteVersionSnapshot>,
    max: usize,
) -> Vec<NoteVersionSnapshot> {
    if versions.len() <= max {
        return versions;
    }
    let mut keep = HashSet::new();
    for v in &versions {
        if keep.len() < max / 2 && matches!(v.source.as_str(), "manual" | "restore-backup") {
            keep.insert(v.id.clone());
        }
    }
    let mut out = Vec::with_capacity(max);
    for v in versions {
        if keep.remove(&v.id) || out.len() < max.saturating_sub(keep.len()) {
            out.push(v);
        }
        if out.len() >= max {
            break;
        }
    }
    out
}

fn write_history_unlocked(
    dir: &Path,
    id: &str,
    vs: Vec<NoteVersionSnapshot>,
) -> NotesRes<Vec<NoteVersionSnapshot>> {
    let pruned = prune_note_history_versions(vs, 80);
    let path = dir.join(format!("{id}.json"));
    write_atomic(&path, serde_json::to_string_pretty(&pruned)?.as_bytes())?;
    Ok(pruned)
}

fn maybe_append_unlocked(
    dir: &Path,
    note: &Value,
    source: &str,
    label: Option<&str>,
) -> NotesRes<Option<NoteVersionSnapshot>> {
    let Some(id) = get_note_id(note).filter(|id| is_safe_note_id(id)) else {
        return Ok(None);
    };
    let title = note["title"].as_str().unwrap_or("").to_string();
    let blocks = note["blocks"].as_array().cloned().unwrap_or_default();
    let (block_count, chars) = count_note_stats(&blocks);
    let (ts, content_hash) = (
        system::now_ms(),
        compute_note_content_fingerprint(&title, &blocks),
    );
    let mut ex = read_history_unlocked(dir, id)?;
    if let Some(last) = ex.first() {
        let same = last.content_hash == content_hash;
        let sig = ts.saturating_sub(last.ts) >= 120_000
            || chars.abs_diff(last.chars) >= 120
            || block_count.abs_diff(last.block_count) >= 2;
        if (source == "auto" && (same || !sig)) || (source == "mcp" && same) {
            return Ok(None);
        }
    }
    let sfx = &uuid::Uuid::new_v4().simple().to_string()[..6];
    let snap = NoteVersionSnapshot {
        id: format!("ver_{ts}_{sfx}"),
        note_id: id.into(),
        ts,
        source: source.into(),
        label: label.map(String::from),
        title,
        blocks,
        chars,
        block_count,
        content_hash,
    };
    ex.insert(0, snap.clone());
    let _ = write_history_unlocked(dir, id, ex)?;
    Ok(Some(snap))
}

pub(super) fn maybe_append_note_snapshot(
    b: &NotesBridge,
    note: &Value,
    source: &str,
    label: Option<&str>,
) -> NotesRes<Option<NoteVersionSnapshot>> {
    let dir = b.path("notes-history");
    b.with_history_lock(true, || maybe_append_unlocked(&dir, note, source, label))
}

pub(super) async fn get_history_root(State(b): Bridge, Query(q): Q) -> NotesRes {
    let qid = qstr(&q, "noteId").trim();
    if !qid.is_empty() {
        return get_history(State(b), P(qid.into())).await;
    }
    let ids = blocking(move || {
        let dir = b.path("notes-history");
        b.with_history_lock(false, || {
            let mut ids: Vec<String> = Vec::new();
            for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                if let Some(s) = e.file_name().to_str().and_then(|n| n.strip_suffix(".json")) {
                    if is_safe_note_id(s) {
                        ids.push(s.into());
                    }
                }
            }
            ids.sort();
            Ok(ids)
        })
    })
    .await?;
    Ok(json_ok(&json!({ "ok": true, "notes": ids })))
}

pub(super) async fn get_history(State(b): Bridge, P(raw): P<String>) -> NotesRes {
    let id = valid_id(&raw)?;
    let id2 = id.clone();
    let versions = blocking(move || {
        let dir = b.path("notes-history");
        b.with_history_lock(false, || read_history_unlocked(&dir, &id2))
    })
    .await?;
    Ok(json_ok(&json!({ "noteId": id, "versions": versions })))
}

async fn save_body(b: Arc<NotesBridge>, raw: Option<String>, body: Body) -> NotesRes {
    let v = Value::Object(read_json_object(body, 10 << 20, "History payload").await?);
    let id = valid_id(
        raw.as_deref()
            .unwrap_or_else(|| v["noteId"].as_str().unwrap_or("")),
    )?;
    let src = match v["source"].as_str() {
        Some(s @ ("manual" | "mcp" | "restore-backup")) => s.into(),
        _ => "manual".to_string(),
    };
    let lbl = v["label"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);
    let (snap, versions) = blocking(move || {
        let dir = b.path("notes-history");
        b.with_history_lock(true, || {
            let note = json!({
                "id": id,
                "title": v["title"].as_str().unwrap_or(""),
                "blocks": v["blocks"].as_array().cloned().unwrap_or_default(),
            });
            let snap = maybe_append_unlocked(&dir, &note, &src, lbl.as_deref())?;
            Ok((snap, read_history_unlocked(&dir, &id)?))
        })
    })
    .await?;
    Ok(json_ok(
        &json!({ "ok": true, "version": snap, "versions": versions }),
    ))
}

pub(super) async fn post_history_root(State(b): Bridge, body: Body) -> NotesRes {
    save_body(b, None, body).await
}
pub(super) async fn post_history(State(b): Bridge, P(r): P<String>, body: Body) -> NotesRes {
    save_body(b, Some(r), body).await
}
pub(super) async fn delete_history_version(
    State(b): Bridge,
    P((a, v)): P<(String, String)>,
) -> NotesRes {
    let (id, ver) = (valid_id(&a)?, decode_path(&v)?);
    let versions = blocking(move || {
        let dir = b.path("notes-history");
        b.with_history_lock(true, || {
            let next = read_history_unlocked(&dir, &id)?
                .into_iter()
                .filter(|x| x.id != ver)
                .collect();
            write_history_unlocked(&dir, &id, next)
        })
    })
    .await?;
    Ok(json_ok(&json!({ "ok": true, "versions": versions })))
}
