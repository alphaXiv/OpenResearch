use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::super::spec::SPEC;
use crate::kit::profiles::{link_trees, private_file, secure_home};
use crate::native_store::{self, NativeStore};
use system::error::{anyhow, Result};

pub(crate) fn profile_home(id: &str) -> Result<PathBuf> {
    crate::kit::profiles::home(id, &SPEC)
}

pub(crate) fn prepare_profile(id: &str) -> Result<PathBuf> {
    let root = profile_home(id)?;
    prepare_profile_home(&root)?;
    Ok(root)
}

pub(crate) fn profile_login_env(id: &str) -> Result<Vec<(&'static str, OsString)>> {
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
    native_store::prepare_claude_links(
        root,
        &native_store::claude_home(NativeStore::Legacy),
        None,
    )?;
    let path = root.join(".claude.json");
    let mut settings: Value = match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            json!({"hasCompletedOnboarding": true})
        }
        Err(e) => return Err(e.into()),
    };
    let main: Value = match std::fs::read(native_store::claude_config_file()) {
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
        system::atomic_write_with_mode(&path, &serde_json::to_vec_pretty(&settings)?, Some(0o600))?;
    }
    link_trees(
        root,
        &native_store::claude_home(NativeStore::Isolated),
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
