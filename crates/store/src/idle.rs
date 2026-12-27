use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use diesel::connection::{AnsiTransactionManager, TransactionManager};
use diesel::SqliteConnection;

use super::owner::is_owner;

const MAX_IDLE: usize = 8;

static GENERATION: AtomicU64 = AtomicU64::new(0);
static IDLE: Mutex<Vec<Idle>> = Mutex::new(Vec::new());

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct FileId(u64, u64, u64);

impl FileId {
    pub(super) fn of(db: &Path) -> Option<Self> {
        let generation = GENERATION.load(Ordering::Relaxed);
        let metadata = std::fs::metadata(db).ok()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            Some(Self(metadata.dev(), metadata.ino(), generation))
        }
        #[cfg(not(unix))]
        {
            metadata.is_file().then_some(Self(0, 0, generation))
        }
    }
}

struct Idle {
    dir: PathBuf,
    file: FileId,
    conn: SqliteConnection,
    id: u64,
}

fn idle() -> MutexGuard<'static, Vec<Idle>> {
    IDLE.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(super) fn take(dir: &Path, file: FileId) -> Option<(SqliteConnection, u64)> {
    let mut idle = idle();
    let replaced: Vec<Idle> = idle
        .extract_if(.., |kept| kept.dir == dir && kept.file != file)
        .collect();
    let found = idle
        .iter()
        .rposition(|kept| kept.dir == dir)
        .map(|at| idle.remove(at));
    drop(idle);
    drop(replaced);
    found.map(|kept| (kept.conn, kept.id))
}

pub(super) fn keep(dir: PathBuf, file: FileId, mut conn: SqliteConnection, id: u64) {
    let depth =
        AnsiTransactionManager::transaction_manager_status_mut(&mut conn).transaction_depth();
    if !matches!(depth, Ok(None)) || store_sql::restore_flush(&mut conn).is_err() {
        return;
    }
    let mut idle = idle();
    if !is_owner() {
        return;
    }
    idle.push(Idle {
        dir,
        file,
        conn,
        id,
    });
    let oldest = (idle.len() > MAX_IDLE).then(|| idle.remove(0));
    drop(idle);
    drop(oldest);
}

pub fn close_idle() {
    GENERATION.fetch_add(1, Ordering::Relaxed);
    let closing = std::mem::take(&mut *idle());
    drop(closing);
}
