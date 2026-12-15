use std::collections::{BTreeMap, BTreeSet};
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde::{Deserialize, Serialize};

use system::error::{anyhow, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DatabaseState {
    Empty,
    V1,
    V2Pending,
    V2Ready,
}

fn open_readonly(path: &Path) -> Result<Connection> {
    let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    connection.busy_timeout(std::time::Duration::from_secs(5))?;
    Ok(connection)
}

fn has_columns(connection: &Connection, table: &str, columns: &[&str]) -> Result<bool> {
    for column in columns {
        let exists: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2)",
            [table, column],
            |row| row.get(0),
        )?;
        if !exists {
            return Ok(false);
        }
    }
    Ok(true)
}

pub fn inspect(path: &Path) -> Result<DatabaseState> {
    inspect_file(path).map_err(|error| {
        anyhow!(
            "Could not inspect OpenCode database {}: {error}",
            path.display()
        )
    })
}

fn inspect_file(path: &Path) -> Result<DatabaseState> {
    match std::fs::metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(DatabaseState::Empty);
        }
        Err(error) => return Err(error.into()),
        Ok(metadata) if metadata.len() == 0 => return Ok(DatabaseState::Empty),
        Ok(_) => {}
    }
    inspect_connection(&open_readonly(path)?)
}

fn inspect_connection(connection: &Connection) -> Result<DatabaseState> {
    let v2_exists: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name = 'session_v2')",
        [],
        |row| row.get(0),
    )?;
    if v2_exists {
        if !has_columns(connection, "session_v2", &["id", "directory"])?
            || !has_columns(connection, "session_message", &["id", "session_id", "data"])?
            || !has_columns(connection, "kv", &["key", "value"])?
            || !has_columns(connection, "migration", &["id", "time_completed"])?
        {
            return Err(anyhow!(
                "Unsupported or incomplete OpenCode V2 database schema"
            ));
        }
        let schema_applied: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM migration WHERE id = '20260910120000_clear_v1_session_permission' AND time_completed IS NOT NULL)",
            [],
            |row| row.get(0),
        )?;
        if !schema_applied {
            return Ok(DatabaseState::V2Pending);
        }
        let has_legacy = has_columns(connection, "session", &["id"])?;
        let marker: Option<String> = connection
            .query_row(
                "SELECT value FROM kv WHERE key = 'migration.v1-v2'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        return match marker {
            None if !has_legacy => Ok(DatabaseState::V2Ready),
            None => Ok(DatabaseState::V2Pending),
            Some(marker) => {
                let value: serde_json::Value = serde_json::from_str(&marker)?;
                match value.get("phase").and_then(serde_json::Value::as_str) {
                    Some("completed") => Ok(DatabaseState::V2Ready),
                    Some("sessions") => Ok(DatabaseState::V2Pending),
                    _ => Err(anyhow!("Unsupported OpenCode V2 migration marker")),
                }
            }
        };
    }
    if has_columns(connection, "session", &["id", "directory"])?
        && has_columns(connection, "message", &["id", "session_id", "data"])?
        && has_columns(
            connection,
            "part",
            &["id", "message_id", "session_id", "data"],
        )?
    {
        return Ok(DatabaseState::V1);
    }
    let tables: i64 = connection.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
        [],
        |row| row.get(0),
    )?;
    if tables == 0 {
        Ok(DatabaseState::Empty)
    } else {
        Err(anyhow!("Unsupported OpenCode database schema"))
    }
}

fn table_has_session(connection: &Connection, table: &str, id: &str) -> Result<bool> {
    if !has_columns(connection, table, &["id"])? {
        return Ok(false);
    }
    Ok(connection.query_row(
        &format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE id = ?1)"),
        [id],
        |row| row.get(0),
    )?)
}

pub(super) fn has_session(path: &Path, id: &str) -> Result<bool> {
    let state = inspect(path)?;
    if state == DatabaseState::Empty {
        return Ok(false);
    }
    let canonical = system::paths::canonicalize(path)?;
    let path = canonical.as_path();
    let connection = open_readonly(path)?;
    let legacy = table_has_session(&connection, "session", id)?;
    match state {
        DatabaseState::V1 => Ok(legacy),
        DatabaseState::V2Pending => Ok(legacy || table_has_session(&connection, "session_v2", id)?),
        DatabaseState::V2Ready => {
            let found = table_has_session(&connection, "session_v2", id)?;
            if legacy && !found {
                let journal = read_journal(path)?;
                if journal.as_ref().is_some_and(|journal| {
                    journal.completed && journal.expected_sessions.contains(id)
                }) {
                    return Ok(false);
                }
                let recovery = journal
                    .map(|journal| journal.recovery_details(path))
                    .unwrap_or_else(|| {
                        "No OpenResearch migration journal or backup is recorded for this database. Recover the session in OpenCode, or start a new OpenResearch chat. This chat's saved transcript remains available.".to_string()
                    });
                return Err(anyhow!(
                    "OpenCode session {id} was deleted or was not migrated to V2 in {}; its prior migration was not validated, so OpenResearch cannot safely replace it. {recovery}",
                    path.display()
                ));
            }
            Ok(found)
        }
        DatabaseState::Empty => Ok(false),
    }
}

static CREDENTIALS: std::sync::Mutex<()> = std::sync::Mutex::new(());

const CREDENTIAL_COLUMNS: &str =
    "id, integration_id, label, value, connector_id, method_id, active, time_created, time_updated";

pub fn copy_credentials(user: &Path, orx: &Path) -> Result<usize> {
    let _copying = CREDENTIALS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let columns: Vec<&str> = CREDENTIAL_COLUMNS.split(", ").collect();
    if !std::fs::exists(user)? || !has_columns(&open_readonly(user)?, "credential", &columns)? {
        return Ok(0);
    }
    let mut connection = Connection::open_with_flags(orx, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    connection.busy_timeout(std::time::Duration::from_secs(5))?;
    if !has_columns(&connection, "credential", &columns)? {
        return Ok(0);
    }
    connection.execute(
        "ATTACH DATABASE ?1 AS user",
        [user.to_string_lossy().as_ref()],
    )?;
    let transaction = connection.transaction()?;
    let updated = transaction.execute(
        &format!(
            "UPDATE main.credential AS mine SET ({CREDENTIAL_COLUMNS}) =
               (SELECT {CREDENTIAL_COLUMNS} FROM user.credential AS theirs WHERE theirs.id = mine.id)
             WHERE EXISTS (SELECT 1 FROM user.credential AS theirs
                           WHERE theirs.id = mine.id AND theirs.time_updated > mine.time_updated)"
        ),
        [],
    )?;
    let inserted = transaction.execute(
        &format!(
            "INSERT INTO main.credential ({CREDENTIAL_COLUMNS})
             SELECT {CREDENTIAL_COLUMNS} FROM user.credential AS theirs
             WHERE NOT EXISTS (SELECT 1 FROM main.credential AS mine
                               WHERE mine.id = theirs.id
                                  OR mine.integration_id IS theirs.integration_id)"
        ),
        [],
    )?;
    transaction.commit()?;
    Ok(updated + inserted)
}

pub fn prefer_saved_keys(orx: &Path, keys: &BTreeMap<String, String>) -> Result<()> {
    let _writing = CREDENTIALS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut connection = Connection::open_with_flags(orx, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    connection.busy_timeout(std::time::Duration::from_secs(5))?;
    let columns: Vec<&str> = CREDENTIAL_COLUMNS.split(", ").collect();
    if !has_columns(&connection, "credential", &columns)? {
        if !keys.is_empty() {
            eprintln!(
                "orx up: OpenCode database {} has no credential table orx can write, so OpenCode may not use the API keys saved in OpenResearch",
                orx.display()
            );
        }
        return Ok(());
    }
    let now = system::now_ms();
    let transaction = connection.transaction()?;
    let saved: Vec<(String, String)> = transaction
        .prepare("SELECT id, integration_id FROM credential WHERE id LIKE 'cred_openresearch_%'")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (id, integration) in saved {
        if !keys.contains_key(&integration) {
            transaction.execute("DELETE FROM credential WHERE id = ?1", [id])?;
        }
    }
    for (integration, key) in keys {
        let value = serde_json::json!({"type": "key", "key": key}).to_string();
        transaction.execute(
            &format!(
                "INSERT OR REPLACE INTO credential ({CREDENTIAL_COLUMNS})
                 VALUES (?1, ?2, 'OpenResearch', ?3, NULL, NULL, 1, ?4, ?4)"
            ),
            rusqlite::params![
                format!("cred_openresearch_{integration}"),
                integration,
                value,
                now
            ],
        )?;
    }
    transaction.commit()?;
    Ok(())
}

pub fn credential_integrations(path: &Path) -> Result<Vec<String>> {
    if !std::fs::exists(path)? {
        return Ok(Vec::new());
    }
    let connection = open_readonly(path)?;
    if !has_columns(&connection, "credential", &["integration_id"])? {
        return Ok(Vec::new());
    }
    let mut query = connection.prepare(
        "SELECT DISTINCT integration_id FROM credential WHERE integration_id IS NOT NULL",
    )?;
    let ids = query.query_map([], |row| row.get(0))?;
    Ok(ids.collect::<rusqlite::Result<_>>()?)
}

pub fn sign_out_everywhere(orx: &Path, user: &Path, integration: &str) -> Result<()> {
    let _removing = CREDENTIALS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for path in [orx, user] {
        delete_credentials(path, integration).map_err(|error| {
            anyhow!(
                "Could not sign {integration} out of {}: {error}",
                path.display()
            )
        })?;
    }
    Ok(())
}

fn delete_credentials(path: &Path, integration: &str) -> Result<()> {
    if !std::fs::exists(path)? {
        return Ok(());
    }
    let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    connection.busy_timeout(std::time::Duration::from_secs(5))?;
    if has_columns(&connection, "credential", &["integration_id"])? {
        connection.execute(
            "DELETE FROM credential WHERE integration_id = ?1",
            [integration],
        )?;
    }
    Ok(())
}

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

pub(super) fn delete_sessions(
    paths: &[PathBuf],
    ids: &BTreeSet<String>,
    retained: &BTreeSet<String>,
) -> Result<()> {
    let mut leases = Vec::new();
    let mut unique: Vec<&PathBuf> = paths.iter().collect();
    unique.sort();
    unique.dedup();
    for path in unique {
        let major = match inspect(path)? {
            DatabaseState::Empty => continue,
            DatabaseState::V1 => 1,
            DatabaseState::V2Pending | DatabaseState::V2Ready => 2,
        };
        let lease = DatabaseLease::acquire(path, major)?;
        if lease.requires_migration() {
            return Err(anyhow!(
                "Complete the OpenCode V2 upgrade before deleting chats in {}",
                path.display()
            ));
        }
        leases.push(lease);
    }
    for lease in &leases {
        delete_session_rows(lease.path(), ids, retained).map_err(|error| {
            anyhow!("Could not finish native cleanup in {}: {error}. Cleanup may be partial; retry deleting the chat or project to finish", lease.path().display())
        })?;
    }
    Ok(())
}

fn delete_session_rows(
    path: &Path,
    ids: &BTreeSet<String>,
    retained: &BTreeSet<String>,
) -> Result<()> {
    let mut connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    connection.busy_timeout(std::time::Duration::from_secs(5))?;
    connection.execute_batch("PRAGMA foreign_keys = ON; PRAGMA secure_delete = ON;")?;
    let transaction =
        connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let mut deleting = ids.difference(retained).cloned().collect::<BTreeSet<_>>();
    let mut children = Vec::new();
    for table in ["session", "session_v2"] {
        if !has_columns(&transaction, table, &["id", "parent_id"])? {
            continue;
        }
        let mut query = transaction.prepare(&format!(
            "SELECT id, parent_id FROM {table} WHERE parent_id IS NOT NULL"
        ))?;
        children.extend(
            query
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?
                .collect::<std::result::Result<Vec<_>, _>>()?,
        );
    }
    loop {
        let before = deleting.len();
        for (child, parent) in &children {
            if deleting.contains(parent) && !retained.contains(child) {
                deleting.insert(child.clone());
            }
        }
        if before == deleting.len() {
            break;
        }
    }
    for id in deleting {
        for (table, column) in [
            ("event", "aggregate_id"),
            ("event_sequence", "aggregate_id"),
            ("part", "session_id"),
            ("message", "session_id"),
            ("session_message", "session_id"),
            ("session_input", "session_id"),
            ("session_context_epoch", "session_id"),
            ("todo", "session_id"),
            ("session_share", "session_id"),
            ("session_v2", "id"),
            ("session", "id"),
        ] {
            if has_columns(&transaction, table, &[column])? {
                transaction.execute(&format!("DELETE FROM {table} WHERE {column} = ?1"), [&id])?;
            }
        }
    }
    transaction.commit()?;
    // Older WAL frames still hold the deleted text; waiting out a live reader would stall
    // OpenCode's writers, so the periodic `compact` of orx's own database retries it.
    connection.busy_timeout(std::time::Duration::ZERO)?;
    let _ = connection.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
    Ok(())
}

pub(super) fn stale_root_sessions(
    path: &Path,
    settle: std::time::Duration,
) -> Result<BTreeSet<String>> {
    let mut ids = BTreeSet::new();
    if inspect(path)? == DatabaseState::Empty {
        return Ok(ids);
    }
    let connection = open_readonly(path)?;
    let cutoff = system::now_ms() - i64::try_from(settle.as_millis())?;
    for table in ["session", "session_v2"] {
        if !has_columns(&connection, table, &["id", "parent_id", "time_updated"])? {
            continue;
        }
        let mut query = connection.prepare(&format!(
            "SELECT id FROM {table} WHERE parent_id IS NULL AND time_updated < ?1"
        ))?;
        for id in query.query_map([cutoff], |row| row.get::<_, String>(0))? {
            ids.insert(id?);
        }
    }
    Ok(ids)
}

pub(super) fn compact(path: &Path) -> Result<()> {
    if inspect(path)? == DatabaseState::Empty {
        return Ok(());
    }
    let path = normalize_path(path)?;
    let connection = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    connection.busy_timeout(std::time::Duration::ZERO)?;
    let _ = connection.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
    let (free, pages): (i64, i64) = connection.query_row(
        "SELECT freelist_count, page_count FROM pragma_freelist_count(), pragma_page_count()",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if free == 0 || free * 10 < pages {
        return Ok(());
    }
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(sidecar(&path, ".orx-lock"))?;
    // Windows' exclusive-open check would see this process's own connection as another user.
    drop(connection);
    if lock.try_lock().is_err() {
        return Ok(());
    }
    let _lock = system::file_lock::FileLock::new(lock);
    if ensure_no_external_users(&path).is_err() {
        return Ok(());
    }
    let connection = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    connection.busy_timeout(std::time::Duration::from_secs(5))?;
    connection.execute_batch("VACUUM;")?;
    let _ = connection.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct MigrationJournal {
    source_state: DatabaseState,
    backup: Option<PathBuf>,
    expected_sessions: BTreeSet<String>,
    completed: bool,
    error: Option<String>,
}

impl MigrationJournal {
    fn backup_path(&self, database: &Path) -> Option<PathBuf> {
        self.backup.as_ref().map(|backup| {
            database
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .join(backup)
        })
    }

    fn recovery_details(&self, database: &Path) -> String {
        let backup = match self.backup_path(database) {
            Some(path) if self.source_state == DatabaseState::V1 => {
                format!("Pre-upgrade backup: {}", path.display())
            }
            Some(path) => format!("Backup captured after V2 upgrade began: {}", path.display()),
            None if self.source_state == DatabaseState::Empty => {
                "No backup was needed because the database was empty".to_string()
            }
            None => "The backup was removed after successful migration".to_string(),
        };
        format!(
            "{backup}. Migration journal: {}",
            sidecar(database, ".orx-migration.json").display()
        )
    }
}

fn read_journal(path: &Path) -> Result<Option<MigrationJournal>> {
    let journal = sidecar(path, ".orx-migration.json");
    match std::fs::read(&journal) {
        Ok(bytes) => {
            let decoded: MigrationJournal = serde_json::from_slice(&bytes).map_err(|error| {
                anyhow!(
                    "Could not read OpenCode migration journal {}: {error}",
                    journal.display()
                )
            })?;
            if let Some(backup) = &decoded.backup {
                let prefix = sidecar(path, ".orx-backup-");
                let id = backup.to_str().and_then(|name| {
                    name.strip_prefix(prefix.file_name()?.to_str()?)?
                        .strip_suffix(".db")
                });
                if id.is_none_or(|id| uuid::Uuid::parse_str(id).is_err()) {
                    return Err(anyhow!(
                        "Invalid OpenCode backup filename in {}",
                        journal.display()
                    ));
                }
            }
            Ok(Some(decoded))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(anyhow!(
            "Could not read OpenCode migration journal {}: {error}",
            journal.display()
        )),
    }
}

fn write_journal(path: &Path, journal: &MigrationJournal) -> Result<()> {
    system::atomic_write_with_mode(
        &sidecar(path, ".orx-migration.json"),
        &serde_json::to_vec(journal)?,
        Some(0o600),
    )?;
    sync_parent(path)
}

fn sync_parent(path: &Path) -> Result<()> {
    #[cfg(unix)]
    if let Some(parent) = path.parent() {
        std::fs::File::open(parent)?.sync_all()?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

pub struct DatabaseLease {
    path: PathBuf,
    lock: system::file_lock::FileLock,
    state: DatabaseState,
    migration: bool,
}

#[derive(Debug)]
pub struct DatabaseBusy {
    pub path: PathBuf,
}

impl std::fmt::Display for DatabaseBusy {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "OpenCode database {} is in use or migrating. Retry when chats are idle. To complete an upgrade, send a message in an OpenCode chat or restart orx", self.path.display())
    }
}

impl std::error::Error for DatabaseBusy {}

#[derive(Debug)]
pub struct NeedsOpenCode2(String);

impl std::fmt::Display for NeedsOpenCode2 {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for NeedsOpenCode2 {}

pub fn normalize_path(path: &Path) -> Result<PathBuf> {
    let parent = path
        .parent()
        .ok_or_else(|| anyhow!("OpenCode database has no parent"))?;
    std::fs::create_dir_all(parent)?;
    if path.exists() {
        Ok(system::paths::canonicalize(path)?)
    } else {
        Ok(system::paths::canonicalize(parent)?.join(
            path.file_name()
                .ok_or_else(|| anyhow!("OpenCode database has no filename"))?,
        ))
    }
}

impl DatabaseLease {
    pub fn acquire(path: &Path, major: u64) -> Result<Self> {
        if !matches!(major, 1 | 2) {
            return Err(anyhow!("Unsupported OpenCode major version {major}"));
        }
        let path = normalize_path(path)?;
        let state = inspect(&path)?;
        let journal = read_journal(&path)?;
        let migration = major == 2
            && (state != DatabaseState::V2Ready
                || journal.as_ref().is_some_and(|journal| !journal.completed));
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(sidecar(&path, ".orx-lock"))?;
        let locked = if migration {
            lock.try_lock()
        } else {
            lock.try_lock_shared()
        };
        locked.map_err(|error| match error {
            std::fs::TryLockError::WouldBlock => {
                anyhow::Error::new(DatabaseBusy { path: path.clone() })
            }
            std::fs::TryLockError::Error(error) => anyhow!(
                "Could not lock OpenCode database {}: {error}",
                path.display()
            ),
        })?;
        let lock = system::file_lock::FileLock::new(lock);
        let current = inspect(&path)?;
        let journal = read_journal(&path)?;
        if current != state
            || (!migration
                && major == 2
                && journal.as_ref().is_some_and(|journal| !journal.completed))
        {
            return Err(anyhow!("OpenCode database changed during startup; retry"));
        }
        if major == 1
            && (matches!(state, DatabaseState::V2Pending | DatabaseState::V2Ready)
                || journal.is_some())
        {
            if matches!(state, DatabaseState::V1 | DatabaseState::Empty) {
                if let Some(journal) = journal {
                    return Err(anyhow::Error::new(NeedsOpenCode2(format!("An OpenCode V2 upgrade was prepared for this database. Use OpenCode V2 to resume, or review the saved migration state before a deliberate rollback. {}", journal.recovery_details(&path)))));
                }
            }
            return Err(anyhow::Error::new(NeedsOpenCode2(
                "This OpenCode database has begun upgrading to V2. Use OpenCode V2 to continue; downgrading would split its history.".into(),
            )));
        }
        if major == 2 && !migration {
            if let Some(mut journal) = journal {
                cleanup_backup(&path, &mut journal);
            }
        }
        Ok(Self {
            path,
            lock,
            state,
            migration,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn requires_migration(&self) -> bool {
        self.migration
    }

    pub fn prepare_migration(&self) -> Result<Option<PathBuf>> {
        if !self.migration {
            return Ok(None);
        }
        if self.state != DatabaseState::Empty {
            ensure_no_external_users(&self.path)?;
        }
        let expected = referenced_sessions(&self.path)?;
        self.prepare_with_sessions(expected)
    }

    fn prepare_with_sessions(
        &self,
        expected_sessions: BTreeSet<String>,
    ) -> Result<Option<PathBuf>> {
        if let Some(mut journal) = read_journal(&self.path)? {
            let mut backup = journal.backup_path(&self.path);
            if backup.as_ref().is_some_and(|backup| !backup.is_file()) {
                return Err(anyhow!(
                    "The OpenCode migration backup is missing; repair it before retrying. {}",
                    journal.recovery_details(&self.path)
                ));
            }
            if let Some(backup) = &backup {
                check_integrity(backup)?;
            }
            if !journal.expected_sessions.is_empty() {
                let current = open_readonly(&self.path)?;
                for id in &journal.expected_sessions {
                    if !table_has_session(&current, "session", id)?
                        && !table_has_session(&current, "session_v2", id)?
                    {
                        return Err(anyhow!("OpenCode database {} no longer contains saved session {id}; check whether the database was replaced before resuming migration. {}", self.path.display(), journal.recovery_details(&self.path)));
                    }
                }
            }
            if self.state == DatabaseState::V1 {
                backup = self.create_backup()?;
                journal.backup = backup
                    .as_ref()
                    .and_then(|path| path.file_name())
                    .map(PathBuf::from);
                journal.source_state = DatabaseState::V1;
            }
            journal.expected_sessions.extend(expected_sessions);
            journal.completed = false;
            journal.error = None;
            write_journal(&self.path, &journal)?;
            return Ok(backup);
        }
        let backup = self.create_backup()?;
        write_journal(
            &self.path,
            &MigrationJournal {
                source_state: self.state,
                backup: backup
                    .as_ref()
                    .and_then(|backup| backup.file_name())
                    .map(PathBuf::from),
                expected_sessions,
                completed: false,
                error: None,
            },
        )?;
        Ok(backup)
    }

    fn create_backup(&self) -> Result<Option<PathBuf>> {
        let backup = if self.state == DatabaseState::Empty {
            None
        } else {
            let backup = sidecar(
                &self.path,
                &format!(".orx-backup-{}.db", uuid::Uuid::new_v4()),
            );
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let file = options.open(&backup)?;
            open_readonly(&self.path)?.backup(rusqlite::DatabaseName::Main, &backup, None)?;
            check_integrity(&backup)?;
            file.sync_all()?;
            sync_parent(&backup)?;
            Some(backup)
        };
        Ok(backup)
    }

    pub fn complete_migration(&mut self) -> Result<()> {
        if !self.migration {
            return Ok(());
        }
        let mut journal = read_journal(&self.path)?.ok_or_else(|| {
            anyhow!(
                "OpenCode migration was not prepared; journal missing: {}",
                sidecar(&self.path, ".orx-migration.json").display()
            )
        })?;
        if inspect(&self.path)? != DatabaseState::V2Ready {
            return Err(anyhow!(
                "OpenCode has not completed its native V2 migration for {}. {}",
                self.path.display(),
                journal.recovery_details(&self.path)
            ));
        }
        let connection = open_readonly(&self.path)?;
        for id in &journal.expected_sessions {
            if !table_has_session(&connection, "session_v2", id)? {
                let error = format!("OpenCode V2 did not migrate session {id} in {}; continuation is blocked until its history is repaired. {}", self.path.display(), journal.recovery_details(&self.path));
                journal.error = Some(error.clone());
                write_journal(&self.path, &journal)?;
                return Err(anyhow!(error));
            }
        }
        journal.completed = true;
        journal.error = None;
        write_journal(&self.path, &journal)?;
        self.lock.unlock()?;
        self.lock
            .try_lock_shared()
            .map_err(|error| anyhow!("OpenCode database became busy: {error}"))?;
        self.state = DatabaseState::V2Ready;
        self.migration = false;
        cleanup_backup(&self.path, &mut journal);
        Ok(())
    }

    pub fn fail_migration(&self, error: &str) -> Result<()> {
        if let Some(mut journal) = read_journal(&self.path)? {
            journal.error = Some(error.to_string());
            write_journal(&self.path, &journal)?;
        }
        Ok(())
    }
}

fn cleanup_backup(path: &Path, journal: &mut MigrationJournal) {
    if let Some(backup) = journal.backup_path(path) {
        for suffix in ["", "-wal", "-shm"] {
            let file = sidecar(&backup, suffix);
            if let Err(error) = std::fs::remove_file(&file) {
                if error.kind() != std::io::ErrorKind::NotFound {
                    eprintln!("warning: OpenCode migration succeeded but backup file {} could not be removed: {error}", file.display());
                    return;
                }
            }
        }
        journal.backup = None;
        if let Err(error) = write_journal(path, journal) {
            eprintln!("warning: could not record OpenCode backup cleanup: {error}");
        }
    }
}

fn check_integrity(path: &Path) -> Result<()> {
    let result: String =
        open_readonly(path)?.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
    if result != "ok" {
        return Err(anyhow!(
            "OpenCode migration backup {} failed integrity check: {result}",
            path.display()
        ));
    }
    Ok(())
}

fn ensure_no_external_users(database: &Path) -> Result<()> {
    let paths = [
        database.to_path_buf(),
        sidecar(database, "-wal"),
        sidecar(database, "-shm"),
    ];
    #[cfg(unix)]
    {
        let output = system::process::command("lsof")
            .args(["-w", "-nP", "-Fpc", "--"])
            .args(paths.iter().filter(|path| path.exists()))
            .output()
            .map_err(|error| anyhow!("Could not check OpenCode database users with lsof: {error}. Install lsof and retry."))?;
        if !output.status.success()
            && (output.status.code() != Some(1) || !output.stderr.is_empty())
        {
            return Err(anyhow!(
                "Could not check OpenCode database users: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        let own_pid = std::process::id();
        if String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|line| line.strip_prefix('p'))
            .filter_map(|pid| pid.parse::<u32>().ok())
            .any(|pid| pid != own_pid)
        {
            return Err(anyhow!("OpenCode database is open in another process. Close other OpenCode processes and retry."));
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        for path in paths.iter().filter(|path| path.exists()) {
            OpenOptions::new().read(true).write(true).share_mode(0).open(path)
                .map_err(|error| anyhow!("OpenCode database is open in another process. Close other OpenCode processes and retry: {error}"))?;
        }
    }
    Ok(())
}

type SessionSource = Box<dyn Fn() -> Result<Vec<String>> + Send + Sync>;

static CHAT_SESSIONS: OnceLock<SessionSource> = OnceLock::new();

pub fn provide_chat_sessions(source: impl Fn() -> Result<Vec<String>> + Send + Sync + 'static) {
    if CHAT_SESSIONS.set(Box::new(source)).is_err() {
        eprintln!("orx up: OpenCode chat sessions were already provided");
    }
}

fn referenced_sessions(database: &Path) -> Result<BTreeSet<String>> {
    let mut ids = BTreeSet::new();
    if inspect(database)? == DatabaseState::Empty {
        return Ok(ids);
    }
    let source = CHAT_SESSIONS.get().ok_or_else(|| {
        anyhow!(
            "OpenResearch cannot upgrade OpenCode database {} before its chats are loaded; retry once `orx up` has started",
            database.display()
        )
    })?;
    let connection = open_readonly(database)?;
    for id in source()? {
        if table_has_session(&connection, "session", &id)?
            || table_has_session(&connection, "session_v2", &id)?
        {
            ids.insert(id);
        }
    }
    Ok(ids)
}
