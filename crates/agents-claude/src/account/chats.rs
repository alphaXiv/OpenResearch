use std::path::{Path, PathBuf};

use serde_json::Value;

use agents_contract::native_chats::{NativeChat, NativeChats, NativeMessage, NativeSource};
use agents_shared::native_chats::{
    content_text, is_temporary, iso_ms, modified_ms, pick_lines, probe_tail, read_window,
    without_injected_blocks,
};
use agents_shared::native_store::NativeStore;
use system::error::Result;

const PROMPT_TITLE_CHARS: usize = 80;

pub struct Chats;

impl NativeChats for Chats {
    fn sources(&self) -> Vec<NativeSource> {
        sources()
    }

    fn session(&self, native_id: &str) -> Result<Option<PathBuf>> {
        Ok(super::super::process::home::claude_session(native_id)?.map(|s| s.path))
    }

    fn message(&self, record: &Value) -> Option<NativeMessage> {
        claude_message(record)
    }

    fn model(
        &self,
        catalog: &Value,
        profile: Option<&str>,
        _native_id: &str,
    ) -> Result<Option<String>> {
        Ok(agents_shared::models::selection::catalog_default(
            catalog,
            &agents_contract::Harness::ClaudeCode,
            profile,
        ))
    }
}

fn describe(native_id: String, path: &Path, updated_at: i64) -> Option<NativeChat> {
    let head = read_window(path, false)?;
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
        harness: agents_contract::Harness::ClaudeCode,
        native_id,
        title: probe_tail(path, claude_title)
            .or_else(|| pick_lines(&head, true, claude_title))
            .or_else(|| pick_lines(&head, false, first_prompt)),
        cwd,
        updated_at,
    })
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

fn sources() -> Vec<NativeSource> {
    let projects = crate::process::native::claude_home(NativeStore::Legacy).join("projects");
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
            let (native_id, updated_at) = (native_id.to_string(), modified_ms(&meta));
            sources.push(NativeSource {
                updated_at,
                native_id: native_id.clone(),
                describe: Box::new(move || describe(native_id, &path, updated_at)),
            });
        }
    }
    sources
}
