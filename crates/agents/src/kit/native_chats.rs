use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde_json::Value;

use system::error::Result;
use system::parse_iso_ms;

const PROBE_BYTES: u64 = 16 * 1024;

pub const LISTING_LIMIT: usize = 200;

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

pub struct NativeSource {
    pub updated_at: i64,
    pub native_id: String,
    pub describe: Box<dyn FnOnce() -> Option<NativeChat>>,
}

pub trait NativeChats: Sync {
    fn sources(&self) -> Vec<NativeSource>;

    fn session(&self, native_id: &str) -> Result<Option<PathBuf>>;

    fn message(&self, record: &Value) -> Option<NativeMessage>;

    fn model(
        &self,
        catalog: &Value,
        profile: Option<&str>,
        native_id: &str,
    ) -> Result<Option<String>>;
}

/// orx spawns throwaway children (its auto-titler) in a temp directory; their
/// transcripts are not chats the user had. Compared canonically because macOS
/// records the cwd as `/private/var/...` while `temp_dir()` reports `/var/...`.
pub fn is_temporary(cwd: &str) -> bool {
    let temp = std::env::temp_dir();
    let canonical = std::fs::canonicalize(&temp).unwrap_or_else(|_| temp.clone());
    let path = Path::new(cwd);
    path.starts_with(&temp) || path.starts_with(&canonical)
}

const INJECTED_BLOCKS: [&str; 4] = [
    "system-reminder",
    "local-command-caveat",
    "command-message",
    "task-notification",
];

pub fn without_injected_blocks(text: String) -> String {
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

pub fn iso_ms(timestamp: Option<&Value>) -> i64 {
    timestamp
        .and_then(Value::as_str)
        .and_then(parse_iso_ms)
        .unwrap_or_else(system::now_ms)
}

pub fn content_text(content: &Value) -> String {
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

pub fn modified_ms(meta: &std::fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|since| since.as_millis() as i64)
        .unwrap_or_default()
}

pub fn probe_tail(path: &Path, pick: impl Fn(&Value) -> Option<String>) -> Option<String> {
    read_window(path, true).and_then(|text| pick_lines(&text, true, pick))
}

pub fn pick_lines(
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

pub fn read_window(path: &Path, tail: bool) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    if tail && len > PROBE_BYTES {
        file.seek(SeekFrom::End(-(PROBE_BYTES as i64))).ok()?;
    }
    let mut buffer = Vec::with_capacity(PROBE_BYTES.min(len) as usize);
    file.take(PROBE_BYTES).read_to_end(&mut buffer).ok()?;
    Some(String::from_utf8_lossy(&buffer).into_owned())
}
