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

#[derive(Debug)]
struct Because {
    failed: String,
    cause: crate::error::Error,
}

impl std::fmt::Display for Because {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {:#}", self.failed, self.cause)
    }
}

impl std::error::Error for Because {}

pub(super) fn because(
    failed: String,
    error: impl Into<crate::error::Error>,
) -> crate::error::Error {
    Because {
        failed,
        cause: error.into(),
    }
    .into()
}

pub(super) fn any_cause(
    error: &crate::error::Error,
    matches: &dyn Fn(&(dyn std::error::Error + 'static)) -> bool,
) -> bool {
    error
        .chain()
        .any(|cause| match cause.downcast_ref::<Because>() {
            Some(because) => any_cause(&because.cause, matches),
            None => matches(cause),
        })
}

pub(crate) fn is_db_locked(error: &crate::error::Error) -> bool {
    any_cause(error, &|cause| {
        matches!(
            cause.downcast_ref::<DieselError>(),
            Some(DieselError::DatabaseError(DatabaseErrorKind::Unknown, info))
                if info.message().contains("database is locked")
                    || info.message().contains("database is busy")
        )
    })
}

pub(super) fn path_text(path: &Path) -> Result<&str> {
    path.to_str().ok_or_else(|| {
        anyhow!(
            "orx cannot open {} because its path is not valid UTF-8. Move the folder that \
                 holds it to a path that is, then start orx with ORX_DATA_DIR set to that folder.",
            path.display()
        )
    })
}

pub(super) fn exists(path: &Path) -> Result<bool> {
    path.try_exists()
        .map_err(|error| because(format!("Could not read {}", path.display()), error))
}

pub(super) fn read_only_uri(db: &Path) -> Result<String> {
    let absolute = crate::paths::absolute(db).map_err(|error| {
        because(
            format!("Could not find the full path of {}", db.display()),
            error,
        )
    })?;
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

pub(crate) fn not_a_database(path: &Path, cause: &str) -> Option<crate::error::Error> {
    if !(cause.contains("not a database") || cause.contains("malformed")) {
        return None;
    }
    let mut aside = path.as_os_str().to_owned();
    aside.push(".unreadable");
    let then = match path.parent() {
        Some(dir) if path.file_name() == Some(STORE_FILE.as_ref()) => format!(
            "orx then imports {} again if it is still there, or starts empty",
            dir.join(LEGACY_STORE_FILE).display()
        ),
        _ => "orx then starts without it".to_string(),
    };
    Some(anyhow!(
        "{} is not a database orx can read ({cause}). It has not been changed. Replace it with \
         a backup copy and start orx again, or keep it aside by renaming it to {} and starting \
         orx again: {then}. Report this message at {}/issues/new so that the cause can be \
         found.",
        path.display(),
        PathBuf::from(aside).display(),
        crate::updates::REPO_URL
    ))
}

pub(crate) fn remove_with_sidecars(path: &Path) -> Result<()> {
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut file = path.as_os_str().to_owned();
        file.push(suffix);
        let file = PathBuf::from(file);
        match std::fs::remove_file(&file) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(because(
                    format!("Could not remove {}", file.display()),
                    error,
                ))
            }
        }
    }
    Ok(())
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
            return Err(not_a_database(path, &error.to_string()).unwrap_or_else(|| {
                because(
                    format!("Could not prepare the database at {}", path.display()),
                    error,
                )
            }));
        }
        if remaining.is_zero() {
            return Err(because(
                format!(
                    "Could not prepare the database at {}, because another program has it \
                     open. Try again",
                    path.display()
                ),
                error,
            ));
        }
        std::thread::sleep(delay.min(remaining));
        delay = (delay * 2).min(Duration::from_millis(50));
    }
    conn.batch_execute("PRAGMA synchronous = NORMAL")?;
    Ok(conn)
}

fn require_known_migrations(conn: &mut SqliteConnection, path: &Path) -> Result<()> {
    let unread = |error: diesel::result::Error| {
        not_a_database(path, &error.to_string()).unwrap_or_else(|| {
            because(
                format!("Could not read which migrations {} has", path.display()),
                error,
            )
        })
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
    conn.immediate_transaction(|conn| {
        conn.run_pending_migrations(MIGRATIONS)
            .map(drop)
            .map_err(|error| match error.downcast::<DieselError>() {
                Ok(error) => crate::error::Error::from(*error),
                Err(error) => crate::error::Error::from_boxed(error),
            })
    })
    .map_err(|error| {
        because(
            format!("Could not update the database at {}", path.display()),
            error,
        )
    })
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
        if !exists(&db)? {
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
