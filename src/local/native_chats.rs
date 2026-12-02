use std::collections::HashSet;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::error::{anyhow, Context, Result};
use crate::local::chat::WirePart;
use crate::local::native_store::{self, NativeStore};
use crate::store::{now_ms, Store, StoredChatMessage, StoredChatSession};

const PROBE_BYTES: u64 = 16 * 1024;

pub const LISTING_LIMIT: usize = 200;

const BACKFILL_MESSAGES: usize = 500;

const PROMPT_TITLE_CHARS: usize = 80;

pub struct NativeChat {
    pub harness: &'static str,
    pub native_id: String,
    pub title: Option<String>,
    pub cwd: Option<String>,
    pub updated_at: i64,
}

pub struct NativeMessage {
    pub role: &'static str,
    pub text: String,
    pub created_at: i64,
}

pub fn is_importable(harness: &str) -> bool {
    matches!(harness, "claude-code" | "codex")
}

pub fn list(owned: &HashSet<String>, limit: usize) -> Vec<NativeChat> {
    let mut found: Vec<(i64, ChatSource)> = claude_sources()
        .into_iter()
        .chain(codex_sources())
        .filter(|(_, source)| !owned.contains(source.native_id()))
        .collect();
    found.sort_by_key(|(updated_at, _)| std::cmp::Reverse(*updated_at));
    found.truncate(limit * 2);
    let mut chats: Vec<NativeChat> = found
        .into_iter()
        .filter_map(|(updated_at, source)| source.describe(updated_at))
        .collect();
    chats.truncate(limit);
    chats
}

pub(crate) fn selection_model(
    catalog: &Value,
    harness: &str,
    profile: Option<&str>,
    native_id: &str,
) -> Result<Option<String>> {
    if harness == "claude-code" {
        return Ok(crate::local::harness::catalog_default(
            catalog, harness, profile,
        ));
    }
    if harness != "codex" {
        return Ok(None);
    }
    let Some(location) = native_store::codex_session(native_id)? else {
        return Ok(None);
    };
    let path = location.path;
    let file = std::io::BufReader::new(
        std::fs::File::open(&path)
            .with_context(|| format!("Could not open Codex rollout {}", path.display()))?,
    );
    let mut native = None;
    for line in std::io::BufRead::lines(file) {
        let line =
            line.with_context(|| format!("Could not read Codex rollout {}", path.display()))?;
        let Ok(record) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if record["type"] != "turn_context" {
            continue;
        }
        if let Some(model) = record["payload"]["model"]
            .as_str()
            .filter(|model| crate::local::harness::concrete_model(model) && *model != "<synthetic>")
        {
            native = Some(model.to_owned());
        }
    }
    let Some(native) = native else {
        return Ok(None);
    };
    let models = crate::local::harness::catalog_entry(catalog, harness, profile)
        .and_then(|entry| entry["models"].as_array());
    let mut matches = models
        .into_iter()
        .flatten()
        .filter(|model| model["id"] == native || model["resolvedModel"] == native);
    let mapped = matches.next().and_then(|model| model["id"].as_str());
    Ok(match (mapped, matches.next()) {
        (Some(model), None) => Some(model.to_owned()),
        _ => Some(native),
    })
}

pub fn transcript(harness: &str, native_id: &str) -> Result<Vec<NativeMessage>> {
    let path = match harness {
        "claude-code" => native_store::claude_session(native_id)?.map(|s| s.path),
        "codex" => native_store::codex_session(native_id)?.map(|s| s.path),
        _ => None,
    };
    let path = path.ok_or_else(|| anyhow!("that chat is no longer on disk"))?;
    let file = std::io::BufReader::new(std::fs::File::open(&path)?);
    let mut spoken = std::collections::VecDeque::new();
    for line in std::io::BufRead::lines(file) {
        let Ok(line) = line else { continue };
        let Ok(record) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let parsed = match harness {
            "claude-code" => claude_message(&record),
            _ => codex_message(&record),
        };
        if let Some(message) = parsed {
            if spoken.len() == BACKFILL_MESSAGES {
                spoken.pop_front();
            }
            spoken.push_back(message);
        }
    }
    Ok(spoken.into())
}

enum ChatSource {
    Claude { native_id: String, path: PathBuf },
    Codex(NativeChat),
}

impl ChatSource {
    fn native_id(&self) -> &str {
        match self {
            ChatSource::Claude { native_id, .. } => native_id,
            ChatSource::Codex(chat) => &chat.native_id,
        }
    }

    fn describe(self, updated_at: i64) -> Option<NativeChat> {
        let (native_id, path) = match self {
            ChatSource::Codex(chat) => return Some(chat),
            ChatSource::Claude { native_id, path } => (native_id, path),
        };
        let head = read_window(&path, false)?;
        let cwd = pick_lines(&head, false, |record| {
            record
                .get("cwd")
                .and_then(Value::as_str)
                .map(str::to_string)
        });
        if cwd.as_deref().is_some_and(is_temporary) {
            return None;
        }
        Some(NativeChat {
            harness: "claude-code",
            native_id,
            title: probe_tail(&path, claude_title)
                .or_else(|| pick_lines(&head, true, claude_title))
                .or_else(|| pick_lines(&head, false, first_prompt)),
            cwd,
            updated_at,
        })
    }
}

/// orx spawns throwaway children (its auto-titler) in a temp directory; their
/// transcripts are not chats the user had. Compared canonically because macOS
/// records the cwd as `/private/var/...` while `temp_dir()` reports `/var/...`.
fn is_temporary(cwd: &str) -> bool {
    let temp = std::env::temp_dir();
    let canonical = std::fs::canonicalize(&temp).unwrap_or_else(|_| temp.clone());
    let path = Path::new(cwd);
    path.starts_with(&temp) || path.starts_with(&canonical)
}

fn claude_title(record: &Value) -> Option<String> {
    match record.get("type").and_then(Value::as_str)? {
        "custom-title" => record.get("customTitle"),
        "ai-title" => record.get("aiTitle"),
        _ => None,
    }
    .and_then(Value::as_str)
    .map(str::to_string)
}

fn first_prompt(record: &Value) -> Option<String> {
    let message = claude_message(record).filter(|message| message.role == "user")?;
    let line = message
        .text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with('<'))?;
    Some(line.chars().take(PROMPT_TITLE_CHARS).collect())
}

const INJECTED_BLOCKS: [&str; 4] = [
    "system-reminder",
    "local-command-caveat",
    "command-message",
    "task-notification",
];

fn without_injected_blocks(text: String) -> String {
    let mut text = text;
    for tag in INJECTED_BLOCKS {
        let (open, close) = (format!("<{tag}>"), format!("</{tag}>"));
        while let Some(start) = text.find(&open) {
            let end = match text[start..].find(&close) {
                Some(end) => start + end + close.len(),
                None => text.len(),
            };
            text.replace_range(start..end, "");
        }
    }
    text.trim().to_string()
}

fn claude_message(record: &Value) -> Option<NativeMessage> {
    if record.get("isSidechain").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let role = match record.get("type").and_then(Value::as_str)? {
        "user" => "user",
        "assistant" => "assistant",
        _ => return None,
    };
    let text = without_injected_blocks(content_text(record.get("message")?.get("content")?));
    (!text.is_empty()).then(|| NativeMessage {
        role,
        text,
        created_at: iso_ms(record.get("timestamp")),
    })
}

fn codex_message(record: &Value) -> Option<NativeMessage> {
    if record.get("type").and_then(Value::as_str)? != "response_item" {
        return None;
    }
    let payload = record.get("payload")?;
    if payload.get("type").and_then(Value::as_str)? != "message" {
        return None;
    }
    let role = match payload.get("role").and_then(Value::as_str)? {
        "user" => "user",
        "assistant" => "assistant",
        _ => return None,
    };
    let text = without_injected_blocks(content_text(payload.get("content")?));
    (!text.is_empty()).then(|| NativeMessage {
        role,
        text,
        created_at: iso_ms(record.get("timestamp")),
    })
}

fn iso_ms(timestamp: Option<&Value>) -> i64 {
    timestamp
        .and_then(Value::as_str)
        .and_then(parse_iso_ms)
        .unwrap_or_else(crate::store::now_ms)
}

pub(crate) fn parse_iso_ms(stamp: &str) -> Option<i64> {
    let (date, rest) = stamp.split_once('T')?;
    let mut date = date.split('-');
    let (year, month, day) = (
        date.next()?.parse::<i64>().ok()?,
        date.next()?.parse::<i64>().ok()?,
        date.next()?.parse::<i64>().ok()?,
    );
    let time = rest.strip_suffix('Z').unwrap_or(rest);
    let (time, millis) = match time.split_once('.') {
        Some((time, fraction)) => {
            let digits: String = fraction.chars().take(3).collect();
            if !fraction.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            (time, format!("{digits:0<3}").parse::<i64>().ok()?)
        }
        None => (time, 0),
    };
    if !time.chars().all(|c| c.is_ascii_digit() || c == ':') {
        return None;
    }
    let mut time = time.split(':');
    let (hour, minute, second) = (
        time.next()?.parse::<i64>().ok()?,
        time.next()?.parse::<i64>().ok()?,
        time.next()?.parse::<i64>().ok()?,
    );
    let days = days_from_civil(year, month, day);
    Some(((days * 24 + hour) * 60 + minute) * 60_000 + second * 1000 + millis)
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let day_of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn content_text(content: &Value) -> String {
    if let Some(text) = content.as_str() {
        return text.to_string();
    }
    content
        .as_array()
        .map(|parts| {
            parts
                .iter()
                .filter_map(|part| part.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n\n")
        })
        .unwrap_or_default()
}

fn claude_sources() -> Vec<(i64, ChatSource)> {
    let projects = native_store::claude_home(NativeStore::Legacy).join("projects");
    let Ok(entries) = std::fs::read_dir(&projects) else {
        return Vec::new();
    };
    let mut sources = Vec::new();
    for project in entries.flatten() {
        let Ok(transcripts) = std::fs::read_dir(project.path()) else {
            continue;
        };
        for entry in transcripts.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            let Some(native_id) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let Ok(meta) = entry.metadata() else { continue };
            sources.push((
                modified_ms(&meta),
                ChatSource::Claude {
                    native_id: native_id.to_string(),
                    path,
                },
            ));
        }
    }
    sources
}

fn codex_sources() -> Vec<(i64, ChatSource)> {
    let db = native_store::codex_home(NativeStore::Legacy).join("state_5.sqlite");
    codex_threads(&db)
        .unwrap_or_default()
        .into_iter()
        .filter(|chat| !chat.cwd.as_deref().is_some_and(is_temporary))
        .map(|chat| (chat.updated_at, ChatSource::Codex(chat)))
        .collect()
}

/// Codex's thread index, read without disturbing it. `mode=ro` sees the WAL —
/// where the newest threads live until codex checkpoints — so `immutable=1`,
/// which ignores the WAL entirely, is only the fallback.
fn codex_threads(db: &Path) -> Result<Vec<NativeChat>> {
    if !db.exists() {
        return Ok(Vec::new());
    }
    let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_URI;
    let conn =
        rusqlite::Connection::open_with_flags(format!("file:{}?mode=ro", db.display()), flags)
            .or_else(|_| {
                rusqlite::Connection::open_with_flags(
                    format!("file:{}?immutable=1", db.display()),
                    flags,
                )
            })?;
    let mut stmt = conn.prepare(&format!(
        "SELECT id, title, cwd, updated_at FROM threads
         WHERE archived = 0 AND COALESCE(thread_source, '') != 'subagent'
         ORDER BY updated_at DESC LIMIT {LISTING_LIMIT}"
    ))?;
    let rows = stmt.query_map([], |row| {
        Ok(NativeChat {
            harness: "codex",
            native_id: row.get(0)?,
            title: row.get(1)?,
            cwd: row.get(2)?,
            updated_at: row.get::<_, i64>(3)? * 1000,
        })
    })?;
    Ok(rows.flatten().collect())
}

fn modified_ms(meta: &std::fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|since| since.as_millis() as i64)
        .unwrap_or_default()
}

fn probe_tail(path: &Path, pick: impl Fn(&Value) -> Option<String>) -> Option<String> {
    read_window(path, true).and_then(|text| pick_lines(&text, true, pick))
}

fn pick_lines(
    text: &str,
    newest_first: bool,
    pick: impl Fn(&Value) -> Option<String>,
) -> Option<String> {
    let parse = |line: &str| {
        serde_json::from_str::<Value>(line)
            .ok()
            .as_ref()
            .and_then(&pick)
    };
    if newest_first {
        text.lines().rev().find_map(parse)
    } else {
        text.lines().find_map(parse)
    }
}

fn read_window(path: &Path, tail: bool) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    if tail && len > PROBE_BYTES {
        file.seek(SeekFrom::End(-(PROBE_BYTES as i64))).ok()?;
    }
    let mut buffer = Vec::with_capacity(PROBE_BYTES.min(len) as usize);
    file.take(PROBE_BYTES).read_to_end(&mut buffer).ok()?;
    Some(String::from_utf8_lossy(&buffer).into_owned())
}

const IMPORTED_TOOL: &str = "imported";

fn imported_rows(
    session_id: &str,
    native_id: &str,
    messages: Vec<crate::local::native_chats::NativeMessage>,
) -> Result<Vec<StoredChatMessage>> {
    let mut rows: Vec<StoredChatMessage> = Vec::with_capacity(messages.len() + 1);
    let mut parent_id = None;
    for message in messages {
        let id = format!("msg_{}", uuid::Uuid::new_v4());
        rows.push(StoredChatMessage {
            session_id: session_id.to_string(),
            role: message.role.to_string(),
            parts_json: serde_json::to_string(&[WirePart::text(
                format!("{id}-text"),
                message.text,
            )])?,
            created_at: message.created_at,
            completed_at: Some(message.created_at),
            parent_id: parent_id.replace(id.clone()),
            base_native_session_id: Some(native_id.to_string()),
            result_native_session_id: None,
            result_native_message_id: None,
            native_harness: None,
            id,
        });
    }
    rows.push(StoredChatMessage {
        id: format!("msg_{}", uuid::Uuid::new_v4()),
        session_id: session_id.to_string(),
        role: "assistant".into(),
        parts_json: serde_json::to_string(&[WirePart::tool(
            IMPORTED_TOOL,
            IMPORTED_TOOL,
            "completed",
            None,
        )])?,
        created_at: now_ms(),
        completed_at: Some(now_ms()),
        parent_id,
        base_native_session_id: Some(native_id.to_string()),
        result_native_session_id: Some(native_id.to_string()),
        result_native_message_id: None,
        native_harness: None,
    });
    Ok(rows)
}

pub fn import_native_chat(
    store: &Store,
    project_id: &str,
    harness: &str,
    native_id: &str,
    title: Option<String>,
    model: Option<String>,
) -> Result<StoredChatSession> {
    if let Some(existing) = store.chat_session_for_native_id(native_id)? {
        return Ok(existing);
    }
    let project = store
        .get_local_project(project_id)?
        .ok_or_else(|| anyhow!("project is gone"))?;
    let messages = crate::local::native_chats::transcript(harness, native_id)?;
    let title = title
        .map(|title| title.trim().to_string())
        .filter(|title| !title.is_empty());
    let session = StoredChatSession {
        profile_id: None,
        id: format!("chat_{}", uuid::Uuid::new_v4()),
        project_id: project.id.clone(),
        harness: harness.to_string(),
        native_session_id: Some(native_id.to_string()),
        native_fork_at: None,
        title_source: title.is_some().then(|| "user".to_string()),
        title,
        model,
        service_tier: None,
        permission_mode: None,
        plan_mode: false,
        plan_reset_pending: false,
        reasoning_level: None,
        archived: false,
        context_usage_json: None,
        bootstrap_context: None,
        goal: None,
        active_leaf_id: None,
        side_parent_session_id: None,
        side_parent_leaf_id: None,
        created_at: now_ms(),
        updated_at: now_ms(),
    };
    let rows = imported_rows(&session.id, native_id, messages)?;
    let leaf = rows
        .last()
        .map(|row| row.id.clone())
        .ok_or_else(|| anyhow!("that chat has nothing to adopt"))?;

    // One immediate transaction: a half-written import owns the native id,
    // which would hide the chat from the picker with no way to adopt it again,
    // and the ownership check above has to hold until the row is in.
    let tx = store.begin_immediate()?;
    if let Some(existing) = store.chat_session_for_native_id(native_id)? {
        return Ok(existing);
    }
    store.create_chat_session(&session)?;
    for row in &rows {
        store.upsert_chat_message(row)?;
    }
    store.set_chat_session_active_leaf(&session.id, Some(&leaf))?;
    tx.commit()?;
    store
        .get_chat_session(&session.id)?
        .ok_or_else(|| anyhow!("chat session is gone"))
}
