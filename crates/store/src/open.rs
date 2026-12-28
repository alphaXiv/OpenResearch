use std::cell::{RefCell, RefMut};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use diesel::connection::{AnsiTransactionManager, TransactionManager};
use diesel::migration::MigrationSource;
use diesel::prelude::*;
use diesel::result::{DatabaseErrorKind, Error as DieselError};
use diesel::sqlite::Sqlite;
use diesel_migrations::{embed_migrations, EmbeddedMigrations, MigrationHarness};

use super::idle::{self, FileId};
use super::owner::require_owner;
use system::error::{anyhow, bail, Context, Result};
use system::paths::data_dir;

pub const STORE_FILE: &str = "store.db";
pub const IMPORTING_STORE_FILE: &str = "store.db.import";
pub const LEGACY_STORE_FILE: &str = "orx.db";
pub const BUSY_TIMEOUT: Duration = Duration::from_millis(5000);

const MIGRATIONS: EmbeddedMigrations = embed_migrations!("migrations");

static MIGRATED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

#[derive(PartialEq, Eq)]
pub struct ReadVersion {
    connection: u64,
    changes: (i64, i64),
}

#[derive(PartialEq, Eq)]
pub struct BranchScope(BranchSource);

#[derive(PartialEq, Eq)]
enum BranchSource {
    #[cfg(unix)]
    Owned(FileId),
    Snapshot(ReadVersion),
}

pub struct Store {
    connection: u64,
    conn: RefCell<Option<SqliteConnection>>,
    pub(super) data_dir: PathBuf,
    reusable: Option<FileId>,
}

impl Drop for Store {
    fn drop(&mut self) {
        if let (Some(file), Some(conn)) = (self.reusable, self.conn.take()) {
            idle::keep(
                std::mem::take(&mut self.data_dir),
                file,
                conn,
                self.connection,
            );
        }
    }
}

fn held(conn: &mut Option<SqliteConnection>) -> &mut SqliteConnection {
    conn.as_mut()
        .expect("a store keeps its connection until it is dropped")
}

#[must_use = "a transaction rolls back unless it is committed"]
pub struct Transaction<'a> {
    store: &'a Store,
    open: bool,
}

impl Transaction<'_> {
    pub fn commit(mut self) -> Result<()> {
        self.open = false;
        AnsiTransactionManager::commit_transaction(&mut *self.store.conn())?;
        Ok(())
    }
}

impl Drop for Transaction<'_> {
    fn drop(&mut self) {
        if !self.open {
            return;
        }
        let Ok(conn) = self.store.conn.try_borrow_mut() else {
            eprintln!("orx up: could not roll back a store transaction: its connection is in use");
            return;
        };
        let mut conn = RefMut::map(conn, held);
        if let Err(error) = AnsiTransactionManager::rollback_transaction(&mut *conn) {
            eprintln!("orx up: could not roll back a store transaction: {error}");
        }
    }
}

pub fn is_db_locked(error: &system::error::Error) -> bool {
    error.chain().any(|cause| {
        matches!(
            cause.downcast_ref::<DieselError>(),
            Some(DieselError::DatabaseError(DatabaseErrorKind::Unknown, info))
                if info.message().contains("database is locked")
                    || info.message().contains("database is busy")
        )
    })
}

pub fn is_transient(error: &system::error::Error) -> bool {
    is_db_locked(error)
        || error.chain().any(|cause| {
            cause.downcast_ref::<diesel::ConnectionError>().is_some()
                || matches!(
                    cause.downcast_ref::<DieselError>(),
                    Some(DieselError::DatabaseError(_, info))
                        if ["disk is full", "disk I/O error", "unable to open database file"]
                            .iter()
                            .any(|transient| info.message().contains(transient))
                )
        })
}

fn path_text(path: &Path) -> Result<&str> {
    path.to_str()
        .ok_or_else(|| anyhow!("The data directory {} is not valid UTF-8.", path.display()))
}

pub fn read_only_uri(db: &Path) -> Result<String> {
    let absolute = system::paths::absolute(db)
        .with_context(|| format!("Could not find the full path of {}", db.display()))?;
    let text = path_text(&absolute)?;
    #[cfg(windows)]
    let text = text.replace('\\', "/");
    let root = if text.starts_with('/') { "" } else { "/" };
    let escaped = text
        .replace('%', "%25")
        .replace('?', "%3F")
        .replace('#', "%23");
    Ok(format!("file://{root}{escaped}?mode=ro"))
}

pub fn establish(url: &str, path: &Path) -> Result<SqliteConnection> {
    let mut conn = SqliteConnection::establish(url)
        .with_context(|| format!("Could not open {}", path.display()))?;
    store_sql::configure(&mut conn, BUSY_TIMEOUT)
        .with_context(|| format!("Could not open {}", path.display()))?;
    Ok(conn)
}

pub fn connect(path: &Path) -> Result<SqliteConnection> {
    let opened_at = Instant::now();
    let mut conn = establish(path_text(path)?, path)?;
    let mut delay = Duration::from_millis(1);
    // WAL conversion can return SQLITE_BUSY without invoking SQLite's busy handler.
    while let Err(error) = store_sql::use_wal(&mut conn) {
        let remaining = BUSY_TIMEOUT.saturating_sub(opened_at.elapsed());
        let error = system::error::Error::from(error);
        if remaining.is_zero() || !is_db_locked(&error) {
            return Err(error).with_context(|| {
                format!(
                    "Could not prepare the database at {}. Try again.",
                    path.display()
                )
            });
        }
        std::thread::sleep(delay.min(remaining));
        delay = (delay * 2).min(Duration::from_millis(50));
    }
    Ok(conn)
}

fn require_known_migrations(conn: &mut SqliteConnection, path: &Path) -> Result<()> {
    let unread = |error: diesel::result::Error| {
        anyhow!(
            "Could not read which migrations {} has: {error}",
            path.display()
        )
    };
    let Some(applied) = store_sql::applied_migrations(conn).map_err(unread)? else {
        return Ok(());
    };
    let known: Vec<String> = MigrationSource::<Sqlite>::migrations(&MIGRATIONS)
        .map_err(|error| anyhow!("internal: could not list this version's migrations: {error}"))?
        .iter()
        .map(|migration| migration.name().version().to_string())
        .collect();
    let unknown: Vec<String> = applied
        .into_iter()
        .filter(|version| !known.contains(version))
        .collect();
    if !unknown.is_empty() {
        let path = path.display();
        bail!(
            "{path} was written by a newer orx: it has migrations this version does not know \
             ({}). Update orx, then start it again. {path} has not been changed.",
            unknown.join(", ")
        );
    }
    Ok(())
}

pub fn migrate(conn: &mut SqliteConnection, path: &Path) -> Result<()> {
    require_known_migrations(conn, path)?;
    conn.run_pending_migrations(MIGRATIONS).map_err(|error| {
        anyhow!(
            "Could not update the database at {}: {error}",
            path.display()
        )
    })?;
    Ok(())
}

fn require_imported(dir: &Path, db: &Path) -> Result<()> {
    let exists = |path: &Path| {
        path.try_exists()
            .with_context(|| format!("Could not read {}", path.display()))
    };
    let legacy = dir.join(LEGACY_STORE_FILE);
    if !exists(db)? && exists(&legacy)? {
        bail!(
            "{} has not been imported into {} yet. The import must run before the store is \
             opened: start `{} up` to import it.",
            legacy.display(),
            db.display(),
            system::shell_env::orx()
        );
    }
    Ok(())
}

impl Store {
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn conn(&self) -> RefMut<'_, SqliteConnection> {
        RefMut::map(self.conn.borrow_mut(), held)
    }

    pub fn wrap(conn: SqliteConnection, data_dir: PathBuf) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self::with_connection(conn, data_dir, NEXT.fetch_add(1, Ordering::Relaxed))
    }

    fn with_connection(conn: SqliteConnection, data_dir: PathBuf, connection: u64) -> Self {
        Self {
            connection,
            conn: RefCell::new(Some(conn)),
            data_dir,
            reusable: None,
        }
    }

    pub fn read_version(&self) -> Result<ReadVersion> {
        Ok(ReadVersion {
            connection: self.connection,
            changes: store_sql::change_counts(&mut self.conn())?,
        })
    }

    pub fn branch_scope(&self) -> Result<BranchScope> {
        #[cfg(unix)]
        if let Some(file) = self.reusable {
            return Ok(BranchScope(BranchSource::Owned(file)));
        }
        Ok(BranchScope(BranchSource::Snapshot(self.read_version()?)))
    }

    pub fn into_conn(self) -> SqliteConnection {
        self.conn
            .take()
            .expect("a store keeps its connection until it is dropped")
    }

    pub fn open() -> Result<Self> {
        require_owner()?;
        Self::open_existing(data_dir())
    }

    pub fn open_read_only(dir: PathBuf) -> Result<Self> {
        require_owner()?;
        let db = dir.join(STORE_FILE);
        let exists = db
            .try_exists()
            .with_context(|| format!("Could not read {}", db.display()))?;
        if !exists {
            return Self::open_existing(dir);
        }
        let mut conn = establish(&read_only_uri(&db)?, &db)?;
        require_known_migrations(&mut conn, &db)?;
        Ok(Self::wrap(conn, dir))
    }

    pub fn open_at(dir: PathBuf) -> Result<Self> {
        require_owner()?;
        system::paths::create_dir_all(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        }
        Self::open_existing(dir)
    }

    fn open_existing(dir: PathBuf) -> Result<Self> {
        let logs = dir.join("run-logs");
        match std::fs::create_dir(&logs) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(anyhow!(
                    "The data directory {} does not exist. If it is being moved, this clears up \
                     when the move finishes; otherwise restart OpenResearch to create it again.",
                    dir.display()
                ))
            }
            Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists || !logs.is_dir() => {
                return Err(anyhow!("Could not create {}: {error}", logs.display()))
            }
            _ => {}
        }
        let db = dir.join(STORE_FILE);
        let mut migrated = MIGRATED.lock().map_err(|_| {
            anyhow!("internal: the store's migration guard was poisoned by a panic")
        })?;
        if migrated.contains(&dir) {
            drop(migrated);
            let reusable = FileId::of(&db);
            let mut store = match reusable.and_then(|file| idle::take(&dir, file)) {
                Some((conn, id)) => Self::with_connection(conn, dir, id),
                None => Self::wrap(connect(&db)?, dir),
            };
            store.reusable = reusable;
            return Ok(store);
        }
        require_imported(&dir, &db)?;
        let mut conn = connect(&db)?;
        migrate(&mut conn, &db)?;
        migrated.push(dir.clone());
        Ok(Self::wrap(conn, dir))
    }

    pub fn begin_immediate(&self) -> Result<Transaction<'_>> {
        let mut conn = self.conn();
        let depth = AnsiTransactionManager::transaction_manager_status_mut(&mut *conn)
            .transaction_depth()?;
        if depth.is_some() {
            AnsiTransactionManager::begin_transaction(&mut *conn)?;
            return Ok(Transaction {
                store: self,
                open: true,
            });
        }
        drop(conn);
        self.begin_outer_immediate()
    }

    pub fn begin_outer_immediate(&self) -> Result<Transaction<'_>> {
        store_sql::begin_immediate(&mut self.conn())?;
        Ok(Transaction {
            store: self,
            open: true,
        })
    }

    pub fn begin_read(&self) -> Result<Transaction<'_>> {
        AnsiTransactionManager::begin_transaction(&mut *self.conn())?;
        Ok(Transaction {
            store: self,
            open: true,
        })
    }

    pub fn checkpoint(&self) -> Result<()> {
        store_sql::checkpoint(&mut self.conn())?;
        Ok(())
    }
}
