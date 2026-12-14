use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::error::{anyhow, Context, Result};

pub struct DataDirMoveLock {
    release: Option<std::sync::mpsc::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for DataDirMoveLock {
    fn drop(&mut self) {
        self.release.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum DataDirSource {
    Env,
    Config,
    Xdg,
    Default,
}

static OWNERS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub struct OwnerClaim(());

impl Drop for OwnerClaim {
    fn drop(&mut self) {
        OWNERS.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

pub fn data_dir() -> PathBuf {
    if let Some(dir) = data_dir_override() {
        return dir;
    }
    if let Some(dir) = crate::config::settings_data_dir() {
        return dir;
    }
    xdg_default_data_dir()
}

pub fn open_lifecycle_lock() -> Result<fd_lock::RwLock<std::fs::File>> {
    open_lifecycle_lock_in(&crate::config::config_dir())
}

/// The legacy `orx.lifecycle.lock` stays a hard link to this lock, so binaries that know only
/// that path contend on the same file.
pub fn open_lifecycle_lock_in(config_dir: &Path) -> Result<fd_lock::RwLock<std::fs::File>> {
    let path = lifecycle_lock_path_in(config_dir);
    let legacy = config_dir.join("orx.lifecycle.lock");
    if !path.exists() {
        drop(open_lifecycle_lock_at(&legacy)?);
        if std::fs::create_dir_all(path.parent().unwrap()).is_err() {
            return open_lifecycle_lock_at(&legacy);
        }
        match std::fs::hard_link(&legacy, &path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => return open_lifecycle_lock_at(&legacy),
        }
    }
    if !same_file::is_same_file(&legacy, &path)? {
        return Err(anyhow!(
            "Lifecycle lock paths differ; refusing to run without a shared lock"
        ));
    }
    open_lifecycle_lock_at(&path)
}

pub fn lifecycle_lock_path_in(config_dir: &Path) -> PathBuf {
    config_dir.join("locks/orx.lifecycle.lock")
}

pub fn open_lifecycle_lock_at(path: &std::path::Path) -> Result<fd_lock::RwLock<std::fs::File>> {
    if let Some(parent) = path.parent() {
        crate::paths::create_dir_all(parent)?;
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .with_context(|| format!("Could not open {}", path.display()))?;
    Ok(fd_lock::RwLock::new(file))
}

pub fn data_dir_move_lock_path() -> PathBuf {
    crate::config::config_dir().join("orx.data-dir-move.lock")
}

fn acquire_data_dir_lock(path: PathBuf, exclusive: bool) -> Result<DataDirMoveLock> {
    let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(1);
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let thread = std::thread::spawn(move || {
        let result = (|| -> Result<()> {
            let mut lock = open_lifecycle_lock_at(&path)?;
            let wait = || -> Result<()> {
                ready_tx
                    .send(Ok(()))
                    .map_err(|_| anyhow!("data-directory move lock receiver closed"))?;
                let _ = release_rx.recv();
                Ok(())
            };
            if exclusive {
                let _guard = lock.try_write()?;
                wait()
            } else {
                let _guard = lock.try_read()?;
                wait()
            }
        })();
        if let Err(error) = result {
            let _ = ready_tx.send(Err(error.to_string()));
        }
    });
    match ready_rx.recv() {
        Ok(Ok(())) => Ok(DataDirMoveLock {
            release: Some(release_tx),
            thread: Some(thread),
        }),
        Ok(Err(error)) => {
            let _ = thread.join();
            Err(anyhow!(error))
        }
        Err(_) => {
            let _ = thread.join();
            Err(anyhow!("data-directory move lock thread exited"))
        }
    }
}

pub fn acquire_data_dir_move_lock() -> Result<DataDirMoveLock> {
    acquire_data_dir_lock(data_dir_move_lock_path(), true)
}

pub fn acquire_data_dir_read_lock() -> Result<DataDirMoveLock> {
    acquire_data_dir_lock(data_dir_move_lock_path(), false)
}

fn data_dir_override() -> Option<PathBuf> {
    crate::config::env_path("ORX_DATA_DIR")
}

fn xdg_default_data_dir() -> PathBuf {
    let base = crate::config::env_path("XDG_DATA_HOME").unwrap_or_else(|| {
        crate::config::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".local")
            .join("share")
    });
    base.join("openresearch")
}

pub fn default_data_dir() -> PathBuf {
    if let Some(dir) = data_dir_override() {
        return dir;
    }
    xdg_default_data_dir()
}

pub fn data_dir_source() -> DataDirSource {
    if data_dir_override().is_some() {
        return DataDirSource::Env;
    }
    if crate::config::settings_data_dir().is_some() {
        return DataDirSource::Config;
    }
    if crate::config::env_path("XDG_DATA_HOME").is_some() {
        return DataDirSource::Xdg;
    }
    DataDirSource::Default
}

pub fn human_bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut size = n as f64;
    let mut unit = 0;
    // 1023.5 rather than 1024, so a size that rounds up reads `1 MiB`, not `1024 KiB`.
    while size >= 1023.5 && unit < UNITS.len() - 1 {
        size /= 1024.0;
        unit += 1;
    }

    let digits = if unit == 0 || size >= 100.0 {
        0
    } else if size >= 10.0 {
        1
    } else {
        2
    };
    let number = format!("{size:.digits$}");
    let number = if digits > 0 {
        number.trim_end_matches('0').trim_end_matches('.')
    } else {
        &number
    };
    format!("{number} {}", UNITS[unit])
}

#[must_use = "the process owns the store only while the claim is held"]
pub fn claim_owner() -> OwnerClaim {
    OWNERS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    OwnerClaim(())
}

pub fn is_owner() -> bool {
    OWNERS.load(std::sync::atomic::Ordering::SeqCst) > 0
}

pub fn require_owner() -> Result<()> {
    if is_owner() {
        return Ok(());
    }
    Err(anyhow!(
        "internal: only `orx up` opens the store; this command must ask it through the API"
    ))
}

pub fn log_path(data_dir: &Path, run_id: &str) -> PathBuf {
    let safe: String = run_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    data_dir.join("run-logs").join(format!("{safe}.log"))
}

pub fn canonical_data_dir() -> Result<PathBuf> {
    let data_dir = data_dir();
    crate::paths::create_dir_all(&data_dir)?;
    crate::paths::canonicalize(&data_dir)
        .map_err(|error| anyhow!("Could not resolve {}: {error}", data_dir.display()))
}

#[derive(Debug, Clone, Copy, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum MovePhase {
    Preparing,
    Copying,
    Verifying,
    Finalizing,
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MoveOutcome {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_path_left: Option<String>,
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MoveProgress {
    pub phase: MovePhase,
    pub copied_bytes: u64,
    pub total_bytes: u64,
}
