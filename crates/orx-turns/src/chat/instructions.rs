use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::error::{bail, Result};

pub fn path() -> PathBuf {
    let dir = crate::config::config_dir();
    dir.join("AGENTS.md")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub content: String,
    pub version: String,
    pub exists: bool,
}

pub fn version(content: &str) -> String {
    format!("{:x}", Sha256::digest(content.as_bytes()))
}

pub fn read(path: &Path) -> Result<Snapshot> {
    let (content, exists) = match std::fs::read_to_string(path) {
        Ok(content) => (content, true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => (String::new(), false),
        Err(error) => bail!(
            "Couldn't read your OpenResearch instructions at {}: {error}. Fix the file, or delete it to start over.",
            path.display()
        ),
    };
    Ok(Snapshot {
        version: version(&content),
        content,
        exists,
    })
}
