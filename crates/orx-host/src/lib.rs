#![allow(clippy::disallowed_methods)]
#![cfg(unix)]

mod awake;
mod exec;
mod legacy;
mod log;
mod platform;
mod rental;
mod server;
mod signals;
mod signals_rpc;
mod wrapper;

use orx_host_proto::{CancelAck, CleanupAck, LaunchIntent, ProcessOutcome, RunState};
use serde::{de::DeserializeOwned, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};

pub fn serve(root: &str) -> io::Result<()> {
    legacy::directory(root).and_then(|root| server::serve(root, std::env::current_exe()?))
}

pub fn wrap(dir: &Path, keep_awake: bool) -> io::Result<()> {
    wrapper::wrap(dir, keep_awake)
}

pub struct RunDir(PathBuf);

impl RunDir {
    pub fn open(dir: &Path) -> Self {
        Self(dir.to_path_buf())
    }

    pub fn launch_intent(&self) -> io::Result<LaunchIntent> {
        read_json(&self.0.join("launch.json"))
    }

    pub fn publish_intent(&self, intent: &LaunchIntent) -> io::Result<()> {
        publish(&self.0.join("launch.json"), intent)
    }

    pub fn publish_run_sh(&self, payload: &[u8]) -> io::Result<()> {
        publish_bytes(&self.0.join("run.sh"), payload)
    }

    pub fn state(&self) -> io::Result<RunState> {
        wrapper::state(&self.0)
    }

    pub fn started_at(&self) -> Option<i64> {
        wrapper::started_at(&self.0)
    }

    pub fn cancel(&self) -> io::Result<CancelAck> {
        wrapper::cancel(&self.0)
    }

    pub fn clean_up(&self) -> io::Result<CleanupAck> {
        wrapper::cleanup(&self.0)
    }

    pub fn cleanup_result(&self) -> io::Result<Option<ProcessOutcome>> {
        wrapper::cleanup_result(&self.0)
    }

    pub fn has_live_processes(&self) -> io::Result<bool> {
        wrapper::has_live_processes(&self.0)
    }
}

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

pub(crate) fn nonce() -> io::Result<String> {
    let mut bytes = [0; 16];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(sha(&bytes))
}

pub(crate) fn read_json<T: DeserializeOwned>(path: &Path) -> io::Result<T> {
    serde_json::from_slice(&fs::read(path)?)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

pub(crate) fn publish(path: &Path, value: &impl Serialize) -> io::Result<()> {
    publish_bytes(path, &serde_json::to_vec(value)?)
}

pub(crate) fn publish_bytes(path: &Path, bytes: &[u8]) -> io::Result<()> {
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

pub(crate) fn lock(path: &Path) -> io::Result<Option<File>> {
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

pub(crate) fn run_dir(root: &Path, run: &str) -> io::Result<PathBuf> {
    signals::validate_run(run)?;
    Ok(root.join("runs").join(run))
}

pub(crate) const TERM_GRACE: std::time::Duration = std::time::Duration::from_secs(10);
pub(crate) const HOOK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
