use std::ffi::OsString;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::error::{anyhow, Context, Result};

#[path = "opencode_db.rs"]
pub mod opencode_database;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NativeStore {
    Isolated,
    Legacy,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeSessionLocation {
    pub store: NativeStore,
    pub path: PathBuf,
}

static LINK_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn user_env(key: &str) -> Option<OsString> {
    crate::local::shell_env::var(key)
        .or_else(|| crate::config::synced_env_var(key).map(|value| value.trim().into()))
}

fn user_env_path(key: &str) -> Option<PathBuf> {
    user_env(key)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn home_dir() -> PathBuf {
    crate::config::home_dir().unwrap_or_else(|| PathBuf::from("."))
}

pub fn opencode_db(store: NativeStore) -> PathBuf {
    match store {
        NativeStore::Isolated => crate::store::data_dir().join("agents/opencode/opencode.db"),
        NativeStore::Legacy => {
            let data = user_env_path("XDG_DATA_HOME")
                .unwrap_or_else(|| home_dir().join(".local/share"))
                .join("opencode");
            crate::config::test_contained(
                data.join(
                    user_env_path("OPENCODE_DB").unwrap_or_else(|| PathBuf::from("opencode.db")),
                ),
            )
        }
    }
}

pub fn claude_home(store: NativeStore) -> PathBuf {
    match store {
        NativeStore::Isolated => crate::store::data_dir().join("agents/claude"),
        NativeStore::Legacy => crate::config::test_contained(
            user_env_path("CLAUDE_CONFIG_DIR").unwrap_or_else(|| home_dir().join(".claude")),
        ),
    }
}

pub fn claude_secure_storage_config_dir() -> OsString {
    let namespace =
        user_env("CLAUDE_SECURESTORAGE_CONFIG_DIR").or_else(|| user_env("CLAUDE_CONFIG_DIR"));
    // Empty intentionally selects Claude's unsuffixed default Keychain namespace.
    namespace.unwrap_or_default()
}

pub fn codex_home(store: NativeStore) -> PathBuf {
    match store {
        NativeStore::Isolated => crate::store::data_dir().join("agents/codex"),
        NativeStore::Legacy => crate::config::test_contained(
            user_env_path("CODEX_HOME").unwrap_or_else(|| home_dir().join(".codex")),
        ),
    }
}

pub fn cursor_home(store: NativeStore) -> PathBuf {
    match store {
        NativeStore::Isolated => crate::store::data_dir().join("agents/cursor"),
        NativeStore::Legacy => crate::config::test_contained(
            user_env_path("CURSOR_CONFIG_DIR")
                .or_else(|| user_env_path("XDG_CONFIG_HOME").map(|root| root.join("cursor")))
                .unwrap_or_else(|| home_dir().join(".cursor")),
        ),
    }
}

pub fn cursor_skills_dir() -> PathBuf {
    crate::config::test_contained(cursor_skills_dir_in(
        &home_dir(),
        user_env_path("CURSOR_CONFIG_DIR"),
    ))
}

fn cursor_skills_dir_in(home: &Path, config: Option<PathBuf>) -> PathBuf {
    config
        .unwrap_or_else(|| home.join(".cursor"))
        .join("skills")
}

pub fn opencode_session(native_id: &str) -> Result<Option<NativeSessionLocation>> {
    let isolated = opencode_db(NativeStore::Isolated);
    let legacy = opencode_db(NativeStore::Legacy);
    for (store, db) in [
        (NativeStore::Isolated, isolated.clone()),
        (NativeStore::Legacy, legacy),
    ] {
        if store == NativeStore::Legacy && db == isolated {
            continue;
        }
        let found = opencode_has_session(&db, native_id)?;
        if found {
            return Ok(Some(NativeSessionLocation { store, path: db }));
        }
    }
    Ok(None)
}

pub(crate) struct OpenCodeRelocation {
    database: PathBuf,
    sessions: Vec<(String, String)>,
    v2_sessions: Vec<(String, String)>,
    projects: Vec<(String, String)>,
}

impl OpenCodeRelocation {
    pub(crate) fn apply(self) -> Result<()> {
        let mut connection = rusqlite::Connection::open_with_flags(
            &self.database,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
        )?;
        connection.busy_timeout(std::time::Duration::from_secs(5))?;
        let transaction = connection.transaction()?;
        for (table, column, paths) in [
            ("session", "directory", self.sessions),
            ("session_v2", "directory", self.v2_sessions),
            ("project", "worktree", self.projects),
        ] {
            for (old, new) in paths {
                transaction.execute(
                    &format!("UPDATE {table} SET {column} = ?2 WHERE {column} = ?1"),
                    rusqlite::params![old, new],
                )?;
            }
        }
        transaction.commit()?;
        Ok(())
    }
}

pub(crate) fn opencode_relocation(
    database: &Path,
    relocate: impl Fn(&Path) -> PathBuf,
) -> Result<Option<OpenCodeRelocation>> {
    if !database.is_file() {
        return Ok(None);
    }
    let connection = rusqlite::Connection::open_with_flags(
        database,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    let mut changes = OpenCodeRelocation {
        database: database.to_path_buf(),
        sessions: Vec::new(),
        v2_sessions: Vec::new(),
        projects: Vec::new(),
    };
    for (table, column, paths) in [
        ("session", "directory", &mut changes.sessions),
        ("session_v2", "directory", &mut changes.v2_sessions),
        ("project", "worktree", &mut changes.projects),
    ] {
        let exists: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2)",
            rusqlite::params![table, column],
            |row| row.get(0),
        )?;
        if !exists {
            continue;
        }
        let mut query = connection.prepare(&format!("SELECT DISTINCT {column} FROM {table}"))?;
        for path in query.query_map([], |row| row.get::<_, String>(0))? {
            let old = path?;
            let new = relocate(Path::new(&old));
            if new != Path::new(&old) {
                paths.push((old, new.to_string_lossy().into_owned()));
            }
        }
    }
    Ok((!changes.sessions.is_empty()
        || !changes.v2_sessions.is_empty()
        || !changes.projects.is_empty())
    .then_some(changes))
}

pub(crate) fn opencode_has_session(db: &Path, native_id: &str) -> Result<bool> {
    opencode_database::has_session(db, native_id)
}

pub fn delete_opencode_sessions(
    ids: &std::collections::BTreeSet<String>,
    retained: &std::collections::BTreeSet<String>,
) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let isolated = opencode_db(NativeStore::Isolated);
    let legacy = opencode_db(NativeStore::Legacy);
    opencode_database::delete_sessions(&[isolated, legacy], ids, retained)
}

pub fn delete_isolated_sessions(
    ids: &std::collections::BTreeSet<String>,
    surviving: &std::collections::HashSet<String>,
) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    remove_isolated_sessions(&crate::store::data_dir().join("agents"), ids, surviving)
}

fn remove_isolated_sessions(
    agents: &Path,
    ids: &std::collections::BTreeSet<String>,
    surviving: &std::collections::HashSet<String>,
) -> Result<()> {
    let mut deleting = ids
        .iter()
        .filter(|id| !surviving.contains(*id))
        .cloned()
        .collect::<std::collections::HashSet<_>>();
    let codex = agents.join("codex");
    if let (Ok(spawned), Ok(kept)) = (
        codex_spawned_threads(&codex, &deleting),
        codex_spawned_threads(&codex, surviving),
    ) {
        deleting = spawned
            .into_iter()
            .filter(|id| !kept.contains(id))
            .collect();
    }
    let files = isolated_session_files(agents)?;
    for id in &deleting {
        for path in files.get(id).into_iter().flatten() {
            remove_session_path(path)?;
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum IsolatedHome {
    Claude,
    Codex,
    Cursor,
}

const ISOLATED_HOMES: [IsolatedHome; 3] = [
    IsolatedHome::Claude,
    IsolatedHome::Codex,
    IsolatedHome::Cursor,
];

#[derive(Clone, Copy)]
enum SweepTarget {
    Home(IsolatedHome),
    OpenCode,
}

const SWEEP_ORDER: [SweepTarget; 4] = [
    SweepTarget::Home(IsolatedHome::Claude),
    SweepTarget::Home(IsolatedHome::Codex),
    SweepTarget::Home(IsolatedHome::Cursor),
    SweepTarget::OpenCode,
];

static NEXT_SWEEP_TARGET: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub(crate) fn sweep_isolated_sessions(
    agents: &Path,
    mut referenced: std::collections::HashSet<String>,
    settle: std::time::Duration,
    budget: std::time::Duration,
) -> Result<bool> {
    let deadline = std::time::Instant::now() + budget;
    let codex_readable = match codex_spawned_threads(&agents.join("codex"), &referenced) {
        Ok(spawned) => {
            referenced.extend(spawned);
            true
        }
        Err(_) => false,
    };
    let first = NEXT_SWEEP_TARGET.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut failure = None;
    for step in 0..SWEEP_ORDER.len() {
        if std::time::Instant::now() >= deadline {
            return Ok(true);
        }
        let swept = match SWEEP_ORDER[(first + step) % SWEEP_ORDER.len()] {
            SweepTarget::Home(IsolatedHome::Codex) if !codex_readable => Ok(false),
            SweepTarget::Home(home) => {
                sweep_isolated_home(agents, home, &referenced, settle, deadline)
            }
            SweepTarget::OpenCode => sweep_opencode(agents, &referenced, settle).map(|()| false),
        };
        match swept {
            Ok(true) => return Ok(true),
            Ok(false) => {}
            Err(error) => {
                failure.get_or_insert(error);
            }
        }
    }
    failure.map_or(Ok(false), Err)
}

fn sweep_isolated_home(
    agents: &Path,
    home: IsolatedHome,
    referenced: &std::collections::HashSet<String>,
    settle: std::time::Duration,
    deadline: std::time::Instant,
) -> Result<bool> {
    for (id, paths) in home_session_files(agents, home)? {
        if referenced.contains(&id)
            || !paths.iter().all(|path| {
                newest_modified(path).is_some_and(|at| at.elapsed().unwrap_or_default() >= settle)
            })
        {
            continue;
        }
        for path in &paths {
            let _ = remove_session_path(path);
        }
        if std::time::Instant::now() >= deadline {
            return Ok(true);
        }
    }
    Ok(false)
}

fn sweep_opencode(
    agents: &Path,
    referenced: &std::collections::HashSet<String>,
    settle: std::time::Duration,
) -> Result<()> {
    let database = agents.join("opencode/opencode.db");
    if same_home(&database, &opencode_db(NativeStore::Legacy)) {
        return Ok(());
    }
    let orphans = opencode_database::stale_root_sessions(&database, settle)?
        .into_iter()
        .filter(|id| !referenced.contains(id))
        .collect::<std::collections::BTreeSet<_>>();
    if !orphans.is_empty() {
        let retained = referenced.iter().cloned().collect();
        let purged = opencode_database::delete_sessions(
            std::slice::from_ref(&database),
            &orphans,
            &retained,
        );
        if let Err(error) = purged {
            if error
                .downcast_ref::<opencode_database::DatabaseBusy>()
                .is_none()
            {
                return Err(error);
            }
        }
    }
    opencode_database::compact(&database)
}

fn newest_modified(path: &Path) -> Option<std::time::SystemTime> {
    let metadata = std::fs::symlink_metadata(path).ok()?;
    let mut newest = metadata.modified().ok()?;
    if metadata.is_dir() {
        for child in child_paths(path).ok()? {
            newest = newest.max(newest_modified(&child)?);
        }
    }
    Some(newest)
}

fn same_home(isolated: &Path, legacy: &Path) -> bool {
    isolated == legacy
        || matches!(
            (crate::paths::canonicalize(isolated), crate::paths::canonicalize(legacy)),
            (Ok(isolated), Ok(legacy)) if isolated == legacy
        )
}

fn isolated_session_files(
    agents: &Path,
) -> Result<std::collections::BTreeMap<String, Vec<PathBuf>>> {
    let mut sessions = std::collections::BTreeMap::<String, Vec<PathBuf>>::new();
    for home in ISOLATED_HOMES {
        for (id, paths) in home_session_files(agents, home)? {
            sessions.entry(id).or_default().extend(paths);
        }
    }
    Ok(sessions)
}

fn home_session_files(
    agents: &Path,
    home: IsolatedHome,
) -> Result<std::collections::BTreeMap<String, Vec<PathBuf>>> {
    let mut sessions = std::collections::BTreeMap::<String, Vec<PathBuf>>::new();
    let mut add = |id: Option<&str>, path: PathBuf| {
        if let Some(id) = id.filter(|id| id.len() == 36 && uuid::Uuid::parse_str(id).is_ok()) {
            sessions.entry(id.to_string()).or_default().push(path);
        }
    };
    let name = |path: &Path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .map(str::to_string)
    };
    match home {
        IsolatedHome::Claude => {
            let claude = agents.join("claude");
            if same_home(&claude, &claude_home(NativeStore::Legacy)) {
                return Ok(sessions);
            }
            for project in child_dirs(&claude.join("projects"))? {
                for path in child_paths(&project)? {
                    let name = name(&path);
                    add(
                        name.as_deref()
                            .map(|name| name.strip_suffix(".jsonl").unwrap_or(name)),
                        path,
                    );
                }
            }
            for tree in ["session-env", "file-history"] {
                for path in child_paths(&claude.join(tree))? {
                    add(name(&path).as_deref(), path);
                }
            }
        }
        IsolatedHome::Codex => {
            let codex = agents.join("codex");
            if same_home(&codex, &codex_home(NativeStore::Legacy)) {
                return Ok(sessions);
            }
            for tree in ["sessions", "archived_sessions"] {
                for path in tree_files(&codex.join(tree))? {
                    let stem = name(&path)
                        .and_then(|name| name.strip_suffix(".jsonl").map(str::to_string));
                    add(
                        stem.as_deref()
                            .and_then(|stem| stem.get(stem.len().saturating_sub(36)..)),
                        path,
                    );
                }
            }
        }
        IsolatedHome::Cursor => {
            let cursor = agents.join("cursor");
            if same_home(&cursor, &cursor_home(NativeStore::Legacy)) {
                return Ok(sessions);
            }
            for workspace in child_dirs(&cursor.join("chats"))? {
                for path in child_paths(&workspace)? {
                    add(name(&path).as_deref(), path);
                }
            }
            for path in child_paths(&cursor.join("acp-sessions"))? {
                add(name(&path).as_deref(), path);
            }
        }
    }
    Ok(sessions)
}

fn codex_spawned_threads(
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

fn child_paths(root: &Path) -> Result<Vec<PathBuf>> {
    match std::fs::read_dir(root) {
        Ok(entries) => Ok(entries.flatten().map(|entry| entry.path()).collect()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error.into()),
    }
}

fn child_dirs(root: &Path) -> Result<Vec<PathBuf>> {
    Ok(child_paths(root)?
        .into_iter()
        .filter(|path| std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir()))
        .collect())
}

fn tree_files(root: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for path in child_paths(root)? {
        let Ok(metadata) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if metadata.is_dir() {
            files.extend(tree_files(&path)?);
        } else if metadata.is_file() {
            files.push(path);
        }
    }
    Ok(files)
}

fn remove_session_path(path: &Path) -> Result<()> {
    let result = match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(error) => Err(error),
    };
    match result {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(anyhow!(
            "Could not remove native chat history {}: {error}",
            path.display()
        )),
        _ => Ok(()),
    }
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

pub fn claude_session(native_id: &str) -> Result<Option<NativeSessionLocation>> {
    session_location(claude_home, &["projects"], native_id)
}

pub fn codex_session(native_id: &str) -> Result<Option<NativeSessionLocation>> {
    session_location(codex_home, &["sessions", "archived_sessions"], native_id)
}

pub fn cursor_session(native_id: &str) -> Result<Option<NativeSessionLocation>> {
    let isolated = cursor_home(NativeStore::Isolated);
    for (store, root) in [
        (NativeStore::Isolated, isolated.clone()),
        (NativeStore::Legacy, cursor_home(NativeStore::Legacy)),
    ] {
        if store == NativeStore::Legacy && root == isolated {
            continue;
        }
        let path = match cursor_session_path(&root, native_id) {
            Ok(path) => path,
            Err(_) if store == NativeStore::Legacy => continue,
            Err(error) => return Err(error),
        };
        if let Some(path) = path {
            return Ok(Some(NativeSessionLocation { store, path }));
        }
    }
    Ok(None)
}

fn cursor_session_path(root: &Path, native_id: &str) -> Result<Option<PathBuf>> {
    for tree in ["chats", "acp-sessions"] {
        if let Some(path) = named_dir_session(&root.join(tree), native_id, 3)? {
            return Ok(Some(path));
        }
    }
    Ok(None)
}

fn named_dir_session(root: &Path, native_id: &str, depth: usize) -> Result<Option<PathBuf>> {
    if depth == 0 {
        return Ok(None);
    }
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if !entry.file_type()?.is_dir() {
            continue;
        }
        if path.file_name().and_then(|name| name.to_str()) == Some(native_id) {
            return Ok(Some(path));
        }
        if let Some(path) = named_dir_session(&path, native_id, depth - 1)? {
            return Ok(Some(path));
        }
    }
    Ok(None)
}

fn session_location(
    home: impl Fn(NativeStore) -> PathBuf,
    trees: &[&str],
    native_id: &str,
) -> Result<Option<NativeSessionLocation>> {
    let isolated = home(NativeStore::Isolated);
    for (store, root) in [
        (NativeStore::Isolated, isolated.clone()),
        (NativeStore::Legacy, home(NativeStore::Legacy)),
    ] {
        if store == NativeStore::Legacy && root == isolated {
            continue;
        }
        for tree in trees {
            let path = tree_session_path(&root.join(tree), native_id).with_context(|| {
                format!(
                    "Could not read native sessions in {}",
                    root.join(tree).display()
                )
            })?;
            if let Some(path) = path {
                return Ok(Some(NativeSessionLocation { store, path }));
            }
        }
    }
    Ok(None)
}

fn tree_session_path(root: &Path, native_id: &str) -> Result<Option<PathBuf>> {
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            if let Some(path) = tree_session_path(&path, native_id)? {
                return Ok(Some(path));
            }
        } else if path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_suffix(".jsonl"))
            .is_some_and(|name| {
                name == native_id
                    || name
                        .strip_suffix(native_id)
                        .is_some_and(|prefix| prefix.ends_with('-'))
            })
        {
            return Ok(Some(path));
        }
    }
    Ok(None)
}

pub fn toml_string(path: &Path) -> String {
    serde_json::to_string(&path.to_string_lossy())
        .unwrap_or_else(|_| "\"\"".to_string())
        .replace('\u{7f}', "\\u007F")
}

pub fn prepare_opencode(store: NativeStore) -> Result<PathBuf> {
    let db = opencode_db(store);
    if let Some(parent) = db.parent() {
        std::fs::create_dir_all(parent)?;
    }
    Ok(db)
}

pub fn prepare_claude(store: NativeStore) -> Result<PathBuf> {
    let root = claude_home(store);
    let legacy = claude_home(NativeStore::Legacy);
    if store == NativeStore::Legacy || root == legacy {
        std::fs::create_dir_all(&root)?;
        return Ok(root);
    }
    prepare_claude_links(&root, &legacy, Some(&claude_config_file()))?;
    Ok(root)
}

pub(crate) fn claude_config_file() -> PathBuf {
    if user_env_path("CLAUDE_CONFIG_DIR").is_some() {
        claude_home(NativeStore::Legacy).join(".claude.json")
    } else {
        home_dir().join(".claude.json")
    }
}

/// A Claude Code home for one-shots, `name` among them: `home`'s settings and a private copy of
/// its account file, without its memory, skills or plugins. The sign-in is read where
/// `CLAUDE_SECURESTORAGE_CONFIG_DIR` points, never linked: a refreshed token must land in the
/// account's own home, and Windows' hard-link fallback would make that home's files look shared.
pub fn prepare_claude_one_shot(home: &Path, name: &str) -> Result<PathBuf> {
    let root = crate::store::data_dir().join("agents/one-shot").join(name);
    let sources = ["settings.json", "settings.local.json"].map(|file| home.join(file));
    prepare_links(&root, home, &sources)?;

    let (account, copy) = (home.join(".claude.json"), root.join(".claude.json"));
    match std::fs::read(&account) {
        Ok(bytes) if std::fs::read(&copy).ok().as_ref() != Some(&bytes) => {
            crate::local::git::atomic_write_with_mode(&copy, &bytes, Some(0o600))?;
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if copy.exists() {
                std::fs::remove_file(&copy)?;
            }
        }
        Err(error) => {
            return Err(anyhow!("could not read {}: {error}", account.display()));
        }
    }
    Ok(root)
}

/// A Codex home for one-shots, `name` among them: `home`'s configuration and sign-in, without its
/// instructions, skills, hooks or sessions. Windows keeps `home` itself: its links fall back to hard
/// links or copies, and a copied sign-in would miss the token a one-shot refreshes.
pub fn prepare_codex_one_shot(home: &Path, name: &str) -> Result<PathBuf> {
    if cfg!(windows) {
        return Ok(home.to_path_buf());
    }
    let root = crate::store::data_dir().join("agents/one-shot").join(name);
    let sources = ["config.toml", "auth.json"].map(|file| home.join(file));
    prepare_links(&root, home, &sources)?;
    Ok(root)
}

pub(crate) fn prepare_claude_links(
    root: &Path,
    legacy: &Path,
    config: Option<&Path>,
) -> Result<()> {
    let mut sources = [
        "settings.json",
        "settings.local.json",
        "CLAUDE.md",
        "plugins",
        "skills",
    ]
    .map(|name| legacy.join(name))
    .to_vec();
    if let Some(config) = config {
        sources.extend([config.to_path_buf(), legacy.join(".credentials.json")]);
    }
    prepare_links(root, legacy, &sources)
}

pub fn prepare_codex(store: NativeStore) -> Result<PathBuf> {
    let root = codex_home(store);
    let legacy = codex_home(NativeStore::Legacy);
    if store == NativeStore::Legacy || same_home(&root, &legacy) {
        std::fs::create_dir_all(&root)?;
        return Ok(root);
    }
    prepare_codex_links(&root, &legacy, true)?;
    Ok(crate::paths::canonicalize(&root).unwrap_or(root))
}

pub(crate) fn prepare_codex_links(root: &Path, legacy: &Path, share_auth: bool) -> Result<()> {
    std::fs::create_dir_all(root)?;
    let isolated = crate::paths::canonicalize(root)?;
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
            && !crate::paths::canonicalize(path).is_ok_and(|source| isolated.starts_with(source))
    });
    sources.sort_unstable();
    sources.dedup();
    prepare_links(root, legacy, &sources)
}

pub fn prepare_cursor(store: NativeStore) -> Result<PathBuf> {
    let root = cursor_home(store);
    let legacy = cursor_home(NativeStore::Legacy);
    if store == NativeStore::Legacy || root == legacy {
        std::fs::create_dir_all(&root)?;
        return Ok(root);
    }
    prepare_links(
        &root,
        &legacy,
        &[
            legacy.join("cli-config.json"),
            cursor_skills_dir(),
            legacy.join("skills-cursor"),
            legacy.join("plugins"),
        ],
    )?;
    Ok(root)
}

pub(crate) fn prepare_links(root: &Path, lock_root: &Path, sources: &[PathBuf]) -> Result<()> {
    let _guard = LINK_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    std::fs::create_dir_all(root)?;
    let mut process_lock = sources
        .iter()
        .any(|source| source.exists())
        .then(|| {
            std::fs::create_dir_all(lock_root)?;
            Ok::<_, std::io::Error>(fd_lock::RwLock::new(
                std::fs::OpenOptions::new()
                    .create(true)
                    .truncate(false)
                    .write(true)
                    .open(lock_root.join(".openresearch-native-links.lock"))?,
            ))
        })
        .transpose()?;
    let _process_guard = process_lock
        .as_mut()
        .map(fd_lock::RwLock::write)
        .transpose()?;
    for source in sources {
        let Some(name) = source.file_name() else {
            continue;
        };
        reconcile_link(source, &root.join(name))?;
    }
    Ok(())
}

fn reconcile_link(source: &Path, destination: &Path) -> Result<()> {
    let mut marker_name = destination.file_name().unwrap_or_default().to_os_string();
    marker_name.push(".orx-managed-link");
    let marker = destination.with_file_name(marker_name);
    let source_metadata = match std::fs::symlink_metadata(source) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if let Ok(metadata) = std::fs::symlink_metadata(destination) {
                if metadata.file_type().is_symlink()
                    && (marker.is_file()
                        || std::fs::read_link(destination).is_ok_and(|target| target == source))
                {
                    remove_link(destination)?;
                } else if metadata.is_file() && marker.is_file() {
                    if std::fs::read_to_string(&marker).ok().as_deref()
                        == file_hash(destination)?.as_deref()
                    {
                        std::fs::remove_file(destination)?;
                    } else {
                        preserve_conflict(destination)?;
                    }
                }
            }
            if marker.is_file() {
                std::fs::remove_file(marker)?;
            }
            return Ok(());
        }
        Err(error) => return Err(error.into()),
    };
    match std::fs::symlink_metadata(destination) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            if !untrusted_link(destination)
                && std::fs::read_link(destination).is_ok_and(|target| target == source)
            {
                write_marker(&marker, source)?;
                return Ok(());
            }
            remove_link(destination)?;
        }
        Ok(metadata) if metadata.is_file() && source_metadata.is_file() && marker.is_file() => {
            if same_file::is_same_file(destination, source).unwrap_or(false) {
                if replaced_atomically(destination) {
                    detach_hard_link(destination)?;
                }
                write_marker(&marker, source)?;
                return Ok(());
            }
            let previous = std::fs::read_to_string(&marker).ok();
            if previous.as_deref() == file_hash(destination)?.as_deref() {
                std::fs::remove_file(destination)?;
            } else if previous.as_deref() == file_hash(source)?.as_deref() {
                adopt_managed_file(destination, source)?;
            } else {
                preserve_conflict(destination)?;
            }
        }
        Ok(metadata)
            if cfg!(windows) && metadata.is_dir() && source.is_dir() && marker.is_file() =>
        {
            return Ok(copy_tree(source, destination)?);
        }
        Ok(_) => {
            preserve_conflict(destination)?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    create_symlink(source, destination)
        .and_then(|()| {
            if untrusted_link(destination) {
                remove_link(destination)?;
                if source.is_dir() {
                    return copy_tree(source, destination);
                }
                std::fs::hard_link(source, destination)
                    .or_else(|_| std::fs::copy(source, destination).map(drop))?;
            }
            if replaced_atomically(destination)
                && !std::fs::symlink_metadata(destination)?.is_symlink()
                && same_file::is_same_file(destination, source)?
            {
                detach_hard_link(destination)?;
            }
            Ok(())
        })
        .map_err(|error| {
            anyhow!(
                "could not link {} to {}: {error}",
                destination.display(),
                source.display()
            )
        })?;
    write_marker(&marker, source)?;
    Ok(())
}

fn replaced_atomically(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("auth.json"))
}

fn detach_hard_link(path: &Path) -> std::io::Result<()> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("config");
    let staged = path.with_file_name(format!(".{name}.orx-staged-{}", uuid::Uuid::new_v4()));
    std::fs::copy(path, &staged)
        .and_then(|_| std::fs::rename(&staged, path))
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&staged);
        })
}

fn adopt_managed_file(from: &Path, to: &Path) -> Result<()> {
    let name = to
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("config");
    let id = uuid::Uuid::new_v4();
    let backup = to.with_file_name(format!(".{name}.orx-backup"));
    let staged = to.with_file_name(format!(".{name}.orx-staged-{id}"));
    std::fs::copy(from, &staged)?;
    if backup.exists() {
        std::fs::remove_file(&backup)?;
    }
    std::fs::rename(to, &backup)?;
    if let Err(error) = std::fs::rename(&staged, to) {
        std::fs::rename(&backup, to)?;
        return Err(error.into());
    }
    std::fs::remove_file(from)?;
    Ok(())
}

fn preserve_conflict(path: &Path) -> Result<()> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("config");
    std::fs::rename(
        path,
        path.with_file_name(format!("{name}.orx-conflict-{}", uuid::Uuid::new_v4())),
    )?;
    Ok(())
}

fn file_hash(path: &Path) -> Result<Option<String>> {
    if path.is_file() {
        Ok(Some(format!("{:x}", Sha256::digest(std::fs::read(path)?))))
    } else {
        Ok(None)
    }
}

fn write_marker(marker: &Path, source: &Path) -> Result<()> {
    std::fs::write(marker, file_hash(source)?.unwrap_or_default())?;
    Ok(())
}

/// Windows' Redirection Guard refuses to traverse reparse points a non-admin created (error 448);
/// hard links and plain copies are not reparse points.
#[cfg(windows)]
fn untrusted_link(path: &Path) -> bool {
    std::fs::metadata(path)
        .err()
        .and_then(|error| error.raw_os_error())
        == Some(windows_sys::Win32::Foundation::ERROR_UNTRUSTED_MOUNT_POINT as i32)
}

#[cfg(not(windows))]
fn untrusted_link(_path: &Path) -> bool {
    false
}

fn copy_tree(source: &Path, destination: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(destination)?;
    for entry in std::fs::read_dir(source)? {
        let from = entry?.path();
        let to = destination.join(from.file_name().unwrap_or_default());
        let Ok(new) = std::fs::metadata(&from) else {
            continue;
        };
        if new.is_dir() {
            copy_tree(&from, &to)?;
            continue;
        }
        let Ok(old) = std::fs::metadata(&to) else {
            std::fs::copy(&from, &to)?;
            continue;
        };
        if old.len() != new.len() || old.modified()? != new.modified()? {
            clear_read_only_attribute(&to)?;
            std::fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

#[cfg(unix)]
fn clear_read_only_attribute(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let mut permissions = std::fs::metadata(path)?.permissions();
    if permissions.readonly() {
        permissions.set_mode(permissions.mode() | 0o200);
        std::fs::set_permissions(path, permissions)?;
    }
    Ok(())
}

#[cfg(windows)]
fn clear_read_only_attribute(path: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileAttributesW, SetFileAttributesW, FILE_ATTRIBUTE_READONLY, INVALID_FILE_ATTRIBUTES,
    };

    let verbatim = std::fs::canonicalize(path)?;
    let wide: Vec<u16> = verbatim.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: `wide` is a NUL-terminated buffer that outlives both calls.
    let attributes = unsafe { GetFileAttributesW(wide.as_ptr()) };
    if attributes == INVALID_FILE_ATTRIBUTES {
        return Err(std::io::Error::last_os_error());
    }
    let cleared = attributes & !FILE_ATTRIBUTE_READONLY;
    // SAFETY: `wide` is a NUL-terminated buffer that outlives the call.
    if cleared != attributes && unsafe { SetFileAttributesW(wide.as_ptr(), cleared) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(windows))]
fn remove_link(path: &Path) -> std::io::Result<()> {
    std::fs::remove_file(path)
}

#[cfg(windows)]
fn remove_link(path: &Path) -> std::io::Result<()> {
    use std::os::windows::fs::FileTypeExt;

    if std::fs::symlink_metadata(path)?
        .file_type()
        .is_symlink_dir()
    {
        std::fs::remove_dir(path)
    } else {
        std::fs::remove_file(path)
    }
}

#[cfg(unix)]
pub(crate) fn create_symlink(source: &Path, destination: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(source, destination)
}

pub(crate) fn copy_symlink(source: &Path, destination: &Path) -> std::io::Result<()> {
    let target = std::fs::read_link(source)?;
    #[cfg(unix)]
    return std::os::unix::fs::symlink(target, destination);
    #[cfg(windows)]
    if source.metadata()?.is_dir() {
        std::os::windows::fs::symlink_dir(target, destination)
    } else {
        std::os::windows::fs::symlink_file(target, destination)
    }
}

/// Without Developer Mode, Windows refuses symlinks; a junction reads back like one,
/// a hard link does not (see `reconcile_link`).
#[cfg(windows)]
pub(crate) fn create_symlink(source: &Path, destination: &Path) -> std::io::Result<()> {
    let directory = source.is_dir();
    let attempt = if directory {
        std::os::windows::fs::symlink_dir(source, destination)
    } else {
        std::os::windows::fs::symlink_file(source, destination)
    };
    match attempt {
        Err(error)
            if error.raw_os_error()
                == Some(windows_sys::Win32::Foundation::ERROR_PRIVILEGE_NOT_HELD as i32) => {}
        result => return result,
    }
    if directory {
        create_junction(source, destination)
    } else {
        std::fs::hard_link(source, destination)
    }
}

#[cfg(windows)]
fn create_junction(source: &Path, destination: &Path) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;

    let output = crate::process::command("cmd")
        .arg("/d")
        .arg("/c")
        .raw_arg(format!(
            "mklink /J \"{}\" \"{}\"",
            destination.display(),
            source.display()
        ))
        .output()?;
    if output.status.success() {
        return Ok(());
    }
    let detail = if output.stderr.is_empty() {
        &output.stdout
    } else {
        &output.stderr
    };
    Err(std::io::Error::other(format!(
        "mklink /J: {}",
        String::from_utf8_lossy(detail).trim()
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_tree_refreshes_a_newer_read_only_file_under_a_long_path() {
        let root = std::env::temp_dir().join(format!("orx-copy-tree-{}", uuid::Uuid::new_v4()));
        let mut source = root.join("source");
        let mut destination = root.join("destination");
        for _ in 0..8 {
            let segment = "a".repeat(40);
            source.push(&segment);
            destination.push(&segment);
        }
        std::fs::create_dir_all(&source).unwrap();
        std::fs::create_dir_all(&destination).unwrap();
        let source_file = source.join("pack.idx");
        let destination_file = destination.join("pack.idx");
        std::fs::write(&source_file, b"new bytes").unwrap();
        std::fs::write(&destination_file, b"old bytes").unwrap();
        let newer = std::fs::metadata(&destination_file)
            .unwrap()
            .modified()
            .unwrap()
            + std::time::Duration::from_secs(3600);
        std::fs::File::options()
            .write(true)
            .open(&source_file)
            .unwrap()
            .set_modified(newer)
            .unwrap();
        let mut permissions = std::fs::metadata(&destination_file).unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&destination_file, permissions).unwrap();

        copy_tree(&source, &destination).unwrap();

        assert_eq!(std::fs::read(&destination_file).unwrap(), b"new bytes");
        assert!(!std::fs::metadata(&destination_file)
            .unwrap()
            .permissions()
            .readonly());
        std::fs::remove_dir_all(&root).ok();
    }
}
