use diesel::dsl::sql;
use diesel::prelude::*;
use diesel::sql_types::{Bool, Text};

use crate::applied_migrations;

pub fn uninitialized(conn: &mut SqliteConnection) -> QueryResult<bool> {
    let empty: bool = diesel::select(sql::<Bool>(
        "NOT EXISTS (SELECT 1 FROM sqlite_master WHERE tbl_name <> '__diesel_schema_migrations')",
    ))
    .get_result(conn)?;
    Ok(empty && applied_migrations(conn)?.is_none_or(|applied| applied.is_empty()))
}

pub fn project_folders(conn: &mut SqliteConnection) -> QueryResult<Vec<String>> {
    diesel::select(sql::<Text>("repo_path FROM local_projects")).load(conn)
}

pub fn native_session_ids(conn: &mut SqliteConnection, harness: &str) -> QueryResult<Vec<String>> {
    let moved: bool = diesel::select(sql::<Bool>(
        "EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'turn_sessions')",
    ))
    .get_result(conn)?;
    let query = if moved {
        "t.native_session_id FROM chat_sessions c JOIN turn_sessions t ON t.session_id = c.id \
         WHERE c.harness = "
    } else {
        "native_session_id FROM chat_sessions WHERE native_session_id IS NOT NULL AND harness = "
    };
    let filter = if moved {
        " AND t.native_session_id IS NOT NULL"
    } else {
        ""
    };
    diesel::select(sql::<Text>(query).bind::<Text, _>(harness).sql(filter)).load(conn)
}
