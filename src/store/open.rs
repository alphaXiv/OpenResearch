use std::cell::{RefCell, RefMut};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use diesel::connection::{AnsiTransactionManager, SimpleConnection, TransactionManager};
use diesel::dsl::sql;
use diesel::migration::MigrationSource;
use diesel::prelude::*;
use diesel::result::{DatabaseErrorKind, Error as DieselError};
use diesel::sql_types::{Bool, Text};
use diesel::sqlite::Sqlite;
use diesel_migrations::{embed_migrations, EmbeddedMigrations, MigrationHarness};

use super::data_dir::require_owner;
use super::{data_dir, import};
use crate::error::{anyhow, bail, Result};

pub(crate) const STORE_FILE: &str = "store.db";
pub(crate) const IMPORTING_STORE_FILE: &str = "store.db.import";
pub(crate) const LEGACY_STORE_FILE: &str = "orx.db";
const BUSY_TIMEOUT: Duration = Duration::from_millis(5000);

const MIGRATIONS: EmbeddedMigrations = embed_migrations!("migrations");

static MIGRATED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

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
        AnsiTransactionManager::commit_transaction(&mut *self.store.conn())?;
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
        if let Err(error) = AnsiTransactionManager::rollback_transaction(&mut *conn) {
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

pub(super) fn path_text(path: &Path) -> Result<&str> {
    path.to_str()
        .ok_or_else(|| anyhow!("{} is not valid UTF-8.", path.display()))
}

pub(super) fn read_only_uri(db: &Path) -> Result<String> {
    let uri = url::Url::from_file_path(db)
        .map_err(|()| anyhow!("Could not open {}: not an absolute path", db.display()))?;
    Ok(format!("{uri}?mode=ro"))
}

pub(super) fn because<E>(failed: String, error: E) -> crate::error::Error
where
    E: Into<crate::error::Error> + std::fmt::Display,
{
    let message = format!("{failed}: {error}");
    error.into().context(message)
}

pub(super) fn establish(url: &str, path: &Path) -> Result<SqliteConnection> {
    let unopened = || format!("Could not open {}", path.display());
    let mut conn = SqliteConnection::establish(url).map_err(|error| because(unopened(), error))?;
    conn.batch_execute(&format!(
        "PRAGMA busy_timeout = {}; PRAGMA foreign_keys = ON;",
        BUSY_TIMEOUT.as_millis()
    ))
    .map_err(|error| because(unopened(), error))?;
    Ok(conn)
}

pub(super) fn connect(path: &Path) -> Result<SqliteConnection> {
    let opened_at = Instant::now();
    let mut conn = establish(path_text(path)?, path)?;
    let mut delay = Duration::from_millis(1);
    // WAL conversion can return SQLITE_BUSY without invoking SQLite's busy handler.
    while let Err(error) = conn.batch_execute("PRAGMA journal_mode = WAL") {
        let remaining = BUSY_TIMEOUT.saturating_sub(opened_at.elapsed());
        let error = crate::error::Error::from(error);
        if !is_db_locked(&error) {
            return Err(
                import::not_a_database(path, &error.to_string()).unwrap_or_else(|| {
                    because(
                        format!("Could not prepare the database at {}", path.display()),
                        error,
                    )
                }),
            );
        }
        if remaining.is_zero() {
            let cause = format!(
                "Could not prepare the database at {}: {error}. Another program has it open. \
                 Try again.",
                path.display()
            );
            return Err(error.context(cause));
        }
        std::thread::sleep(delay.min(remaining));
        delay = (delay * 2).min(Duration::from_millis(50));
    }
    conn.batch_execute("PRAGMA synchronous = NORMAL")?;
    Ok(conn)
}

fn require_known_migrations(conn: &mut SqliteConnection, path: &Path) -> Result<()> {
    let unread = |error: diesel::result::Error| {
        anyhow!(
            "Could not read which migrations {} has: {error}",
            path.display()
        )
    };
    let tracked: bool = diesel::select(sql::<Bool>(
        "EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' \
         AND name = '__diesel_schema_migrations')",
    ))
    .get_result(conn)
    .map_err(unread)?;
    if !tracked {
        return Ok(());
    }
    let known: Vec<String> = MigrationSource::<Sqlite>::migrations(&MIGRATIONS)
        .map_err(|error| anyhow!("internal: could not list this version's migrations: {error}"))?
        .iter()
        .map(|migration| migration.name().version().to_string())
        .collect();
    let unknown: Vec<String> = diesel::select(sql::<Text>(
        "version FROM __diesel_schema_migrations ORDER BY version",
    ))
    .load::<String>(conn)
    .map_err(unread)?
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

pub(super) fn migrate(conn: &mut SqliteConnection, path: &Path) -> Result<()> {
    require_known_migrations(conn, path)?;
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
            .map_err(|error| anyhow!("Could not read {}: {error}", db.display()))?;
        if !exists {
            return Self::open_at(dir);
        }
        let mut conn = establish(&read_only_uri(&db)?, &db)?;
        require_known_migrations(&mut conn, &db)?;
        Ok(Self::wrap(conn, dir))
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
        let mut migrated = MIGRATED.lock().unwrap_or_else(PoisonError::into_inner);
        let fresh = !migrated.contains(&dir);
        if fresh {
            import::prepare(&dir)?;
        }
        let mut conn = connect(&db)?;
        if fresh {
            migrate(&mut conn, &db)?;
            migrated.push(dir.clone());
        }
        Ok(Self::wrap(conn, dir))
    }

    pub fn begin_immediate(&self) -> Result<Transaction<'_>> {
        let mut conn = self.conn();
        let depth = AnsiTransactionManager::transaction_manager_status_mut(&mut *conn)
            .transaction_depth()?;
        if depth.is_none() {
            AnsiTransactionManager::begin_transaction_sql(&mut *conn, "BEGIN IMMEDIATE")?;
        } else {
            AnsiTransactionManager::begin_transaction(&mut *conn)?;
        }
        Ok(Transaction {
            store: self,
            open: true,
        })
    }

    pub fn checkpoint(&self) -> Result<()> {
        self.conn()
            .batch_execute("PRAGMA wal_checkpoint(TRUNCATE)")?;
        Ok(())
    }
}
