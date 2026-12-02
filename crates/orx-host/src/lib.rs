// Host processes inherit the host environment and the recorded run environment.
#![allow(clippy::disallowed_methods)]
#![cfg(unix)]

mod awake;
pub mod exec;
pub mod legacy;
pub mod log;
pub mod platform;
mod rental;
pub mod server;
pub mod signals;
mod signals_rpc;
pub mod wrapper;

use serde::{de::DeserializeOwned, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};

/// fcntl ownership is per process, so run mutations also need thread exclusion.
pub(crate) fn run_mutex(dir: &Path) -> io::Result<Arc<Mutex<()>>> {
    static RUNS: OnceLock<Mutex<HashMap<PathBuf, Weak<Mutex<()>>>>> = OnceLock::new();
    let dir = fs::canonicalize(dir)?;
    let mut runs = RUNS
        .get_or_init(Mutex::default)
        .lock()
        .map_err(|_| io::Error::other("run lock registry poisoned"))?;
    runs.retain(|_, mutex| mutex.strong_count() > 0);
    let entry = runs.entry(dir).or_default();
    if let Some(mutex) = entry.upgrade() {
        return Ok(mutex);
    }
    let mutex = Arc::new(Mutex::new(()));
    *entry = Arc::downgrade(&mutex);
    Ok(mutex)
}

pub fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub fn nonce() -> io::Result<String> {
    let mut bytes = [0; 16];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(sha(&bytes))
}

pub fn read_json<T: DeserializeOwned>(path: &Path) -> io::Result<T> {
    serde_json::from_slice(&fs::read(path)?)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

/// Rename publishes only complete, synced receipts, including on shared filesystems.
pub fn publish(path: &Path, value: &impl Serialize) -> io::Result<()> {
    publish_bytes(path, &serde_json::to_vec(value)?)
}

pub fn publish_bytes(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let temporary = path.with_extension(format!("tmp-{}", nonce()?));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)?;
        file.write_all(bytes)?;
        file.flush()?;
        file.sync_all()?;
        fs::rename(&temporary, path)?;
        File::open(
            path.parent()
                .ok_or_else(|| io::Error::other("missing parent"))?,
        )?
        .sync_all()
    })();
    let _ = fs::remove_file(temporary);
    result
}

pub fn lock(path: &Path) -> io::Result<Option<File>> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)?;
    // SAFETY: `flock` is a plain C struct for which all-zero bytes are valid.
    let mut lock = unsafe { std::mem::zeroed::<libc::flock>() };
    lock.l_type = libc::F_WRLCK as _;
    lock.l_whence = libc::SEEK_SET as _;
    // SAFETY: `file` keeps the descriptor open for the call, and F_SETLK reads the initialized
    // `lock`, which outlives it.
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETLK, &lock) } == -1 {
        let error = io::Error::last_os_error();
        if matches!(error.raw_os_error(), Some(libc::EACCES | libc::EAGAIN)) {
            return Ok(None);
        }
        return Err(error);
    }
    Ok(Some(file))
}

pub fn run_dir(root: &Path, run: &str) -> io::Result<PathBuf> {
    signals::validate_run(run)?;
    Ok(root.join("runs").join(run))
}

pub(crate) const TERM_GRACE: std::time::Duration = std::time::Duration::from_secs(10);
pub(crate) const HOOK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
