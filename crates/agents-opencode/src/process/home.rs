use std::path::{Path, PathBuf};

use super::database;
use crate::process::native::opencode_db;
use agents_shared::agent_home::{same_home, AgentHome, NativeSessionLocation};
use system::error::Result;

pub fn opencode_session(native_id: &str) -> Result<Option<NativeSessionLocation>> {
    let isolated = opencode_db(AgentHome::Isolated);
    let personal = opencode_db(AgentHome::Personal);
    for (agent_home, db) in [
        (AgentHome::Isolated, isolated.clone()),
        (AgentHome::Personal, personal),
    ] {
        if agent_home == AgentHome::Personal && db == isolated {
            continue;
        }
        let found = opencode_has_session(&db, native_id)?;
        if found {
            return Ok(Some(NativeSessionLocation {
                agent_home,
                path: db,
            }));
        }
    }
    Ok(None)
}

pub struct OpenCodeRelocation {
    database: PathBuf,
    sessions: Vec<(String, String)>,
    v2_sessions: Vec<(String, String)>,
    projects: Vec<(String, String)>,
}

impl OpenCodeRelocation {
    pub fn apply(self) -> Result<()> {
        let mut connection = rusqlite::Connection::open_with_flags(
            &self.database,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
        )?;
        connection.busy_timeout(std::time::Duration::from_secs(5))?;
        let transaction = connection.transaction()?;
        for (table, column, paths) in [
            ("session", "directory", self.sessions),
            ("session_v2", "directory", self.v2_sessions),
            ("project", "worktree", self.projects),
        ] {
            for (old, new) in paths {
                transaction.execute(
                    &format!("UPDATE {table} SET {column} = ?2 WHERE {column} = ?1"),
                    rusqlite::params![old, new],
                )?;
            }
        }
        transaction.commit()?;
        Ok(())
    }
}

pub fn opencode_relocation(
    database: &Path,
    relocate: impl Fn(&Path) -> PathBuf,
) -> Result<Option<OpenCodeRelocation>> {
    if !database.is_file() {
        return Ok(None);
    }
    let connection = rusqlite::Connection::open_with_flags(
        database,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    let mut changes = OpenCodeRelocation {
        database: database.to_path_buf(),
        sessions: Vec::new(),
        v2_sessions: Vec::new(),
        projects: Vec::new(),
    };
    for (table, column, paths) in [
        ("session", "directory", &mut changes.sessions),
        ("session_v2", "directory", &mut changes.v2_sessions),
        ("project", "worktree", &mut changes.projects),
    ] {
        let exists: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2)",
            rusqlite::params![table, column],
            |row| row.get(0),
        )?;
        if !exists {
            continue;
        }
        let mut query = connection.prepare(&format!("SELECT DISTINCT {column} FROM {table}"))?;
        for path in query.query_map([], |row| row.get::<_, String>(0))? {
            let old = path?;
            let new = relocate(Path::new(&old));
            if new != Path::new(&old) {
                paths.push((old, new.to_string_lossy().into_owned()));
            }
        }
    }
    Ok((!changes.sessions.is_empty()
        || !changes.v2_sessions.is_empty()
        || !changes.projects.is_empty())
    .then_some(changes))
}

pub fn opencode_has_session(db: &Path, native_id: &str) -> Result<bool> {
    database::has_session(db, native_id)
}

pub fn delete_opencode_sessions(
    ids: &std::collections::BTreeSet<String>,
    retained: &std::collections::BTreeSet<String>,
) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let isolated = opencode_db(AgentHome::Isolated);
    let personal = opencode_db(AgentHome::Personal);
    database::delete_sessions(&[isolated, personal], ids, retained)
}

pub fn sweep_opencode(
    agents: &Path,
    referenced: &std::collections::HashSet<String>,
    settle: std::time::Duration,
) -> Result<()> {
    let database = agents.join("opencode/opencode.db");
    if same_home(&database, &opencode_db(AgentHome::Personal)) {
        return Ok(());
    }
    let orphans = database::stale_root_sessions(&database, settle)?
        .into_iter()
        .filter(|id| !referenced.contains(id))
        .collect::<std::collections::BTreeSet<_>>();
    if !orphans.is_empty() {
        let retained = referenced.iter().cloned().collect();
        let purged =
            database::delete_sessions(std::slice::from_ref(&database), &orphans, &retained);
        if let Err(error) = purged {
            if error.downcast_ref::<database::DatabaseBusy>().is_none() {
                return Err(error);
            }
        }
    }
    database::compact(&database)
}

pub fn prepare_opencode(agent_home: AgentHome) -> Result<PathBuf> {
    let db = opencode_db(agent_home);
    if let Some(parent) = db.parent() {
        std::fs::create_dir_all(parent)?;
    }
    Ok(db)
}
