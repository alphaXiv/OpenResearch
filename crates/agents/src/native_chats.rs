use std::collections::HashSet;

use serde_json::Value;

pub use crate::contract::native_chats::{NativeChat, NativeMessage};
use crate::contract::native_chats::{NativeChats, NativeSource};
pub use crate::shared::native_chats::LISTING_LIMIT;
use std::path::{Path, PathBuf};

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

pub use crate::opencode::{
    delete_opencode_sessions as delete_shared_sessions, opencode_has_session as has_session,
    opencode_relocation as plan_relocation, OpenCodeRelocation as SessionRelocation,
};

pub const RELOCATED_HARNESS: &str = "opencode";

pub const SHARED_DATABASE_HARNESSES: &[&str] = &["opencode"];

pub fn session_database(data: &Path) -> PathBuf {
    data.join("agents/opencode/opencode.db")
}

pub fn legacy_session_database() -> PathBuf {
    crate::opencode::opencode_db(crate::native_store::NativeStore::Legacy)
}

pub fn provide_chat_sessions(source: impl Fn(&str) -> Result<Vec<String>> + Send + Sync + 'static) {
    crate::opencode::provide_chat_sessions(move || source(RELOCATED_HARNESS));
}

pub fn relocate_sessions(from: &Path, to: &Path) {
    use crate::native_store::NativeStore;
    use crate::opencode::{opencode_db, opencode_relocation};
    for database in [
        opencode_db(NativeStore::Isolated),
        opencode_db(NativeStore::Legacy),
    ] {
        let relocated = opencode_relocation(&database, |path| {
            path.strip_prefix(from)
                .map(|rest| to.join(rest))
                .unwrap_or_else(|_| path.to_path_buf())
        })
        .and_then(|changes| changes.map_or(Ok(()), crate::opencode::OpenCodeRelocation::apply));
        if let Err(error) = relocated {
            eprintln!(
                "orx: {} still names {} for this chat: {error}",
                database.display(),
                from.display()
            );
        }
    }
}
