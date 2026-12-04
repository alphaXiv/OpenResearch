use std::collections::HashMap;
use std::fs::{OpenOptions, TryLockError};
use std::path::Path;

use crate::error::Result;
use crate::file_lock::FileLock;

#[derive(Default)]
pub struct RunLocks(HashMap<String, FileLock>);

impl RunLocks {
    pub fn holds(&self, run_id: &str) -> bool {
        self.0.contains_key(run_id)
    }

    pub fn acquire(&mut self, run_id: &str, path: &Path) -> Result<bool> {
        if self.holds(run_id) {
            return Ok(true);
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path)?;
        match file.try_lock() {
            Ok(()) => {
                self.0.insert(run_id.to_string(), FileLock::new(file));
                Ok(true)
            }
            Err(TryLockError::WouldBlock) => Ok(false),
            Err(TryLockError::Error(error)) => Err(error.into()),
        }
    }

    pub fn release(&mut self, run_id: &str) {
        self.0.remove(run_id);
    }
}
