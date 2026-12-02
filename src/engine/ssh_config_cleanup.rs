use std::fs::OpenOptions;
use std::io::ErrorKind;
use std::path::Path;

use super::{phase_of, Engine};
use crate::error::Result;
use crate::jobs::BackendDescriptor;

impl Engine {
    /// Refresh sharing only after this store's legacy supervisors release ownership.
    pub fn retire_ssh_config(&self, home: &Path) -> Result<bool> {
        let store = self.store();
        let transaction = store.begin_immediate()?;
        // LIMIT -1 also includes terminal rows whose legacy supervisor may still be exiting.
        for run in store.list_runs(usize::MAX)? {
            if self.memory().locks.holds(&run.id) {
                continue;
            }
            let descriptor = BackendDescriptor::parse(&run.backend_json);
            if descriptor.as_ref().is_ok_and(|descriptor| {
                !matches!(
                    descriptor.kind.as_str(),
                    "ssh_job" | "slurm_job" | "openresearch_job"
                )
            }) {
                continue;
            }
            if descriptor.is_ok() && phase_of(&run).is_ok_and(|phase| !phase.is_terminal()) {
                return Ok(false);
            }
            for path in store.supervisor_lock_paths(&run.id)? {
                let file = match OpenOptions::new().write(true).open(path) {
                    Ok(file) => file,
                    Err(error) if error.kind() == ErrorKind::NotFound => continue,
                    Err(error) => return Err(error.into()),
                };
                match file.try_lock() {
                    Ok(()) => drop(crate::file_lock::FileLock::new(file)),
                    Err(std::fs::TryLockError::WouldBlock) => return Ok(false),
                    Err(std::fs::TryLockError::Error(error)) => return Err(error.into()),
                }
            }
        }

        #[cfg(unix)]
        crate::jobs::ssh::sharing::retire_legacy(home)?;
        #[cfg(not(unix))]
        let _ = home;
        transaction.commit()?;
        Ok(true)
    }
}
