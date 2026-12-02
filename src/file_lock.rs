use std::fs::File;

/// A locked file that unlocks when dropped. Closing alone releases the lock only once every
/// child forked meanwhile has exec'd, so until then another holder would find it taken.
pub struct FileLock(File);

impl FileLock {
    /// Takes `file` once it holds its lock.
    pub fn new(file: File) -> Self {
        Self(file)
    }
}

impl std::ops::Deref for FileLock {
    type Target = File;

    fn deref(&self) -> &File {
        &self.0
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        // Closing still releases it if this fails, only later.
        let _ = self.0.unlock();
    }
}
