use std::path::{Path, PathBuf};

use serde_json::Value;

use agents_contract::native_chats::{NativeChat, NativeChats, NativeMessage, NativeSource};
use agents_shared::native_chats::{
    content_text, is_temporary, iso_ms, without_injected_blocks, LISTING_LIMIT,
};
use agents_shared::native_store::NativeStore;
use system::error::{Context, Result};

pub struct Chats;

impl NativeChats for Chats {
    fn sources(&self) -> Vec<NativeSource> {
        sources()
    }

    fn session(&self, native_id: &str) -> Result<Option<PathBuf>> {
        Ok(super::super::process::home::codex_session(native_id)?.map(|s| s.path))
    }

    fn message(&self, record: &Value) -> Option<NativeMessage> {
        codex_message(record)
    }

    fn model(
        &self,
        catalog: &Value,
        profile: Option<&str>,
        native_id: &str,
    ) -> Result<Option<String>> {
        let Some(location) = super::super::process::home::codex_session(native_id)? else {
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
            if let Some(model) = record["payload"]["model"].as_str().filter(|model| {
                agents_shared::models::selection::concrete_model(model) && *model != "<synthetic>"
            }) {
                native = Some(model.to_owned());
            }
        }
        let Some(native) = native else {
            return Ok(None);
        };
        let models = agents_shared::models::selection::catalog_entry(
            catalog,
            &agents_contract::Harness::Codex,
            profile,
        )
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

fn sources() -> Vec<NativeSource> {
    let db = crate::process::native::codex_home(NativeStore::Legacy).join("state_5.sqlite");
    codex_threads(&db)
        .unwrap_or_default()
        .into_iter()
        .filter(|chat| !chat.cwd.as_deref().is_some_and(is_temporary))
        .map(|chat| NativeSource {
            updated_at: chat.updated_at,
            native_id: chat.native_id.clone(),
            describe: Box::new(move || Some(chat)),
        })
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
            harness: agents_contract::Harness::Codex,
            native_id: row.get(0)?,
            title: row.get(1)?,
            cwd: row.get(2)?,
            updated_at: row.get::<_, i64>(3)? * 1000,
        })
    })?;
    Ok(rows.flatten().collect())
}
