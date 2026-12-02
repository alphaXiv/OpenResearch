use super::*;

pub fn data_dir() -> PathBuf {
    // Resolution order (most to least authoritative):
    //   1. $ORX_DATA_DIR — explicit imperative override (launch.json, tests,
    //      the Codex sandbox pin). Stays on top so a forced path always wins.
    //   2. persisted user choice (config_dir()/settings.json `dataDir`) — set
    //      from the UI's Storage settings. Read fresh every call (no cache) so a
    //      just-completed data-dir move is picked up by the next Store::open().
    //   3. $XDG_DATA_HOME/openresearch — ambient system default *base*; an
    //      explicit UI choice rightly beats it, so it sits below (2).
    //   4. ~/.local/share/openresearch — hardcoded default.
    if let Some(dir) = data_dir_override() {
        return dir;
    }
    if let Some(dir) = crate::config::settings_data_dir() {
        return dir;
    }
    xdg_default_data_dir()
}

fn data_dir_override() -> Option<PathBuf> {
    crate::config::env_path("ORX_DATA_DIR")
}

/// `$XDG_DATA_HOME/openresearch` else `~/.local/share/openresearch` — the tail
/// of the resolution chain, shared by `data_dir()` and `default_data_dir()`.
fn xdg_default_data_dir() -> PathBuf {
    #[cfg(test)]
    let base = crate::config::test_home().join(".local").join("share");
    #[cfg(not(test))]
    let base = crate::config::env_path("XDG_DATA_HOME").unwrap_or_else(|| {
        crate::config::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".local")
            .join("share")
    });
    base.join("openresearch")
}

/// The data dir ignoring any persisted user choice — where resolution would
/// land if `settings.json` had no `dataDir`. Used by the Storage UI to show the
/// "(default)" path and offer resetting to it. `$ORX_DATA_DIR` still wins, since
/// it's a forced override.
pub fn default_data_dir() -> PathBuf {
    if let Some(dir) = data_dir_override() {
        return dir;
    }
    xdg_default_data_dir()
}

/// Where `data_dir()`'s answer came from — surfaced by the Storage settings API
/// so the UI can explain a forced env override (read-only) vs. a user choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DataDirSource {
    /// `$ORX_DATA_DIR` is set — forces the path, UI field is read-only.
    Env,
    /// Persisted user choice in `settings.json`.
    Config,
    /// Derived from `$XDG_DATA_HOME` (no user choice).
    Xdg,
    /// Hardcoded `~/.local/share/openresearch`.
    Default,
}

/// Classify the current `data_dir()` resolution for the Storage settings UI.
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

pub(crate) fn open_lifecycle_lock() -> Result<fd_lock::RwLock<std::fs::File>> {
    open_lifecycle_lock_in(&crate::config::config_dir())
}

/// The legacy `orx.lifecycle.lock` stays a hard link to this lock, so binaries that know only
/// that path contend on the same file.
pub(crate) fn open_lifecycle_lock_in(config_dir: &Path) -> Result<fd_lock::RwLock<std::fs::File>> {
    // The config dir stays put while the user can move the live data directory.
    let path = lifecycle_lock_path_in(config_dir);
    let legacy = config_dir.join("orx.lifecycle.lock");
    if !path.exists() {
        drop(open_lifecycle_lock_at(&legacy)?);
        // Keep the legacy lock if this filesystem cannot share its inode.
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

pub(crate) fn lifecycle_lock_path_in(config_dir: &Path) -> PathBuf {
    config_dir.join("locks/orx.lifecycle.lock")
}

pub(crate) fn open_lifecycle_lock_at(
    path: &std::path::Path,
) -> Result<fd_lock::RwLock<std::fs::File>> {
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

pub(super) fn data_dir_move_lock_path() -> PathBuf {
    crate::config::config_dir().join("orx.data-dir-move.lock")
}

pub(crate) struct DataDirMoveLock {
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

pub(super) fn acquire_data_dir_lock(path: PathBuf, exclusive: bool) -> Result<DataDirMoveLock> {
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

pub(crate) fn acquire_data_dir_read_lock() -> Result<DataDirMoveLock> {
    acquire_data_dir_lock(data_dir_move_lock_path(), false)
}

impl Store {
    /// The data directory this store was opened in.
    pub(crate) fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub(crate) fn relocate_project_paths(&self, paths: &[(String, String)]) -> Result<()> {
        let tx = self.begin()?;
        for (old, new) in paths {
            tx.execute(
                "UPDATE local_projects SET repo_path = ?2 WHERE repo_path = ?1",
                params![old, new],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn claim_data_dir_move(&self, token: &str, held: &[String]) -> Result<bool> {
        expire_turn_leases(&self.conn, held)?;
        self.clear_stale_data_dir_move_lease()?;
        let claimed = self.conn.execute(
            "INSERT OR IGNORE INTO data_dir_move_lease (id, claim_token, heartbeat_at)
             SELECT 1, ?1, ?2
             WHERE NOT EXISTS (SELECT 1 FROM chat_turn_leases)",
            params![token, now_ms()],
        )?;
        Ok(claimed == 1)
    }

    pub(crate) fn acquire_data_dir_move_lock(&self) -> Result<DataDirMoveLock> {
        acquire_data_dir_lock(self.data_dir_move_lock_path.clone(), true)
    }

    pub(super) fn clear_stale_data_dir_move_lease(&self) -> Result<()> {
        let token = self
            .conn
            .query_row(
                "SELECT claim_token FROM data_dir_move_lease WHERE id = 1",
                [],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        let Some(token) = token else {
            return Ok(());
        };
        let lock = open_lifecycle_lock_at(&self.data_dir_move_lock_path)?;
        match lock.try_read() {
            Ok(_guard) => {
                self.conn.execute(
                    "DELETE FROM data_dir_move_lease WHERE id = 1 AND claim_token = ?1",
                    params![token],
                )?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(error) => return Err(error.into()),
        }
        Ok(())
    }

    pub fn release_data_dir_move(&self, token: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM data_dir_move_lease WHERE id = 1 AND claim_token = ?1",
            params![token],
        )?;
        Ok(())
    }

    pub(super) fn data_dir_move_claimed(&self) -> Result<bool> {
        self.clear_stale_data_dir_move_lease()?;
        self.data_dir_move_lease_exists()
    }

    fn data_dir_move_lease_exists(&self) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM data_dir_move_lease WHERE id = 1)",
            [],
            |row| row.get(0),
        )?)
    }

    /// Keeps any dashboard from starting a data-dir move until dropped; `None` while a move holds or claims it.
    pub(super) fn hold_off_data_dir_move(&self) -> Result<Option<crate::file_lock::FileLock>> {
        if self.data_dir_move_claimed()? {
            return Ok(None);
        }
        // A move takes this lock exclusively before claiming its lease.
        let hold = open_lifecycle_lock_at(&self.data_dir_move_lock_path)?.into_inner();
        match hold.try_lock_shared() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => return Ok(None),
            Err(std::fs::TryLockError::Error(error)) => return Err(error.into()),
        }
        let hold = crate::file_lock::FileLock::new(hold);
        Ok((!self.data_dir_move_lease_exists()?).then_some(hold))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lifecycle_lock_keeps_legacy_inode() {
        let config_dir = std::env::temp_dir().join(format!("orx-lock-{}", uuid::Uuid::new_v4()));
        let lock = open_lifecycle_lock_in(&config_dir).unwrap();
        let legacy = config_dir.join("orx.lifecycle.lock");
        let path = lifecycle_lock_path_in(&config_dir);
        assert!(same_file::is_same_file(legacy, &path).unwrap());
        assert!(path.parent().unwrap().is_dir());
        assert!(!config_dir
            .join("credentials.json")
            .starts_with(path.parent().unwrap()));
        drop(lock);
        std::fs::remove_dir_all(config_dir).unwrap();
    }

    #[test]
    fn lifecycle_lock_rejects_replaced_entry() {
        let config_dir = std::env::temp_dir().join(format!("orx-lock-{}", uuid::Uuid::new_v4()));
        let lock = open_lifecycle_lock_in(&config_dir).unwrap();
        let path = lifecycle_lock_path_in(&config_dir);
        drop(lock);
        std::fs::remove_file(&path).unwrap();
        std::fs::write(&path, "replacement").unwrap();
        assert!(open_lifecycle_lock_in(&config_dir).is_err());
        std::fs::remove_dir_all(config_dir).unwrap();
    }

    #[test]
    fn lifecycle_lock_uses_legacy_when_dedicated_dir_cannot_be_created() {
        let config_dir = std::env::temp_dir().join(format!("orx-lock-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&config_dir).unwrap();
        std::fs::write(config_dir.join("locks"), "not a directory").unwrap();
        assert!(open_lifecycle_lock_in(&config_dir).is_ok());
        std::fs::remove_dir_all(config_dir).unwrap();
    }
}
