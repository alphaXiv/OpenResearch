use std::ffi::OsString;
use std::path::{Path, PathBuf};

use super::super::spec::{codex_home, SPEC};
use crate::accounts::profiles::{link_trees, private_file, secure_home};
use crate::native_store::{
    add_session_file, child_paths, file_name, prepare_links, same_home, session_location,
    tree_files, NativeSessionLocation, NativeStore, SessionFiles,
};
use system::error::Result;

pub(crate) fn profile_home(id: &str) -> Result<PathBuf> {
    crate::accounts::profiles::home(id, &SPEC)
}

pub(crate) fn prepare_profile(id: &str) -> Result<PathBuf> {
    let root = profile_home(id)?;
    prepare_profile_home(&root)?;
    Ok(root)
}

pub(crate) fn profile_login_env(id: &str) -> Result<Vec<(&'static str, OsString)>> {
    Ok(vec![("CODEX_HOME", prepare_profile(id)?.into_os_string())])
}

pub(crate) fn prepare_profile_home(root: &Path) -> Result<()> {
    secure_home(root)?;
    private_file(&root.join("auth.json"))?;
    prepare_codex_links(root, &codex_home(NativeStore::Legacy), false)?;
    link_trees(
        root,
        &codex_home(NativeStore::Isolated),
        &["sessions", "archived_sessions"],
    )
}

pub fn codex_sqlite_override(store: NativeStore, home: &Path, profile: bool) -> Option<String> {
    let home = if profile {
        codex_home(NativeStore::Isolated)
    } else {
        home.to_path_buf()
    };
    (store == NativeStore::Isolated || profile)
        .then(|| format!("sqlite_home={}", toml_string(&home)))
}

pub fn codex_session(native_id: &str) -> Result<Option<NativeSessionLocation>> {
    session_location(codex_home, &["sessions", "archived_sessions"], native_id)
}

pub fn toml_string(path: &Path) -> String {
    serde_json::to_string(&path.to_string_lossy())
        .unwrap_or_else(|_| "\"\"".to_string())
        .replace('\u{7f}', "\\u007F")
}

/// A Codex home for one-shots, `name` among them: `home`'s configuration and sign-in, without its
/// instructions, skills, hooks or sessions. Windows keeps `home` itself: its links fall back to hard
/// links or copies, and a copied sign-in would miss the token a one-shot refreshes.
pub fn prepare_codex_one_shot(home: &Path, name: &str) -> Result<PathBuf> {
    if cfg!(windows) {
        return Ok(home.to_path_buf());
    }
    let root = system::data_dir::data_dir()
        .join("agents/one-shot")
        .join(name);
    let sources = ["config.toml", "auth.json"].map(|file| home.join(file));
    prepare_links(&root, home, &sources)?;
    Ok(root)
}

pub fn prepare_codex(store: NativeStore) -> Result<PathBuf> {
    let root = codex_home(store);
    let legacy = codex_home(NativeStore::Legacy);
    if store == NativeStore::Legacy || same_home(&root, &legacy) {
        std::fs::create_dir_all(&root)?;
        return Ok(root);
    }
    prepare_codex_links(&root, &legacy, true)?;
    Ok(system::paths::canonicalize(&root).unwrap_or(root))
}

pub fn prepare_codex_links(root: &Path, legacy: &Path, share_auth: bool) -> Result<()> {
    std::fs::create_dir_all(root)?;
    let isolated = system::paths::canonicalize(root)?;
    let mut sources = child_paths(legacy)?;
    sources.extend(child_paths(root)?.into_iter().filter_map(|path| {
        (path.extension()? == "orx-managed-link").then_some(legacy.join(path.file_stem()?))
    }));
    sources.retain(|path| {
        let name = path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .to_ascii_lowercase();

        let private = matches!(
            name.as_str(),
            "sessions"
                | "archived_sessions"
                | "log"
                | "logs"
                | "memories"
                | "memories_v2"
                | "shell_snapshots"
                | "thread-writer-locks"
                | "generated_images"
                | "process_manager"
                | "ipc"
                | "worktrees"
                | "automations"
                | "cache"
                | "tmp"
                | ".tmp"
                | "models_cache.json"
                | "version.json"
        ) || name.contains(".sqlite")
            || name.starts_with("history.jsonl")
            || name.starts_with("session_index.jsonl")
            || name.starts_with("db-backup-")
            || name.starts_with(".sandbox")
            || name
                .trim_start_matches('.')
                .starts_with("codex-global-state")
            || name.starts_with(".openresearch-")
            || name.contains(".orx-");
        let special = std::fs::symlink_metadata(path).is_ok_and(|metadata| {
            !metadata.is_file() && !metadata.is_dir() && !metadata.file_type().is_symlink()
        });

        (share_auth || name != "auth.json")
            && !private
            && !special
            && !system::paths::canonicalize(path).is_ok_and(|source| isolated.starts_with(source))
    });
    sources.sort_unstable();
    sources.dedup();
    prepare_links(root, legacy, &sources)
}

pub(crate) fn isolated_session_files(agents: &Path) -> Result<SessionFiles> {
    let mut sessions = SessionFiles::new();
    let codex = agents.join("codex");
    if same_home(&codex, &codex_home(NativeStore::Legacy)) {
        return Ok(sessions);
    }
    for tree in ["sessions", "archived_sessions"] {
        for path in tree_files(&codex.join(tree))? {
            let stem =
                file_name(&path).and_then(|name| name.strip_suffix(".jsonl").map(str::to_string));
            add_session_file(
                &mut sessions,
                stem.as_deref()
                    .and_then(|stem| stem.get(stem.len().saturating_sub(36)..)),
                path,
            );
        }
    }
    Ok(sessions)
}

pub(crate) fn codex_spawned_threads(
    codex: &Path,
    parents: &std::collections::HashSet<String>,
) -> Result<std::collections::HashSet<String>> {
    let database = codex.join("state_5.sqlite");
    if !database.exists() {
        return Ok(parents.clone());
    }
    let connection = rusqlite::Connection::open_with_flags(
        database,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    let mut query = connection.prepare(
        "WITH RECURSIVE spawned(id) AS (
            SELECT value FROM json_each(?1)
            UNION SELECT child_thread_id FROM thread_spawn_edges JOIN spawned ON parent_thread_id = spawned.id
         ) SELECT id FROM spawned",
    )?;
    let spawned = query
        .query_map([serde_json::to_string(parents)?], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(spawned)
}
