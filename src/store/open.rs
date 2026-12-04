use std::cell::{RefCell, RefMut};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use diesel::connection::{AnsiTransactionManager, SimpleConnection, TransactionManager};
use diesel::prelude::*;
use diesel::result::{DatabaseErrorKind, Error as DieselError};
use diesel_migrations::{embed_migrations, EmbeddedMigrations, MigrationHarness};

use super::{data_dir, import, require_owner};
use crate::error::{anyhow, Context, Result};

pub(crate) const STORE_FILE: &str = "store.db";
pub(crate) const LEGACY_STORE_FILE: &str = "orx.db";
pub(crate) const BUSY_TIMEOUT: Duration = Duration::from_millis(5000);

const MIGRATIONS: EmbeddedMigrations = embed_migrations!("migrations");

static MIGRATED: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);

pub struct Store {
    conn: RefCell<SqliteConnection>,
    pub(super) data_dir: PathBuf,
}

#[must_use = "a transaction rolls back unless it is committed"]
pub struct Transaction<'a> {
    store: &'a Store,
    open: bool,
}

impl Transaction<'_> {
    pub fn commit(mut self) -> Result<()> {
        self.open = false;
        let mut conn = self.store.conn();
        <AnsiTransactionManager as TransactionManager<SqliteConnection>>::commit_transaction(
            &mut *conn,
        )?;
        Ok(())
    }
}

impl Drop for Transaction<'_> {
    fn drop(&mut self) {
        if !self.open {
            return;
        }
        let Ok(mut conn) = self.store.conn.try_borrow_mut() else {
            eprintln!("orx up: could not roll back a store transaction: its connection is in use");
            return;
        };
        if let Err(error) =
            <AnsiTransactionManager as TransactionManager<SqliteConnection>>::rollback_transaction(
                &mut *conn,
            )
        {
            eprintln!("orx up: could not roll back a store transaction: {error}");
        }
    }
}

pub(crate) fn is_db_locked(error: &crate::error::Error) -> bool {
    error.chain().any(|cause| {
        matches!(
            cause.downcast_ref::<DieselError>(),
            Some(DieselError::DatabaseError(DatabaseErrorKind::Unknown, info))
                if info.message().contains("database is locked")
                    || info.message().contains("database is busy")
        )
    })
}

fn path_text(path: &Path) -> Result<&str> {
    path.to_str()
        .ok_or_else(|| anyhow!("The data directory {} is not valid UTF-8.", path.display()))
}

pub(super) fn connect(path: &Path) -> Result<SqliteConnection> {
    let mut conn = SqliteConnection::establish(path_text(path)?)
        .with_context(|| format!("Could not open {}", path.display()))?;
    let opened_at = Instant::now();
    conn.batch_execute(&format!(
        "PRAGMA busy_timeout = {}; PRAGMA foreign_keys = ON;",
        BUSY_TIMEOUT.as_millis()
    ))
    .with_context(|| format!("Could not open {}", path.display()))?;
    let mut delay = Duration::from_millis(1);
    // WAL conversion can return SQLITE_BUSY without invoking SQLite's busy handler.
    while let Err(error) = conn.batch_execute("PRAGMA journal_mode = WAL") {
        let remaining = BUSY_TIMEOUT.saturating_sub(opened_at.elapsed());
        let error = crate::error::Error::from(error);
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
    conn.batch_execute("PRAGMA synchronous = NORMAL")?;
    Ok(conn)
}

pub(super) fn migrate(conn: &mut SqliteConnection, path: &Path) -> Result<()> {
    conn.run_pending_migrations(MIGRATIONS).map_err(|error| {
        anyhow!(
            "Could not update the database at {}: {error}",
            path.display()
        )
    })?;
    Ok(())
}

impl Store {
    pub(crate) fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub(crate) fn conn(&self) -> RefMut<'_, SqliteConnection> {
        self.conn.borrow_mut()
    }

    pub(super) fn wrap(conn: SqliteConnection, data_dir: PathBuf) -> Self {
        Self {
            conn: RefCell::new(conn),
            data_dir,
        }
    }

    pub(super) fn into_conn(self) -> SqliteConnection {
        self.conn.into_inner()
    }

    pub fn open() -> Result<Self> {
        Self::open_at(data_dir())
    }

    pub(crate) fn open_read_only(dir: PathBuf) -> Result<Self> {
        require_owner()?;
        let db = dir.join(STORE_FILE);
        let exists = db
            .try_exists()
            .with_context(|| format!("Could not read {}", db.display()))?;
        if !exists {
            return Self::open_at(dir);
        }
        let uri = url::Url::from_file_path(&db)
            .map_err(|()| anyhow!("Could not open {}: not an absolute path", db.display()))?;
        let mut conn = SqliteConnection::establish(&format!("{uri}?mode=ro"))
            .with_context(|| format!("Could not open {}", db.display()))?;
        conn.batch_execute(&format!(
            "PRAGMA busy_timeout = {}; PRAGMA foreign_keys = ON;",
            BUSY_TIMEOUT.as_millis()
        ))
        .with_context(|| format!("Could not open {}", db.display()))?;
        Ok(Self {
            conn: RefCell::new(conn),
            data_dir: dir,
        })
    }

    pub fn open_at(dir: PathBuf) -> Result<Self> {
        require_owner()?;
        crate::paths::create_dir_all(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        }
        crate::paths::create_dir_all(&dir.join("run-logs"))?;
        let db = dir.join(STORE_FILE);
        let mut migrated = MIGRATED.lock().map_err(|_| {
            anyhow!("internal: the store's migration guard was poisoned by a panic")
        })?;
        let migrated = migrated.get_or_insert_with(HashSet::new);
        let fresh = !migrated.contains(&dir);
        if fresh {
            import::prepare(&dir)?;
        }
        let mut conn = connect(&db)?;
        if fresh {
            migrate(&mut conn, &db)?;
            migrated.insert(dir.clone());
        }
        Ok(Self {
            conn: RefCell::new(conn),
            data_dir: dir,
        })
    }

    pub fn begin(&self) -> Result<Transaction<'_>> {
        self.begin_immediate()
    }

    pub fn begin_immediate(&self) -> Result<Transaction<'_>> {
        let mut conn = self.conn();
        let depth = <AnsiTransactionManager as TransactionManager<SqliteConnection>>::transaction_manager_status_mut(&mut *conn)
            .transaction_depth()?;
        if depth.is_none() {
            AnsiTransactionManager::begin_transaction_sql(&mut *conn, "BEGIN IMMEDIATE")?;
        } else {
            <AnsiTransactionManager as TransactionManager<SqliteConnection>>::begin_transaction(
                &mut *conn,
            )?;
        }
        Ok(Transaction {
            store: self,
            open: true,
        })
    }

    pub(crate) fn relocate_project_paths(&self, paths: &[(String, String)]) -> Result<()> {
        use super::schema::local_projects;
        let tx = self.begin()?;
        for (old, new) in paths {
            diesel::update(local_projects::table.filter(local_projects::repo_path.eq(old)))
                .set(local_projects::repo_path.eq(new))
                .execute(&mut *self.conn())?;
        }
        tx.commit()
    }

    pub fn checkpoint(&self) -> Result<()> {
        self.conn()
            .batch_execute("PRAGMA wal_checkpoint(TRUNCATE)")?;
        Ok(())
    }
}
