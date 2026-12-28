use std::time::Duration;

use diesel::connection::{AnsiTransactionManager, SimpleConnection};
use diesel::dsl::sql;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Text};

pub fn change_counts(conn: &mut SqliteConnection) -> QueryResult<(i64, i64)> {
    diesel::select(sql::<(BigInt, BigInt)>(
        "data_version, total_changes() FROM pragma_data_version",
    ))
    .get_result(conn)
}

pub fn configure(conn: &mut SqliteConnection, busy_timeout: Duration) -> QueryResult<()> {
    conn.batch_execute(&format!(
        "PRAGMA busy_timeout = {}; PRAGMA foreign_keys = ON; PRAGMA fullfsync = ON;",
        busy_timeout.as_millis()
    ))
}

pub fn use_wal(conn: &mut SqliteConnection) -> QueryResult<()> {
    conn.batch_execute("PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL")
}

pub fn skip_flush(conn: &mut SqliteConnection) -> QueryResult<()> {
    conn.batch_execute("PRAGMA synchronous = NORMAL; PRAGMA wal_autocheckpoint = 16000")
}

pub fn restore_flush(conn: &mut SqliteConnection) -> QueryResult<()> {
    conn.batch_execute("PRAGMA synchronous = FULL; PRAGMA wal_autocheckpoint = 1000")
}

pub fn checkpoint(conn: &mut SqliteConnection) -> QueryResult<()> {
    conn.batch_execute("PRAGMA wal_checkpoint(TRUNCATE)")
}

pub fn begin_immediate(conn: &mut SqliteConnection) -> QueryResult<()> {
    AnsiTransactionManager::begin_transaction_sql(conn, "BEGIN IMMEDIATE")
}

pub fn applied_migrations(conn: &mut SqliteConnection) -> QueryResult<Option<Vec<String>>> {
    let tracked: bool = diesel::select(sql::<Bool>(
        "EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' \
         AND name = '__diesel_schema_migrations')",
    ))
    .get_result(conn)?;
    if !tracked {
        return Ok(None);
    }
    diesel::select(sql::<Text>(
        "version FROM __diesel_schema_migrations ORDER BY version",
    ))
    .load::<String>(conn)
    .map(Some)
}
