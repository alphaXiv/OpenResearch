use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::process::native::{codex_home, SPEC};
use agents_shared::accounts::profiles::{link_trees, private_file, secure_home};
use agents_shared::agent_home::{
    add_session_file, child_paths, file_name, is_shared_file, prepare_links, remove_shared_file,
    same_home, session_location, tree_files, AgentHome, NativeSessionLocation, SessionFiles,
};
use system::error::{bail, Result};

pub(crate) fn profile_home(id: &str) -> Result<PathBuf> {
    agents_shared::accounts::profiles::home(id, &SPEC)
}

pub(crate) fn prepare_profile(id: &str) -> Result<PathBuf> {
    let root = profile_home(id)?;
    prepare_profile_home(&root)?;
    Ok(root)
}

pub(crate) fn login_separate_from_terminal() -> bool {
    (cfg!(windows)
        || cfg!(debug_assertions)
            && std::env::var_os("ORX_TEST_LOGIN_SEPARATE_FROM_TERMINAL").is_some())
        && !same_home(
            &codex_home(AgentHome::Isolated),
            &codex_home(AgentHome::Personal),
        )
}

pub(crate) fn login_folder(profile: Option<&str>) -> Result<PathBuf> {
    match profile {
        Some(id) => profile_home(id),
        None if login_separate_from_terminal() => Ok(codex_home(AgentHome::Isolated)),
        None => Ok(codex_home(AgentHome::Personal)),
    }
}

fn shared_login() -> Option<PathBuf> {
    let own = codex_home(AgentHome::Isolated).join("auth.json");
    let terminal = codex_home(AgentHome::Personal).join("auth.json");
    (login_separate_from_terminal() && is_shared_file(&terminal, &own)).then_some(own)
}

pub(crate) fn remove_shared_login() {
    if let Some(path) = shared_login() {
        if let Err(error) = remove_shared_file(&path) {
            eprintln!("orx up: could not remove {}: {error}", path.display());
        }
    }
}

pub(crate) fn check_login_not_shared() -> Result<()> {
    if let Some(path) = shared_login() {
        bail!(
            "OpenResearch could not remove {}, the Codex sign-in it shared with your terminal. Quit other programs that use Codex, then restart OpenResearch.",
            path.display()
        );
    }
    Ok(())
}

pub(crate) fn prepare_login_folder(profile: Option<&str>) -> Result<Option<PathBuf>> {
    match profile {
        Some(id) => prepare_profile(id).map(Some),
        None if login_separate_from_terminal() => prepare_codex(AgentHome::Isolated).map(Some),
        None => Ok(None),
    }
}

pub(crate) fn prepare_login_env(profile: Option<&str>) -> Result<Vec<(&'static str, OsString)>> {
    let home = prepare_login_folder(profile)?;
    Ok(Vec::from_iter(home.map(|home| ("CODEX_HOME", home.into()))))
}

pub(crate) fn prepare_profile_home(root: &Path) -> Result<()> {
    secure_home(root)?;
    private_file(&root.join("auth.json"))?;
    prepare_codex_links(root, &codex_home(AgentHome::Personal), false)?;
    link_trees(
        root,
        &codex_home(AgentHome::Isolated),
        &["sessions", "archived_sessions"],
    )
}

pub fn codex_sqlite_override(agent_home: AgentHome, home: &Path, profile: bool) -> Option<String> {
    let home = if profile {
        codex_home(AgentHome::Isolated)
    } else {
        home.to_path_buf()
    };
    (agent_home == AgentHome::Isolated || profile)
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
    let root = system::paths::data_dir().join("agents/one-shot").join(name);
    let sources = ["config.toml", "auth.json"].map(|file| home.join(file));
    prepare_links(&root, home, &sources)?;
    Ok(root)
}

pub fn prepare_codex(agent_home: AgentHome) -> Result<PathBuf> {
    let root = codex_home(agent_home);
    let personal = codex_home(AgentHome::Personal);
    if agent_home == AgentHome::Personal || same_home(&root, &personal) {
        std::fs::create_dir_all(&root)?;
        return Ok(root);
    }
    check_login_not_shared()?;
    prepare_codex_links(&root, &personal, !login_separate_from_terminal())?;
    Ok(system::paths::canonicalize(&root).unwrap_or(root))
}

pub fn prepare_codex_links(root: &Path, personal: &Path, share_auth: bool) -> Result<()> {
    std::fs::create_dir_all(root)?;
    let isolated = system::paths::canonicalize(root)?;
    let mut sources = child_paths(personal)?;
    sources.extend(child_paths(root)?.into_iter().filter_map(|path| {
        (path.extension()? == "orx-managed-link").then_some(personal.join(path.file_stem()?))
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
    prepare_links(root, personal, &sources)
}

pub fn isolated_session_files(agents: &Path) -> Result<SessionFiles> {
    let mut sessions = SessionFiles::new();
    let codex = agents.join("codex");
    if same_home(&codex, &codex_home(AgentHome::Personal)) {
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

pub fn codex_spawned_threads(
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
