use std::collections::HashSet;
use std::io::{BufRead, BufReader, Write};

use axum::http::StatusCode;
use clap::{Args, Subcommand};
use serde_json::{json, Map, Value};
use system::error::Result;

use crate::commands::up::notes::storage::block_text;
use crate::commands::up::notes::{NotesBridge, NotesError, NotesRes};

#[derive(Args, Debug)]
pub struct NotesArgs {
    #[command(subcommand)]
    pub command: NotesCommand,
}

#[derive(Subcommand, Debug)]
pub enum NotesCommand {
    /// List local notes.
    Ls {
        /// Output JSON.
        #[arg(long)]
        json: bool,
    },
    /// Read a note by id or `orx-note://<id>#<blockId>` reference.
    Read {
        /// Note id or `orx-note://` reference.
        note_id: String,
        /// Output JSON.
        #[arg(long)]
        json: bool,
    },
    /// Search local notes.
    Search {
        /// Search query text.
        query: String,
        /// Output JSON.
        #[arg(long)]
        json: bool,
    },
    /// Create a new local note.
    Create {
        /// Note title.
        title: String,
        /// Initial Markdown paragraph text.
        #[arg(long)]
        text: Option<String>,
        /// Target folder id.
        #[arg(long)]
        folder: Option<String>,
        /// Output JSON.
        #[arg(long)]
        json: bool,
    },
    /// Append a paragraph block to a note.
    Append {
        /// Target note id.
        note_id: String,
        /// Text to append.
        text: String,
        /// Output JSON.
        #[arg(long)]
        json: bool,
    },
    /// Edit a block (`<noteId>#<blockId>` / `orx-note://<noteId>#<blockId>`) or note title.
    Edit {
        /// Target block reference or note id.
        target: String,
        /// Replacement text (or new note title when no `#<blockId>` is given).
        #[arg(long)]
        text: Option<String>,
        /// Substring to replace inside the target block.
        #[arg(long = "old-text")]
        old_text: Option<String>,
        /// Replacement substring when `--old-text` is provided.
        #[arg(long = "new-text")]
        new_text: Option<String>,
        /// Replace all occurrences of `--old-text`.
        #[arg(long = "replace-all")]
        replace_all: bool,
        /// Checked state for checklist blocks.
        #[arg(long)]
        checked: Option<bool>,
        /// Output JSON.
        #[arg(long)]
        json: bool,
    },
    /// Inspect or patch bug-ledger issues stored in notes.
    Bug(BugArgs),
    /// Manage installed `.orxplugin` extensions.
    Plugin(PluginArgs),
    /// Run the JSON-RPC 2.0 Notes MCP server over stdio.
    Mcp,
}

#[derive(Args, Debug)]
pub struct BugScope {
    /// Filter by note id.
    #[arg(long)]
    pub note: Option<String>,
    /// Filter by bug-ledger block id.
    #[arg(long)]
    pub block: Option<String>,
}

#[derive(Args, Debug)]
pub struct BugArgs {
    #[command(subcommand)]
    pub command: BugCommand,
}

#[derive(Subcommand, Debug)]
pub enum BugCommand {
    /// List bug-ledger issues across notes.
    Ls {
        #[command(flatten)]
        scope: BugScope,
        /// Filter by issue status.
        #[arg(long)]
        status: Option<String>,
        /// Filter by issue priority.
        #[arg(long)]
        priority: Option<String>,
        /// Output JSON.
        #[arg(long)]
        json: bool,
    },
    /// Show one bug-ledger issue as JSON.
    Show {
        /// Bug issue id.
        issue_id: String,
        #[command(flatten)]
        scope: BugScope,
    },
    /// Atomically patch a single bug-ledger issue.
    Patch {
        /// Bug issue id.
        issue_id: String,
        #[command(flatten)]
        scope: BugScope,
        /// Updated status.
        #[arg(long)]
        status: Option<String>,
        /// Updated category.
        #[arg(long)]
        category: Option<String>,
        /// Updated priority.
        #[arg(long)]
        priority: Option<String>,
        /// Updated title.
        #[arg(long)]
        title: Option<String>,
        /// Append text to the issue notes or body.
        #[arg(long = "note-text")]
        note_text: Option<String>,
        /// Create the issue when absent.
        #[arg(long)]
        create: bool,
    },
}

#[derive(Args, Debug)]
pub struct PluginArgs {
    #[command(subcommand)]
    pub command: PluginCommand,
}

#[derive(Subcommand, Debug)]
pub enum PluginCommand {
    /// List installed plugins and catalog entries.
    Ls {
        /// Output JSON.
        #[arg(long)]
        json: bool,
    },
    /// Install a plugin from a `.orxplugin` path or catalog id.
    Install {
        /// Local `.orxplugin` file path or catalog id.
        target: String,
        /// Output JSON.
        #[arg(long)]
        json: bool,
    },
    /// Enable an installed plugin.
    Enable {
        /// Plugin id.
        id: String,
        /// Output JSON.
        #[arg(long)]
        json: bool,
    },
    /// Disable an installed plugin.
    Disable {
        /// Plugin id.
        id: String,
        /// Output JSON.
        #[arg(long)]
        json: bool,
    },
    /// Remove an installed plugin.
    Remove {
        /// Plugin id.
        id: String,
        /// Output JSON.
        #[arg(long)]
        json: bool,
    },
}

const MAX_STDIO: usize = 64 << 20;

fn nf(msg: impl std::fmt::Display) -> NotesError {
    NotesError::msg(StatusCode::NOT_FOUND, msg)
}
fn trim_s(v: &Value) -> Option<&str> {
    v.as_str().map(str::trim).filter(|s| !s.is_empty())
}
fn s_of<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}
fn is_del(n: &Value) -> bool {
    !n["deletedAt"].is_null() && n["deletedAt"].as_i64() != Some(0)
}
fn is_locked_or_del(n: &Value) -> bool {
    n["locked"].as_bool() == Some(true) || is_del(n)
}
fn notes_of(r: &Map<String, Value>) -> &[Value] {
    r.get("notes")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}
fn str_list(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(trim_s)
        .map(String::from)
        .collect()
}
fn sid(pfx: &str, now: i64) -> String {
    let sfx = &uuid::Uuid::new_v4().simple().to_string()[..6];
    format!("{pfx}_{now}_{sfx}")
}
fn parse_ref(raw: &str) -> (String, Option<String>) {
    let b = raw.trim().strip_prefix("orx-note://").unwrap_or(raw.trim());
    match b.split_once('#') {
        Some((n, k)) => (
            n.trim().into(),
            (!k.trim().is_empty()).then(|| k.trim().into()),
        ),
        None => (b.trim().into(), None),
    }
}
fn text_blk(kind: &str, text: &str, props: Option<Value>, now: i64) -> Value {
    let mut m = Map::from_iter([
        ("id".into(), json!(sid("blk", now))),
        ("type".into(), json!(kind)),
        (
            "content".into(),
            json!([{ "type": "text", "text": text, "styles": {} }]),
        ),
        ("children".into(), json!([])),
    ]);
    if let Some(p) = props {
        m.insert("props".into(), p);
    }
    Value::Object(m)
}
fn find_note_idx(notes: &[Value], nid: &str) -> Option<usize> {
    if !nid.is_empty() {
        return notes.iter().position(|n| s_of(n, "id") == nid);
    }
    notes
        .iter()
        .enumerate()
        .filter(|(_, n)| !is_del(n))
        .max_by_key(|(_, n)| n["updatedAt"].as_i64().unwrap_or(0))
        .map(|(i, _)| i)
}
fn find_blk<'a>(blks: &'a [Value], bid: &str) -> Option<&'a Value> {
    for b in blks {
        if s_of(b, "id") == bid {
            return Some(b);
        }
        if let Some(hit) = b["children"].as_array().and_then(|c| find_blk(c, bid)) {
            return Some(hit);
        }
    }
    None
}
fn outline(blks: &[Value], depth: usize, out: &mut Vec<String>) {
    let ind = "  ".repeat(depth);
    for b in blks {
        let txt: String = block_text(b, true)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let (k, id) = (b["type"].as_str().unwrap_or("blk"), s_of(b, "id"));
        if !txt.is_empty() || b["children"].as_array().is_some_and(|c| !c.is_empty()) {
            let tag = if id.is_empty() {
                format!("[{k}]")
            } else {
                format!("[{k}#{id}]")
            };
            out.push(if txt.is_empty() {
                format!("{ind}{tag}")
            } else {
                format!("{ind}{tag} {txt}")
            });
        }
        if let Some(ch) = b["children"].as_array() {
            outline(ch, depth + 1, out);
        }
    }
}
fn mutate_note(
    b: &NotesBridge,
    nid: &str,
    lbl: &str,
    f: impl FnOnce(&mut Value, i64) -> NotesRes<Value>,
) -> NotesRes<Value> {
    b.mutate_state_sync("mcp", Some(lbl), move |root| {
        let mut notes = notes_of(root).to_vec();
        let idx = find_note_idx(&notes, nid).ok_or_else(|| nf(format!("Note not found: {nid}")))?;
        if is_locked_or_del(&notes[idx]) {
            return Err(NotesError::bad("Note is locked or in the trash."));
        }
        let backup = notes[idx].clone();
        let now = system::now_ms().max(notes[idx]["updatedAt"].as_i64().unwrap_or(0) + 1);
        let res = f(&mut notes[idx], now)?;
        if let Some(o) = notes[idx].as_object_mut() {
            o.insert("updatedAt".into(), json!(now));
        }
        root.insert("notes".into(), Value::Array(notes));
        Ok((res, vec![backup]))
    })
}
fn list_notes(b: &NotesBridge, inc_del: bool) -> NotesRes<Value> {
    let root = b.read_state_sync()?;
    let all = notes_of(&root);
    let mut notes = Vec::new();
    for n in all.iter().filter(|n| inc_del || !is_del(n)) {
        let title = n["title"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("Untitled");
        notes.push(json!({
            "id": s_of(n, "id"), "title": title, "folderId": n["folderId"],
            "tags": n["tags"].as_array().cloned().unwrap_or_default(),
            "blockCount": n["blocks"].as_array().map_or(0, Vec::len),
            "updatedAt": n["updatedAt"].as_i64().unwrap_or(0),
        }));
    }
    let trashed = all.iter().filter(|n| is_del(n)).count();
    Ok(
        json!({ "stateFile": b.state_file().to_string_lossy(), "count": notes.len(), "trashedCount": trashed, "notes": notes }),
    )
}
fn get_note(
    b: &NotesBridge,
    raw_id: Option<&str>,
    bid: Option<&str>,
    fmt: Option<&str>,
) -> NotesRes<Value> {
    let (nid, rbid) = parse_ref(raw_id.unwrap_or(""));
    let bid = bid
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .or(rbid);
    let root = b.read_state_sync()?;
    let notes = notes_of(&root);
    let idx = find_note_idx(notes, &nid).ok_or_else(|| {
        nf(if nid.is_empty() {
            "No notes exist yet.".into()
        } else {
            format!("Note not found: {nid}")
        })
    })?;
    let t = &notes[idx];
    let (id, title) = (s_of(t, "id"), s_of(t, "title"));
    let blks = t["blocks"].as_array().map_or(&[][..], Vec::as_slice);
    let mut lines = Vec::new();
    if let Some(tb) = bid {
        let blk =
            find_blk(blks, &tb).ok_or_else(|| nf(format!("Block not found in {id}: {tb}")))?;
        outline(std::slice::from_ref(blk), 0, &mut lines);
        return Ok(
            json!({ "id": id, "title": title, "blockId": tb, "outline": lines.join("\n"), "block": blk }),
        );
    }
    outline(blks, 0, &mut lines);
    if fmt == Some("compact") {
        return Ok(
            json!({ "id": id, "title": title, "tags": t["tags"], "outline": lines.join("\n") }),
        );
    }
    Ok(
        json!({ "id": id, "title": title, "tags": t["tags"], "outline": lines.join("\n"), "blocks": blks, "note": t }),
    )
}
fn search_blks(blks: &[Value], ndl: &str, best: &mut Option<(String, String)>) -> usize {
    let mut n = 0;
    for b in blks {
        let t = block_text(b, true);
        if !t.is_empty() && t.to_lowercase().contains(ndl) {
            n += 1;
            if best.is_none() {
                *best = Some((s_of(b, "id").into(), t.chars().take(160).collect()));
            }
        }
        if let Some(ch) = b["children"].as_array() {
            n += search_blks(ch, ndl, best);
        }
    }
    n
}
fn search_notes(
    b: &NotesBridge,
    q: &str,
    lim: usize,
    tag: Option<&str>,
    inc_del: bool,
) -> NotesRes<Value> {
    let (q, ndl, root) = (q.trim(), q.trim().to_lowercase(), b.read_state_sync()?);
    let tf = tag.map(str::trim).filter(|s| !s.is_empty());
    let mut rows: Vec<(f64, i64, Value)> = Vec::new();
    for n in notes_of(&root) {
        if !inc_del && is_del(n) {
            continue;
        }
        let tags = str_list(&n["tags"]);
        if tf.is_some_and(|want| !tags.iter().any(|t| t.eq_ignore_ascii_case(want))) {
            continue;
        }
        let (id, title) = (s_of(n, "id"), s_of(n, "title"));
        let (mut sc, mut fld, mut snip, mut bid) = (0.0, "block", String::new(), String::new());
        if !ndl.is_empty() {
            if title.to_lowercase().contains(&ndl) {
                (sc, fld, snip) = (sc + 10.0, "title", title.into());
            }
            if tags.iter().any(|t| t.to_lowercase().contains(&ndl)) {
                sc += 6.0;
                if snip.is_empty() {
                    (fld, snip) = ("tags", tags.join(", "));
                }
            }
            let mut best = None;
            let bh = search_blks(
                n["blocks"].as_array().map_or(&[], Vec::as_slice),
                &ndl,
                &mut best,
            );
            if bh > 0 {
                sc += (bh.min(5) as f64) * 4.0;
                if let Some((k, s)) = best {
                    bid = k;
                    if snip.is_empty() {
                        snip = s;
                    }
                }
            }
        }
        if sc > 0.0 || ndl.is_empty() {
            let rf = if bid.is_empty() {
                format!("orx-note://{id}")
            } else {
                format!("orx-note://{id}#{bid}")
            };
            let ts = n["updatedAt"].as_i64().unwrap_or(0);
            rows.push((sc, ts, json!({ "noteId": id, "title": title, "ref": rf, "score": sc, "matchField": fld, "snippet": snip })));
        }
    }
    rows.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    let hits: Vec<Value> = rows
        .into_iter()
        .take(lim.max(1))
        .map(|(_, _, v)| v)
        .collect();
    Ok(json!({ "query": q, "count": hits.len(), "hits": hits }))
}
fn create_note(b: &NotesBridge, args: &Value) -> NotesRes<Value> {
    let title = trim_s(&args["title"])
        .ok_or_else(|| NotesError::bad("Missing non-empty title."))?
        .to_string();
    let (text, folder, parent) = (
        trim_s(&args["text"]).map(String::from),
        trim_s(&args["folderId"]).map(String::from),
        trim_s(&args["parentId"]).map(String::from),
    );
    let tags = str_list(&args["tags"]);
    b.mutate_state_sync("mcp", Some("create_note"), move |root| {
        let now = system::now_ms();
        let id = sid("note", now);
        let blks: Vec<Value> =
            text.map_or_else(Vec::new, |t| vec![text_blk("paragraph", &t, None, now)]);
        let cnt = blks.len();
        let note = json!({
            "id": id, "title": title, "folderId": folder, "parentId": parent, "icon": Value::Null,
            "cover": Value::Null, "pinned": false, "tags": tags, "fullWidth": false,
            "fontStyle": "latex", "locked": false, "comments": [], "blocks": blks, "updatedAt": now,
        });
        let mut notes = notes_of(root).to_vec();
        notes.insert(0, note.clone());
        root.insert("notes".into(), Value::Array(notes));
        Ok((
            json!({ "ok": true, "noteId": id, "title": title, "blockCount": cnt, "note": note }),
            vec![note],
        ))
    })
}
fn append_blocks(b: &NotesBridge, args: &Value) -> NotesRes<Value> {
    let (nid, _) = parse_ref(s_of(args, "noteId"));
    let extra: Vec<Value> = args["blocks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|v| v.is_object())
        .cloned()
        .collect();
    let text = trim_s(&args["text"]).map(String::from);
    if extra.is_empty() && text.is_none() {
        return Err(NotesError::bad("Provide blocks array or non-empty text."));
    }
    let (callout, icon) = (
        args["callout"].as_bool() == Some(true),
        trim_s(&args["icon"]).unwrap_or("✨").to_string(),
    );
    mutate_note(b, &nid, "append_blocks", move |note, now| {
        let added = if !extra.is_empty() {
            extra
        } else {
            let t = text.unwrap_or_default();
            let props = callout.then(|| json!({ "tone": "tip", "icon": icon }));
            vec![text_blk(
                if callout { "callout" } else { "paragraph" },
                &t,
                props,
                now,
            )]
        };
        let first_id = added.first().map_or("", |v| s_of(v, "id")).to_string();
        let (cnt, note_id) = (added.len(), s_of(note, "id").to_string());
        if let Some(o) = note.as_object_mut() {
            let mut blks = o
                .get("blocks")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            blks.extend(added);
            o.insert("blocks".into(), Value::Array(blks));
        }
        Ok(json!({ "ok": true, "noteId": note_id, "blockId": first_id, "appendedCount": cnt }))
    })
}
fn rep_inline(c: &mut Value, old: &str, new: &str, all: bool, cnt: &mut usize) {
    if !all && *cnt > 0 {
        return;
    }
    if let Some(s) = c.as_str() {
        if all {
            let p: Vec<_> = s.split(old).collect();
            if p.len() > 1 {
                *cnt += p.len() - 1;
                *c = Value::String(p.join(new));
            }
        } else if let Some(i) = s.find(old) {
            *cnt += 1;
            *c = Value::String(format!("{}{new}{}", &s[..i], &s[i + old.len()..]));
        }
        return;
    }
    for it in c.as_array_mut().into_iter().flatten() {
        if !all && *cnt > 0 {
            break;
        }
        let target = if it["type"] == "text" {
            it.get_mut("text")
        } else {
            it.get_mut("content")
        };
        if let Some(v) = target {
            rep_inline(v, old, new, all, cnt);
        }
    }
}
fn patch_blk(blks: &mut [Value], bid: &str, a: &Value, found: &mut bool, reps: &mut usize) {
    for b in blks {
        if s_of(b, "id") == bid {
            *found = true;
            if let Some(o) = a["oldText"].as_str().filter(|s| !s.is_empty()) {
                if let Some(c) = b.get_mut("content") {
                    rep_inline(
                        c,
                        o,
                        s_of(a, "newText"),
                        a["replaceAll"].as_bool() == Some(true),
                        reps,
                    );
                }
            } else if let Some(t) = a["text"].as_str() {
                let c = if t.is_empty() {
                    json!([])
                } else {
                    json!([{ "type": "text", "text": t, "styles": {} }])
                };
                if let Some(o) = b.as_object_mut() {
                    o.insert("content".into(), c);
                }
            }
            if let Some(chk) = a["checked"].as_bool() {
                if let Some(o) = b.as_object_mut() {
                    if let Some(pm) = o
                        .entry("props")
                        .or_insert_with(|| json!({}))
                        .as_object_mut()
                    {
                        pm.insert("checked".into(), json!(chk));
                    }
                }
            }
            return;
        }
        if let Some(ch) = b.get_mut("children").and_then(Value::as_array_mut) {
            patch_blk(ch, bid, a, found, reps);
            if *found {
                return;
            }
        }
    }
}
fn update_block(b: &NotesBridge, args: &Value) -> NotesRes<Value> {
    let (nid, rbid) = parse_ref(s_of(args, "noteId"));
    let bid = trim_s(&args["blockId"])
        .map(String::from)
        .or(rbid)
        .ok_or_else(|| NotesError::bad("Missing blockId."))?;
    let has_rep = args["oldText"].as_str().is_some_and(|s| !s.is_empty());
    if !has_rep && !args["text"].is_string() && !args["checked"].is_boolean() {
        return Err(NotesError::bad(
            "Provide oldText+newText, text, or checked.",
        ));
    }
    let acl = args.clone();
    mutate_note(b, &nid, "update_block", move |note, _| {
        let (note_id, mut found, mut reps) = (s_of(note, "id").to_string(), false, 0usize);
        if let Some(blks) = note.get_mut("blocks").and_then(Value::as_array_mut) {
            patch_blk(blks, &bid, &acl, &mut found, &mut reps);
        }
        if !found {
            return Err(nf(format!("Block not found in {note_id}: {bid}")));
        }
        if has_rep && reps == 0 {
            return Err(NotesError::bad(format!(
                "Substring not found in block {bid}."
            )));
        }
        Ok(json!({ "ok": true, "noteId": note_id, "blockId": bid, "replacements": reps }))
    })
}
fn edit_target(b: &NotesBridge, target: &str, args: &Value) -> NotesRes<Value> {
    let (nid, rbid) = parse_ref(target);
    let bid = trim_s(&args["blockId"]).map(String::from).or(rbid);
    if let Some(block_id) = bid {
        let mut patched = args.as_object().cloned().unwrap_or_default();
        patched.insert("noteId".into(), json!(nid));
        patched.insert("blockId".into(), json!(block_id));
        return update_block(b, &Value::Object(patched));
    }
    let Some(title) = args["text"].as_str() else {
        return Err(NotesError::bad(
            "Provide a `#<blockId>` reference or `--text` to update the note title.",
        ));
    };
    let next_title = title.to_string();
    mutate_note(b, &nid, "edit_note_title", move |note, _| {
        let note_id = s_of(note, "id").to_string();
        if let Some(o) = note.as_object_mut() {
            o.insert("title".into(), json!(next_title));
        }
        Ok(json!({ "ok": true, "noteId": note_id, "title": next_title }))
    })
}
fn collect_widget_ids(blks: &[Value], cid_flt: Option<&str>, out: &mut Vec<String>) {
    for b in blks {
        if b["type"] == "widget" {
            let cid = s_of(&b["props"], "componentId");
            if cid_flt.is_none_or(|want| want == cid) {
                let id = s_of(b, "id");
                if !id.is_empty() {
                    out.push(id.into());
                }
            }
        }
        if let Some(ch) = b["children"].as_array() {
            collect_widget_ids(ch, cid_flt, out);
        }
    }
}
fn parse_stored_widget_props(b: &Value) -> NotesRes<Map<String, Value>> {
    match b["props"].get("propsJson") {
        None | Some(Value::Null) => Ok(Map::new()),
        Some(Value::String(s)) if s.trim().is_empty() => Ok(Map::new()),
        Some(Value::String(s)) => {
            let v: Value = serde_json::from_str(s).map_err(|e| {
                NotesError::msg(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    format!("Stored widget propsJson is invalid JSON: {e}"),
                )
            })?;
            v.as_object().cloned().ok_or_else(|| {
                NotesError::msg(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "Stored widget propsJson must be a JSON object.",
                )
            })
        }
        Some(_) => Err(NotesError::msg(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Stored widget propsJson must be a JSON string.",
        )),
    }
}
fn patch_widget_blk(blks: &mut [Value], bid: &str, a: &Value, out: &mut Option<NotesRes<Value>>) {
    for b in blks {
        if s_of(b, "id") == bid {
            if b["type"] != "widget" {
                *out = Some(Err(NotesError::bad(format!(
                    "Block {bid} is not a widget block."
                ))));
                return;
            }
            let cur_raw = b["props"]["propsJson"].as_str().unwrap_or("{}");
            if let Some(exp) = a["expectedPropsJson"].as_str() {
                if cur_raw != exp {
                    *out = Some(Err(NotesError::msg(
                        StatusCode::CONFLICT,
                        "WIDGET_PROPS_CHANGED: widget props changed since read.",
                    )));
                    return;
                }
            }
            let next_pair: NotesRes<(String, Value)> = if let Some(raw) = a["propsJson"].as_str() {
                serde_json::from_str::<Value>(raw)
                    .map_err(|e| NotesError::bad(format!("Field `propsJson` is invalid JSON: {e}")))
                    .and_then(|v| {
                        v.is_object().then(|| (raw.to_string(), v)).ok_or_else(|| {
                            NotesError::bad("Field `propsJson` must be a JSON object string.")
                        })
                    })
            } else if let Some(patch_obj) = a["propsPatch"].as_object() {
                parse_stored_widget_props(b).and_then(|mut cur_obj| {
                    for (k, v) in patch_obj {
                        cur_obj.insert(k.clone(), v.clone());
                    }
                    let val = Value::Object(cur_obj);
                    let encoded = serde_json::to_string(&val)?;
                    Ok((encoded, val))
                })
            } else if a["caption"].is_string() || a["heightPx"].is_number() {
                parse_stored_widget_props(b).map(|obj| (cur_raw.to_string(), Value::Object(obj)))
            } else {
                Err(NotesError::bad(
                    "Provide `propsPatch`, `propsJson`, `caption`, or `heightPx`.",
                ))
            };
            let (next_str, parsed) = match next_pair {
                Ok(pair) => pair,
                Err(e) => {
                    *out = Some(Err(e));
                    return;
                }
            };
            let cid = s_of(&b["props"], "componentId").to_string();
            if let Some(pm) = b.as_object_mut().and_then(|o| {
                o.entry("props")
                    .or_insert_with(|| json!({}))
                    .as_object_mut()
            }) {
                if a["propsJson"].is_string() || a["propsPatch"].is_object() {
                    pm.insert("propsJson".into(), json!(next_str));
                }
                if let Some(cap) = a["caption"].as_str() {
                    pm.insert("caption".into(), json!(cap));
                }
                if let Some(h) = a["heightPx"].as_f64() {
                    pm.insert("heightPx".into(), json!(h.max(0.0).round() as i64));
                }
            }
            *out = Some(Ok(json!({
                "componentId": cid,
                "propsJson": next_str,
                "props": parsed,
            })));
            return;
        }
        if let Some(ch) = b.get_mut("children").and_then(Value::as_array_mut) {
            patch_widget_blk(ch, bid, a, out);
            if out.is_some() {
                return;
            }
        }
    }
}
fn update_widget_in_note(b: &NotesBridge, args: &Value) -> NotesRes<Value> {
    let (nid, rbid) = parse_ref(s_of(args, "noteId"));
    let explicit_bid = trim_s(&args["blockId"]).map(String::from).or(rbid);
    let cid_flt = trim_s(&args["componentId"]).map(String::from);
    let acl = args.clone();
    mutate_note(b, &nid, "update_widget_in_note", move |note, _| {
        let note_id = s_of(note, "id").to_string();
        let target_bid = if let Some(b) = explicit_bid {
            b
        } else {
            let mut hits = Vec::new();
            collect_widget_ids(
                note["blocks"].as_array().map_or(&[], Vec::as_slice),
                cid_flt.as_deref(),
                &mut hits,
            );
            match hits.as_slice() {
                [only] => only.clone(),
                [] => return Err(nf(format!("No matching widget block found in {note_id}."))),
                _ => {
                    return Err(NotesError::bad(
                        "Multiple widget blocks found; specify `blockId`.",
                    ))
                }
            }
        };
        let mut res = None;
        if let Some(blks) = note.get_mut("blocks").and_then(Value::as_array_mut) {
            patch_widget_blk(blks, &target_bid, &acl, &mut res);
        }
        let info =
            res.ok_or_else(|| nf(format!("Widget block not found in {note_id}: {target_bid}")))??;
        Ok(json!({
            "ok": true,
            "noteId": note_id,
            "blockId": target_bid,
            "componentId": info["componentId"],
            "propsJson": info["propsJson"],
            "props": info["props"],
        }))
    })
}
fn ledgers<'a>(blks: &'a [Value], out: &mut Vec<&'a Value>) {
    for b in blks {
        if b["type"] == "widget" && b["props"]["componentId"] == "bug-ledger" {
            out.push(b);
        }
        if let Some(ch) = b["children"].as_array() {
            ledgers(ch, out);
        }
    }
}
fn collect_bugs(b: &NotesBridge, nflt: Option<&str>, bflt: Option<&str>) -> NotesRes<Vec<Value>> {
    let (root, mut rows) = (b.read_state_sync()?, Vec::new());
    for n in notes_of(&root) {
        let nid = s_of(n, "id");
        if is_del(n) || nflt.is_some_and(|f| f != nid) {
            continue;
        }
        let mut blks = Vec::new();
        ledgers(n["blocks"].as_array().map_or(&[], Vec::as_slice), &mut blks);
        for blk in blks {
            let bid = s_of(blk, "id");
            if bflt.is_some_and(|f| f != bid) {
                continue;
            }
            for iss in parse_stored_widget_props(blk)?
                .get("issues")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if iss["id"].is_string() {
                    rows.push(json!({ "noteId": nid, "noteTitle": s_of(n, "title"), "blockId": bid, "issue": iss }));
                }
            }
        }
    }
    Ok(rows)
}
fn apply_issue_patch(iss: &mut Map<String, Value>, a: &Value, now: i64) {
    for k in ["title", "status", "category", "priority", "report"] {
        if let Some(v) = a[k].as_str() {
            iss.insert(k.into(), json!(v));
        }
    }
    if let Some(v) = a.get("parentId").filter(|v| v.is_null() || v.is_string()) {
        iss.insert("parentId".into(), v.clone());
    }
    if a["tags"].is_array() {
        let uniq: Vec<String> = str_list(&a["tags"])
            .into_iter()
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        iss.insert("tags".into(), json!(uniq));
    }
    if a["addTags"].is_array() || a["removeTags"].is_array() {
        let drop: HashSet<String> = str_list(&a["removeTags"]).into_iter().collect();
        let mut cur: Vec<String> = iss.get("tags").map_or_else(Vec::new, str_list);
        cur.retain(|t| !drop.contains(t));
        for t in str_list(&a["addTags"]) {
            if !cur.contains(&t) {
                cur.push(t);
            }
        }
        iss.insert("tags".into(), json!(cur));
    }
    if let Some(dp) = a["debugPatch"].as_object() {
        let mut dbg = iss
            .get("debug")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        for (k, v) in dp {
            match trim_s(v) {
                Some(s) => {
                    dbg.insert(k.clone(), json!(s));
                }
                None => {
                    dbg.remove(k);
                }
            }
        }
        iss.insert("debug".into(), Value::Object(dbg));
    }
    let add_notes = str_list(&a["appendNotes"]);
    if !add_notes.is_empty() {
        let mut ns = iss
            .get("notes")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        ns.extend(add_notes.into_iter().map(|s| json!(s)));
        iss.insert("notes".into(), Value::Array(ns));
    }
    if let Some(ev) = a["attachEvidence"].as_array() {
        let mut cur = iss
            .get("evidence")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for it in ev.iter().filter_map(Value::as_object) {
            if let Some(src) = it.get("src").and_then(trim_s) {
                let mut rec = Map::from_iter([("src".into(), json!(src))]);
                if let Some(cap) = it.get("caption").and_then(trim_s) {
                    rec.insert("caption".into(), json!(cap));
                }
                cur.push(Value::Object(rec));
            }
        }
        iss.insert("evidence".into(), Value::Array(cur));
    }
    if let Some(line) = trim_s(&a["appendBodyText"]) {
        if let Some(bb) = iss.get_mut("bodyBlocks").and_then(Value::as_array_mut) {
            bb.push(text_blk("paragraph", line, None, now));
        } else {
            let mut ns = iss
                .get("notes")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            ns.push(json!(line));
            iss.insert("notes".into(), Value::Array(ns));
        }
    }
}
fn patch_ledger_blk(
    blks: &mut [Value],
    tbid: &str,
    iid: &str,
    a: &Value,
    create: bool,
    now: i64,
    out: &mut Option<Value>,
) -> NotesRes<()> {
    for b in blks {
        if s_of(b, "id") == tbid
            && b["type"] == "widget"
            && b["props"]["componentId"] == "bug-ledger"
        {
            let mut props = parse_stored_widget_props(b)?;
            let mut issues = match props.get("issues") {
                None | Some(Value::Null) => Vec::new(),
                Some(Value::Array(arr)) => arr.clone(),
                Some(_) => {
                    return Err(NotesError::msg(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "Stored bug-ledger `issues` must be a JSON array.",
                    ));
                }
            };
            let pos = issues.iter().position(|it| s_of(it, "id") == iid);
            if pos.is_none() && !create {
                return Err(nf(format!("Bug ledger issue not found: {iid}")));
            }
            let mut iss = match pos {
                Some(i) => issues[i].as_object().cloned().ok_or_else(|| {
                    NotesError::msg(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "Stored bug-ledger issue must be a JSON object.",
                    )
                })?,
                None => Map::from_iter([
                    ("id".into(), json!(iid)),
                    (
                        "parentId".into(),
                        a["parentId"].as_str().map_or(Value::Null, |s| json!(s)),
                    ),
                    ("title".into(), json!(trim_s(&a["title"]).unwrap_or(iid))),
                    ("status".into(), json!("待处理")),
                ]),
            };
            apply_issue_patch(&mut iss, a, now);
            let val = Value::Object(iss);
            match pos {
                Some(i) => issues[i] = val.clone(),
                None => issues.push(val.clone()),
            }
            props.insert("issues".into(), Value::Array(issues));
            if let Some(pm) = b.get_mut("props").and_then(Value::as_object_mut) {
                pm.insert(
                    "propsJson".into(),
                    json!(serde_json::to_string(&Value::Object(props))?),
                );
            }
            *out = Some(val);
            return Ok(());
        }
        if let Some(ch) = b.get_mut("children").and_then(Value::as_array_mut) {
            patch_ledger_blk(ch, tbid, iid, a, create, now, out)?;
            if out.is_some() {
                return Ok(());
            }
        }
    }
    Ok(())
}
fn patch_bug(b: &NotesBridge, args: &Value) -> NotesRes<Value> {
    let iid = trim_s(&args["issueId"])
        .ok_or_else(|| NotesError::bad("Missing required non-empty issueId."))?
        .to_string();
    let (rnid, rbid) = (
        trim_s(&args["noteId"]).map(String::from),
        trim_s(&args["blockId"]).map(String::from),
    );
    let (create, acl) = (args["create"].as_bool() == Some(true), args.clone());
    b.mutate_state_sync("mcp", Some("patch_bug_ledger_issue"), move |root| {
        let mut notes = notes_of(root).to_vec();
        let pick = |need_hit: bool| -> NotesRes<Option<(usize, String)>> {
            for (i, n) in notes.iter().enumerate() {
                if is_del(n) || rnid.as_deref().is_some_and(|id| s_of(n, "id") != id) {
                    continue;
                }
                let mut blks = Vec::new();
                ledgers(n["blocks"].as_array().map_or(&[], Vec::as_slice), &mut blks);
                for blk in blks {
                    let bid = s_of(blk, "id");
                    if rbid.as_deref().is_some_and(|f| f != bid) {
                        continue;
                    }
                    let props = parse_stored_widget_props(blk)?;
                    let has = props
                        .get("issues")
                        .and_then(Value::as_array)
                        .is_some_and(|arr| arr.iter().any(|it| s_of(it, "id") == iid));
                    if !need_hit || has {
                        return Ok(Some((i, bid.into())));
                    }
                }
            }
            Ok(None)
        };
        let picked = match pick(true)? {
            Some(found) => Some(found),
            None if create => pick(false)?,
            None => None,
        };
        let (idx, tbid) = picked.ok_or_else(|| nf(format!("Bug ledger issue not found: {iid}")))?;
        if is_locked_or_del(&notes[idx]) {
            return Err(NotesError::bad("Note is locked or in the trash."));
        }
        let backup = notes[idx].clone();
        let now = system::now_ms().max(notes[idx]["updatedAt"].as_i64().unwrap_or(0) + 1);
        let note_id = s_of(&notes[idx], "id").to_string();
        let mut out = None;
        if let Some(blks) = notes[idx].get_mut("blocks").and_then(Value::as_array_mut) {
            patch_ledger_blk(blks, &tbid, &iid, &acl, create, now, &mut out)?;
        }
        let iss = out.ok_or_else(|| nf(format!("Bug ledger issue not found: {iid}")))?;
        if let Some(o) = notes[idx].as_object_mut() {
            o.insert("updatedAt".into(), json!(now));
        }
        root.insert("notes".into(), Value::Array(notes));
        Ok((
            json!({ "ok": true, "noteId": note_id, "blockId": tbid, "issueId": iid, "issue": iss }),
            vec![backup],
        ))
    })
}
fn mcp_tools() -> Value {
    let t = |n: &str, d: &str, p: Value, r: &[&str]| {
        let mut s = json!({ "type": "object", "properties": p });
        if !r.is_empty() {
            s["required"] = json!(r);
        }
        json!({ "name": n, "description": d, "inputSchema": s })
    };
    let (s, bl, num) = (
        json!({"type": "string"}),
        json!({"type": "boolean"}),
        json!({"type": "number"}),
    );
    let (arr_s, arr_o) = (
        json!({"type": "array", "items": s}),
        json!({"type": "array", "items": {"type": "object"}}),
    );
    json!([
        t(
            "list_notes",
            "List local notes.",
            json!({"includeDeleted": bl}),
            &[]
        ),
        t(
            "get_note",
            "Inspect a note or block subtree.",
            json!({"noteId": s, "blockId": s, "format": {"type": "string", "enum": ["compact", "raw"]}}),
            &[]
        ),
        t(
            "search_notes",
            "Search notes by title, tags, and blocks.",
            json!({"query": s, "limit": num, "tag": s, "includeDeleted": bl}),
            &["query"]
        ),
        t(
            "create_note",
            "Create a new note.",
            json!({"title": s, "text": s, "folderId": s, "parentId": s, "tags": arr_s}),
            &["title"]
        ),
        t(
            "append_blocks",
            "Append blocks or text to a note.",
            json!({"noteId": s, "blocks": arr_o, "text": s, "callout": bl, "icon": s}),
            &[]
        ),
        t(
            "update_block",
            "Patch substring, replace text, or toggle checked on a block.",
            json!({"noteId": s, "blockId": s, "oldText": s, "newText": s, "replaceAll": bl, "text": s, "checked": bl}),
            &[]
        ),
        t(
            "update_widget_in_note",
            "Update propsJson (via propsPatch or propsJson), caption, or heightPx of a widget block in a note.",
            json!({"noteId": s, "blockId": s, "componentId": s, "propsPatch": {"type": "object"}, "propsJson": s, "expectedPropsJson": s, "caption": s, "heightPx": num}),
            &[]
        ),
        t(
            "patch_bug_ledger_issue",
            "Atomically patch or create a bug-ledger issue.",
            json!({"issueId": s, "noteId": s, "blockId": s, "create": bl, "title": s, "status": s, "category": s, "priority": s, "parentId": {"type": ["string", "null"]}, "report": s, "tags": arr_s, "addTags": arr_s, "removeTags": arr_s, "debugPatch": {"type": "object"}, "appendNotes": arr_s, "attachEvidence": arr_o, "appendBodyText": s}),
            &["issueId"]
        ),
        t(
            "list_plugins",
            "List installed .orxplugin extensions and catalog packages.",
            json!({}),
            &[]
        ),
        t(
            "install_plugin",
            "Install a .orxplugin package from a file path or catalog id.",
            json!({"target": s}),
            &["target"]
        ),
        t(
            "set_plugin_enabled",
            "Enable or disable an installed .orxplugin extension.",
            json!({"id": s, "enabled": bl}),
            &["id", "enabled"]
        ),
        t(
            "remove_plugin",
            "Remove an installed .orxplugin extension.",
            json!({"id": s}),
            &["id"]
        ),
    ])
}
fn call_tool(b: &NotesBridge, name: &str, a: &Value) -> NotesRes<Value> {
    match name {
        "list_notes" => list_notes(b, a["includeDeleted"].as_bool() == Some(true)),
        "get_note" => get_note(
            b,
            a["noteId"].as_str(),
            a["blockId"].as_str(),
            a["format"].as_str(),
        ),
        "search_notes" => search_notes(
            b,
            s_of(a, "query"),
            a["limit"].as_u64().map_or(20, |n| n as usize),
            a["tag"].as_str(),
            a["includeDeleted"].as_bool() == Some(true),
        ),
        "create_note" => create_note(b, a),
        "append_blocks" => append_blocks(b, a),
        "update_block" => update_block(b, a),
        "update_widget_in_note" => update_widget_in_note(b, a),
        "patch_bug_ledger_issue" => patch_bug(b, a),
        "list_plugins" => b.list_plugins_sync(),
        "install_plugin" => b.install_plugin_target_sync(s_of(a, "target")),
        "set_plugin_enabled" => b.set_plugin_enabled_sync(
            s_of(a, "id"),
            a["enabled"]
                .as_bool()
                .ok_or_else(|| NotesError::bad("Field `enabled` required."))?,
        ),
        "remove_plugin" => b.delete_plugin_sync(s_of(a, "id")),
        _ => Err(NotesError::bad(format!("Unknown tool: {name}"))),
    }
}
fn read_frame(r: &mut impl BufRead) -> std::io::Result<Option<(bool, String)>> {
    let mut line = String::new();
    let cl = |h: &str| {
        let (k, v) = h.split_once(':')?;
        k.trim()
            .eq_ignore_ascii_case("content-length")
            .then(|| v.trim().parse::<usize>().ok())
            .flatten()
    };
    loop {
        line.clear();
        if r.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if t.starts_with('{') {
            return Ok(Some((false, t.into())));
        }
        let mut len = cl(t);
        loop {
            line.clear();
            if r.read_line(&mut line)? == 0 {
                return Ok(None);
            }
            let h = line.trim();
            if h.is_empty() {
                break;
            }
            len = cl(h).or(len);
        }
        let Some(n) = len.filter(|&n| n <= MAX_STDIO) else {
            continue;
        };
        let mut buf = vec![0u8; n];
        r.read_exact(&mut buf)?;
        return Ok(Some((true, String::from_utf8_lossy(&buf).into_owned())));
    }
}
fn write_frame(w: &mut impl Write, use_cl: bool, v: &Value) -> std::io::Result<()> {
    let s = serde_json::to_string(v).unwrap_or_else(|_| "{}".into());
    if use_cl {
        write!(w, "Content-Length: {}\r\n\r\n{s}", s.len())?;
    } else {
        writeln!(w, "{s}")?;
    }
    w.flush()
}
pub fn run_mcp() -> Result<()> {
    let (b, stdin, stdout) = (NotesBridge::from_env(), std::io::stdin(), std::io::stdout());
    let (mut rd, mut wr) = (BufReader::new(stdin.lock()), stdout.lock());
    while let Some((use_cl, raw)) = read_frame(&mut rd)? {
        let msg: Value = match serde_json::from_str(&raw) {
            Ok(v) => v,
            Err(_) => {
                let err = json!({"jsonrpc": "2.0", "id": Value::Null, "error": {"code": -32700, "message": "Parse error"}});
                write_frame(&mut wr, use_cl, &err)?;
                continue;
            }
        };
        let m = s_of(&msg, "method");
        if m.starts_with("notifications/") || msg.get("id").is_none_or(Value::is_null) {
            continue;
        }
        let (id, p) = (msg["id"].clone(), &msg["params"]);
        let resp = match m {
            "initialize" => {
                let ver = trim_s(&p["protocolVersion"]).unwrap_or("2024-11-05");
                json!({"jsonrpc": "2.0", "id": id, "result": {"protocolVersion": ver, "capabilities": {"tools": {}}, "serverInfo": {"name": "openresearch-notes", "version": env!("CARGO_PKG_VERSION")}}})
            }
            "ping" => json!({"jsonrpc": "2.0", "id": id, "result": {}}),
            "tools/list" => json!({"jsonrpc": "2.0", "id": id, "result": {"tools": mcp_tools()}}),
            "tools/call" => {
                let args = p
                    .get("arguments")
                    .filter(|v| v.is_object())
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                match call_tool(&b, s_of(p, "name"), &args) {
                    Ok(v) => {
                        let txt =
                            serde_json::to_string_pretty(&v).unwrap_or_else(|_| v.to_string());
                        json!({"jsonrpc": "2.0", "id": id, "result": {"content": [{"type": "text", "text": txt}]}})
                    }
                    Err(e) => {
                        json!({"jsonrpc": "2.0", "id": id, "result": {"isError": true, "content": [{"type": "text", "text": e.to_string()}]}})
                    }
                }
            }
            _ => {
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": format!("Method not found: {m}")}})
            }
        };
        write_frame(&mut wr, use_cl, &resp)?;
    }
    Ok(())
}
fn emit(json_out: bool, v: &Value, text: impl FnOnce(&Value)) -> Result<()> {
    if json_out {
        println!("{}", serde_json::to_string_pretty(v)?);
    } else {
        text(v);
    }
    Ok(())
}
pub async fn run(args: NotesArgs) -> Result<()> {
    let b = NotesBridge::from_env();
    match args.command {
        NotesCommand::Ls { json } => emit(json, &list_notes(&b, false)?, |r| {
            for n in r["notes"].as_array().into_iter().flatten() {
                println!(
                    "{}  [{} blk]  {}",
                    s_of(n, "id"),
                    n["blockCount"].as_u64().unwrap_or(0),
                    s_of(n, "title")
                );
            }
        })?,
        NotesCommand::Read { note_id, json } => {
            emit(json, &get_note(&b, Some(&note_id), None, None)?, |r| {
                println!("# {}", s_of(r, "title"));
                let o = s_of(r, "outline");
                if !o.is_empty() {
                    println!("{o}");
                }
            })?
        }
        NotesCommand::Search { query, json } => {
            emit(json, &search_notes(&b, &query, 20, None, false)?, |r| {
                for h in r["hits"].as_array().into_iter().flatten() {
                    println!(
                        "{}  {}  {}",
                        s_of(h, "noteId"),
                        s_of(h, "title"),
                        s_of(h, "snippet")
                    );
                }
            })?
        }
        NotesCommand::Create {
            title,
            text,
            folder,
            json,
        } => emit(
            json,
            &create_note(
                &b,
                &json!({"title": title, "text": text, "folderId": folder}),
            )?,
            |r| {
                println!("Created {} ({})", s_of(r, "noteId"), s_of(r, "title"));
            },
        )?,
        NotesCommand::Append {
            note_id,
            text,
            json,
        } => emit(
            json,
            &append_blocks(&b, &json!({"noteId": note_id, "text": text}))?,
            |r| {
                println!("Appended {} to {}", s_of(r, "blockId"), s_of(r, "noteId"));
            },
        )?,
        NotesCommand::Edit {
            target,
            text,
            old_text,
            new_text,
            replace_all,
            checked,
            json,
        } => {
            let mut payload = Map::from_iter([("replaceAll".into(), json!(replace_all))]);
            for (k, v) in [("text", text), ("oldText", old_text), ("newText", new_text)] {
                if let Some(val) = v {
                    payload.insert(k.into(), json!(val));
                }
            }
            if let Some(c) = checked {
                payload.insert("checked".into(), json!(c));
            }
            emit(
                json,
                &edit_target(&b, &target, &Value::Object(payload))?,
                |r| {
                    if let Some(bid) = r["blockId"].as_str() {
                        println!("Updated block {bid} in {}", s_of(r, "noteId"));
                    } else {
                        println!("Updated note {}", s_of(r, "noteId"));
                    }
                },
            )?;
        }
        NotesCommand::Bug(bug) => match bug.command {
            BugCommand::Ls {
                scope,
                status,
                priority,
                json,
            } => {
                let mut rows = collect_bugs(&b, scope.note.as_deref(), scope.block.as_deref())?;
                if let Some(st) = status.as_deref() {
                    rows.retain(|r| r["issue"]["status"].as_str().unwrap_or("待处理") == st);
                }
                if let Some(pr) = priority.as_deref() {
                    rows.retain(|r| r["issue"]["priority"].as_str() == Some(pr));
                }
                emit(json, &json!({"count": rows.len(), "issues": rows}), |r| {
                    for row in r["issues"].as_array().into_iter().flatten() {
                        let i = &row["issue"];
                        let (st, pr) = (
                            i["status"].as_str().unwrap_or("待处理"),
                            i["priority"].as_str().unwrap_or("normal"),
                        );
                        println!(
                            "{}  [{st}/{pr}]  {}  ({}#{})",
                            s_of(i, "id"),
                            s_of(i, "title"),
                            s_of(row, "noteId"),
                            s_of(row, "blockId")
                        );
                    }
                })?;
            }
            BugCommand::Show { issue_id, scope } => {
                let hit = collect_bugs(&b, scope.note.as_deref(), scope.block.as_deref())?
                    .into_iter()
                    .find(|r| s_of(&r["issue"], "id") == issue_id)
                    .ok_or_else(|| nf(format!("Bug issue not found: {issue_id}")))?;
                emit(true, &hit, |_| {})?;
            }
            BugCommand::Patch {
                issue_id,
                scope,
                status,
                category,
                priority,
                title,
                note_text,
                create,
            } => {
                let mut p = Map::from_iter([
                    ("issueId".into(), json!(issue_id)),
                    ("create".into(), json!(create)),
                ]);
                for (k, v) in [
                    ("noteId", scope.note),
                    ("blockId", scope.block),
                    ("status", status),
                    ("category", category),
                    ("priority", priority),
                    ("title", title),
                    ("appendBodyText", note_text),
                ] {
                    if let Some(val) = v {
                        p.insert(k.into(), json!(val));
                    }
                }
                emit(true, &patch_bug(&b, &Value::Object(p))?, |_| {})?;
            }
        },
        NotesCommand::Plugin(pl) => match pl.command {
            PluginCommand::Ls { json } => emit(json, &b.list_plugins_sync()?, |r| {
                for p in r["installed"].as_array().into_iter().flatten() {
                    let (m, st) = (
                        &p["manifest"],
                        if p["enabled"].as_bool() == Some(true) {
                            "enabled"
                        } else {
                            "disabled"
                        },
                    );
                    println!(
                        "{}  [{st}]  {} ({})",
                        s_of(m, "id"),
                        s_of(m, "name"),
                        s_of(m, "version")
                    );
                }
            })?,
            PluginCommand::Install { target, json } => {
                emit(json, &b.install_plugin_target_sync(&target)?, |r| {
                    println!("Installed plugin {}", s_of(&r["manifest"], "id"));
                })?
            }
            PluginCommand::Enable { id, json } => {
                emit(json, &b.set_plugin_enabled_sync(&id, true)?, |r| {
                    println!("Enabled plugin {}", s_of(r, "id"));
                })?
            }
            PluginCommand::Disable { id, json } => {
                emit(json, &b.set_plugin_enabled_sync(&id, false)?, |r| {
                    println!("Disabled plugin {}", s_of(r, "id"));
                })?
            }
            PluginCommand::Remove { id, json } => emit(json, &b.delete_plugin_sync(&id)?, |r| {
                println!("Removed plugin {}", s_of(r, "id"));
            })?,
        },
        NotesCommand::Mcp => run_mcp()?,
    }
    Ok(())
}
