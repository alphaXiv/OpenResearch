use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::error::{anyhow, bail, Context, Result};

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

pub fn write(
    path: &Path,
    content: &str,
    base_version: &str,
) -> Result<std::result::Result<Snapshot, Snapshot>> {
    let parent = path
        .parent()
        .ok_or_else(|| anyhow!("{} has no parent directory", path.display()))?;
    std::fs::create_dir_all(parent)
        .with_context(|| format!("Couldn't create {}", parent.display()))?;
    let lock_path = parent.join("AGENTS.md.lock");
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_path)
        .with_context(|| format!("Couldn't open {}", lock_path.display()))?;
    lock.lock()
        .with_context(|| format!("Couldn't lock {}", lock_path.display()))?;
    let _lock = orx_system::file_lock::FileLock::new(lock);
    let current = read(path)?;
    if current.exists && current.content == content {
        return Ok(Ok(current));
    }
    if current.version != base_version {
        return Ok(Err(current));
    }
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    crate::git::atomic_write_with_mode(&target, content.as_bytes(), None).with_context(|| {
        format!(
            "Couldn't save your OpenResearch instructions to {}",
            target.display()
        )
    })?;
    Ok(Ok(Snapshot {
        version: version(content),
        content: content.to_string(),
        exists: true,
    }))
}
