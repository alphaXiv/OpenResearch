use std::marker::PhantomData;

use diesel::query_builder::{AstPass, Query, QueryFragment, QueryId};
use diesel::query_dsl::RunQueryDsl;
use diesel::result::QueryResult;
use diesel::sql_types::{BigInt, Text};
use diesel::sqlite::Sqlite;
use diesel::Column;

pub struct Ancestors<Id: Column, Parent, Scope = Id> {
    table: Id::Table,
    columns: PhantomData<(Id, Parent, Scope)>,
    start: String,
    parent_row_required: bool,
    scope: Option<String>,
}

pub fn ancestors<Id, Parent>(
    _id: Id,
    _parent: Parent,
    start: &str,
    parent_row_required: bool,
) -> Ancestors<Id, Parent>
where
    Id: Column,
    Id::Table: Default,
    Parent: Column<Table = Id::Table>,
{
    Ancestors {
        table: Id::Table::default(),
        columns: PhantomData,
        start: start.to_owned(),
        parent_row_required,
        scope: None,
    }
}

pub fn ancestors_within<Id, Parent, Scope>(
    _id: Id,
    _parent: Parent,
    _scope: Scope,
    start: &str,
    within: &str,
) -> Ancestors<Id, Parent, Scope>
where
    Id: Column,
    Id::Table: Default,
    Parent: Column<Table = Id::Table>,
    Scope: Column<Table = Id::Table>,
{
    Ancestors {
        table: Id::Table::default(),
        columns: PhantomData,
        start: start.to_owned(),
        parent_row_required: false,
        scope: Some(within.to_owned()),
    }
}

impl<Id: Column, Parent, Scope> QueryId for Ancestors<Id, Parent, Scope> {
    type QueryId = ();
    const HAS_STATIC_QUERY_ID: bool = false;
}

impl<Id: Column, Parent, Scope> Query for Ancestors<Id, Parent, Scope> {
    type SqlType = (Text, BigInt);
}

impl<Id: Column, Parent, Scope, Conn> RunQueryDsl<Conn> for Ancestors<Id, Parent, Scope> {}

impl<Id, Parent, Scope> QueryFragment<Sqlite> for Ancestors<Id, Parent, Scope>
where
    Id: Column,
    Id::Table: QueryFragment<Sqlite>,
    Parent: Column,
    Scope: Column,
{
    fn walk_ast<'b>(&'b self, mut out: AstPass<'_, 'b, Sqlite>) -> QueryResult<()> {
        out.unsafe_to_cache_prepared();
        out.push_sql("WITH RECURSIVE chain(id, depth) AS (SELECT ");
        out.push_bind_param::<Text, _>(&self.start)?;
        out.push_sql(", 0 UNION ALL SELECT step.");
        out.push_identifier(Parent::NAME)?;
        out.push_sql(", chain.depth + 1 FROM chain JOIN ");
        self.table.walk_ast(out.reborrow())?;
        out.push_sql(" step ON step.");
        out.push_identifier(Id::NAME)?;
        out.push_sql(" = chain.id AND step.");
        out.push_identifier(Parent::NAME)?;
        out.push_sql(" IS NOT NULL");
        if let Some(scope) = &self.scope {
            out.push_sql(" AND step.");
            out.push_identifier(Scope::NAME)?;
            out.push_sql(" = ");
            out.push_bind_param::<Text, _>(scope)?;
        }
        if self.parent_row_required {
            out.push_sql(" AND EXISTS (SELECT 1 FROM ");
            self.table.walk_ast(out.reborrow())?;
            out.push_sql(" up WHERE up.");
            out.push_identifier(Id::NAME)?;
            out.push_sql(" = step.");
            out.push_identifier(Parent::NAME)?;
            out.push_sql(")");
        }
        out.push_sql(") SELECT id, depth FROM chain");
        Ok(())
    }
}

#[derive(diesel::QueryableByName)]
pub struct ChatAncestor {
    #[diesel(sql_type = Text)]
    pub id: String,
    #[diesel(sql_type = diesel::sql_types::Nullable<Text>)]
    pub parent_id: Option<String>,
    #[diesel(sql_type = Text)]
    pub role: String,
}

pub fn chat_ancestor_page(
    conn: &mut diesel::SqliteConnection,
    session: &str,
    leaf: &str,
    limit: i64,
) -> QueryResult<Vec<ChatAncestor>> {
    diesel::sql_query(
        "WITH RECURSIVE chain(id, parent_id, role, depth) AS (
            SELECT id, parent_id, role, 0 FROM chat_messages
            WHERE id = ? AND session_id = ?
            UNION ALL
            SELECT m.id, m.parent_id, m.role, chain.depth + 1
            FROM chain JOIN chat_messages m ON m.id = chain.parent_id
            WHERE m.session_id = ? LIMIT ?
        )
        SELECT id, parent_id, role FROM chain ORDER BY depth",
    )
    .bind::<Text, _>(leaf)
    .bind::<Text, _>(session)
    .bind::<Text, _>(session)
    .bind::<BigInt, _>(limit)
    .load(conn)
}

pub fn native_ancestor_page<T: diesel::QueryableByName<Sqlite> + 'static>(
    conn: &mut diesel::SqliteConnection,
    session: &str,
    leaf: &str,
    tool: Option<&str>,
    limit: i64,
) -> QueryResult<Vec<T>> {
    use diesel::sql_types::Nullable;
    diesel::sql_query(
        "WITH RECURSIVE chain(id, parent_id, role, base_native_session_id,
             result_native_session_id, result_native_message_id, native_harness, possible, depth) AS (
            SELECT NULL, ?, NULL, NULL, NULL, NULL, NULL, 0, 0
            UNION ALL
            SELECT m.id, m.parent_id, m.role, m.base_native_session_id,
                   m.result_native_session_id, m.result_native_message_id, m.native_harness,
                   CASE WHEN ? IS NULL THEN 0 ELSE json_array_length(m.parts_json) <> 1
                        OR json_extract(m.parts_json, '$[0].tool') IS ? END, chain.depth + 1
            FROM chain JOIN chat_messages m ON m.id = chain.parent_id
            WHERE m.session_id = ? AND chain.depth < ?
        )
        SELECT * FROM chain WHERE depth > 0 ORDER BY depth",
    )
    .bind::<Text, _>(leaf)
    .bind::<Nullable<Text>, _>(tool)
    .bind::<Nullable<Text>, _>(tool)
    .bind::<Text, _>(session)
    .bind::<BigInt, _>(limit)
    .load(conn)
}
