use std::collections::HashSet;

use serde_json::Value;

pub use crate::contract::native_chats::{NativeChat, NativeMessage};
use crate::contract::native_chats::{NativeChats, NativeSource};
pub use crate::shared::native_chats::LISTING_LIMIT;
use system::error::{anyhow, Result};
pub use system::parse_iso_ms;

const BACKFILL_MESSAGES: usize = 500;

fn chats(harness: &str) -> Option<&'static dyn NativeChats> {
    crate::registry::lookup(harness).and_then(|agent| agent.native_chats())
}

pub fn is_importable(harness: &str) -> bool {
    chats(harness).is_some()
}

pub fn list(owned: &HashSet<String>, limit: usize) -> Vec<NativeChat> {
    let mut found: Vec<NativeSource> = crate::registry::builtin_harnesses()
        .into_iter()
        .filter_map(crate::contract::Account::native_chats)
        .flat_map(NativeChats::sources)
        .filter(|source| !owned.contains(&source.native_id))
        .collect();
    found.sort_by_key(|source| std::cmp::Reverse(source.updated_at));
    found.truncate(limit * 2);
    let mut chats: Vec<NativeChat> = found
        .into_iter()
        .filter_map(|source| (source.describe)())
        .collect();
    chats.truncate(limit);
    chats
}

pub fn selection_model(
    catalog: &Value,
    harness: &str,
    profile: Option<&str>,
    native_id: &str,
) -> Result<Option<String>> {
    match chats(harness) {
        Some(chats) => chats.model(catalog, profile, native_id),
        None => Ok(None),
    }
}

pub fn transcript(harness: &str, native_id: &str) -> Result<Vec<NativeMessage>> {
    let chats = chats(harness);
    let path = match chats {
        Some(chats) => chats.session(native_id)?,
        None => None,
    };
    let path = path.ok_or_else(|| anyhow!("that chat is no longer on disk"))?;
    let file = std::io::BufReader::new(std::fs::File::open(&path)?);
    let mut spoken = std::collections::VecDeque::new();
    for line in std::io::BufRead::lines(file) {
        let Ok(line) = line else { continue };
        let Ok(record) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if let Some(message) = chats.and_then(|chats| chats.message(&record)) {
            if spoken.len() == BACKFILL_MESSAGES {
                spoken.pop_front();
            }
            spoken.push_back(message);
        }
    }
    Ok(spoken.into())
}
