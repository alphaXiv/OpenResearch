use std::marker::PhantomData;
use std::sync::Arc;

use diesel::expression::{is_aggregate, AppearsOnTable, Expression, SelectableExpression};
use diesel::expression::{TypedExpressionType, ValidGrouping};
use diesel::query_builder::{AstPass, QueryFragment, QueryId};
use diesel::sql_types::{SqlType, Text};
use diesel::sqlite::Sqlite;
use diesel::{IntoSql, QueryResult};

pub struct Fragment<ST> {
    sql: Arc<dyn QueryFragment<Sqlite> + Send + Sync>,
    sql_type: PhantomData<fn() -> ST>,
}

impl<ST> Clone for Fragment<ST> {
    fn clone(&self) -> Self {
        Self {
            sql: Arc::clone(&self.sql),
            sql_type: PhantomData,
        }
    }
}

pub fn fragment<E>(expression: E) -> Fragment<E::SqlType>
where
    E: Expression + QueryFragment<Sqlite> + Send + Sync + 'static,
{
    Fragment {
        sql: Arc::new(expression),
        sql_type: PhantomData,
    }
}

impl<ST: SqlType + TypedExpressionType> Expression for Fragment<ST> {
    type SqlType = ST;
}

impl<ST, QS> AppearsOnTable<QS> for Fragment<ST> where Self: Expression {}

impl<ST, QS> SelectableExpression<QS> for Fragment<ST> where Self: AppearsOnTable<QS> {}

impl<ST, GB> ValidGrouping<GB> for Fragment<ST> {
    type IsAggregate = is_aggregate::No;
}

impl<ST> QueryId for Fragment<ST> {
    type QueryId = ();
    const HAS_STATIC_QUERY_ID: bool = false;
}

impl<ST> QueryFragment<Sqlite> for Fragment<ST> {
    fn walk_ast<'b>(&'b self, pass: AstPass<'_, 'b, Sqlite>) -> QueryResult<()> {
        self.sql.walk_ast(pass)
    }
}

pub fn bound_text(value: &str) -> Fragment<Text> {
    fragment(value.to_owned().into_sql::<Text>())
}
