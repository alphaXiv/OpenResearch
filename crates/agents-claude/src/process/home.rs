use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::process::native::{claude_config_file, claude_home, SPEC};
use agents_shared::accounts::profiles::{link_trees, private_file, secure_home};
use agents_shared::agent_home::{
    add_session_file, child_dirs, child_paths, file_name, prepare_links, same_home,
    session_location, AgentHome, NativeSessionLocation, SessionFiles,
};
use system::error::{anyhow, Result};

pub(crate) fn profile_home(id: &str) -> Result<PathBuf> {
    agents_shared::accounts::profiles::home(id, &SPEC)
}

pub(crate) fn prepare_profile(id: &str) -> Result<PathBuf> {
    let root = profile_home(id)?;
    prepare_profile_home(&root)?;
    Ok(root)
}

pub(crate) fn added_account_env(id: &str) -> Result<Vec<(&'static str, OsString)>> {
    let home = prepare_profile(id)?;
    Ok(vec![
        ("CLAUDE_CONFIG_DIR", home.clone().into_os_string()),
        ("CLAUDE_SECURESTORAGE_CONFIG_DIR", home.into_os_string()),
    ])
}

pub(crate) fn prepare_profile_home(root: &Path) -> Result<()> {
    secure_home(root)?;
    private_file(&root.join(".claude.json"))?;
    private_file(&root.join(".credentials.json"))?;
    prepare_claude_links(root, &claude_home(AgentHome::Personal), None)?;
    let path = root.join(".claude.json");
    let mut settings: Value = match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            json!({"hasCompletedOnboarding": true})
        }
        Err(e) => return Err(e.into()),
    };
    let main: Value = match std::fs::read(claude_config_file()) {
        Ok(bytes) => serde_json::from_slice(&bytes)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({}),
        Err(e) => return Err(e.into()),
    };
    let object = settings
        .as_object_mut()
        .ok_or_else(|| anyhow!("Claude Code account settings must be an object"))?;
    // Claude rewrites this file while it runs, so it is only written when the servers changed.
    if object.get("mcpServers") != main.get("mcpServers") || !path.exists() {
        match main.get("mcpServers") {
            Some(servers) => object.insert("mcpServers".to_string(), servers.clone()),
            None => object.remove("mcpServers"),
        };
        system::paths::atomic_write_with_mode(
            &path,
            &serde_json::to_vec_pretty(&settings)?,
            Some(0o600),
        )?;
    }
    link_trees(
        root,
        &claude_home(AgentHome::Isolated),
        &[
            "projects",
            "todos",
            "file-history",
            "plans",
            "shell-snapshots",
            "session-env",
        ],
    )
}

pub fn claude_session(native_id: &str) -> Result<Option<NativeSessionLocation>> {
    session_location(claude_home, &["projects"], native_id)
}

pub fn prepare_claude(agent_home: AgentHome) -> Result<PathBuf> {
    let root = claude_home(agent_home);
    let personal = claude_home(AgentHome::Personal);
    if agent_home == AgentHome::Personal || root == personal {
        std::fs::create_dir_all(&root)?;
        return Ok(root);
    }
    prepare_claude_links(&root, &personal, Some(&claude_config_file()))?;
    Ok(root)
}

/// A Claude Code home for one-shots, `name` among them: `home`'s settings and a private copy of
/// its account file, without its memory, skills or plugins. The sign-in is read where
/// `CLAUDE_SECURESTORAGE_CONFIG_DIR` points, never linked: a refreshed token must land in the
/// account's own home, and Windows' hard-link fallback would make that home's files look shared.
pub fn prepare_claude_one_shot(home: &Path, name: &str) -> Result<PathBuf> {
    let root = system::paths::data_dir().join("agents/one-shot").join(name);
    let sources = ["settings.json", "settings.local.json"].map(|file| home.join(file));
    prepare_links(&root, home, &sources)?;

    let (account, copy) = (home.join(".claude.json"), root.join(".claude.json"));
    match std::fs::read(&account) {
        Ok(bytes) if std::fs::read(&copy).ok().as_ref() != Some(&bytes) => {
            system::paths::atomic_write_with_mode(&copy, &bytes, Some(0o600))?;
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

pub fn prepare_claude_links(root: &Path, personal: &Path, config: Option<&Path>) -> Result<()> {
    let mut sources = [
        "settings.json",
        "settings.local.json",
        "CLAUDE.md",
        "plugins",
        "skills",
    ]
    .map(|name| personal.join(name))
    .to_vec();
    if let Some(config) = config {
        sources.extend([config.to_path_buf(), personal.join(".credentials.json")]);
    }
    prepare_links(root, personal, &sources)
}

pub fn isolated_session_files(agents: &Path) -> Result<SessionFiles> {
    let mut sessions = SessionFiles::new();
    let claude = agents.join("claude");
    if same_home(&claude, &claude_home(AgentHome::Personal)) {
        return Ok(sessions);
    }
    for project in child_dirs(&claude.join("projects"))? {
        for path in child_paths(&project)? {
            let name = file_name(&path);
            add_session_file(
                &mut sessions,
                name.as_deref()
                    .map(|name| name.strip_suffix(".jsonl").unwrap_or(name)),
                path,
            );
        }
    }
    for tree in ["session-env", "file-history"] {
        for path in child_paths(&claude.join(tree))? {
            add_session_file(&mut sessions, file_name(&path).as_deref(), path);
        }
    }
    Ok(sessions)
}
