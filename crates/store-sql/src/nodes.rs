use std::marker::PhantomData;

use diesel::backend::Backend;
use diesel::expression::{
    is_aggregate, AppearsOnTable, Expression, MixedAggregates, SelectableExpression, ValidGrouping,
};
use diesel::query_builder::{AstPass, QueryFragment, QueryId};
use diesel::query_source::{Alias, AliasSource, AppearsInFromClause, Once, Table};
use diesel::result::QueryResult;
use diesel::sql_types::{BigInt, Bool, Text};
use diesel::sqlite::Sqlite;

#[derive(Debug, Clone, Copy, QueryId)]
pub struct Rowid<T>(T);

pub fn rowid<T: Table>(table: T) -> Rowid<T> {
    Rowid(table)
}

impl<T> Expression for Rowid<T> {
    type SqlType = BigInt;
}

impl<T, QS> AppearsOnTable<QS> for Rowid<T> where QS: AppearsInFromClause<T, Count = Once> {}

impl<T, QS> SelectableExpression<QS> for Rowid<T> where QS: AppearsInFromClause<T, Count = Once> {}

impl<T, GB> ValidGrouping<GB> for Rowid<T> {
    type IsAggregate = is_aggregate::No;
}

impl<T> QueryFragment<Sqlite> for Rowid<T>
where
    T: Table + QueryFragment<Sqlite>,
{
    fn walk_ast<'b>(&'b self, mut out: AstPass<'_, 'b, Sqlite>) -> QueryResult<()> {
        self.0.walk_ast(out.reborrow())?;
        out.push_sql(".rowid");
        Ok(())
    }
}

#[derive(Debug, Clone, Copy)]
pub struct AliasRowid<S>(PhantomData<S>);

impl<S: 'static> QueryId for AliasRowid<S> {
    type QueryId = Self;

    const HAS_STATIC_QUERY_ID: bool = true;
}

pub fn alias_rowid<S: AliasSource>(_alias: Alias<S>) -> AliasRowid<S> {
    AliasRowid(PhantomData)
}

impl<S> Expression for AliasRowid<S> {
    type SqlType = BigInt;
}

impl<S, QS> AppearsOnTable<QS> for AliasRowid<S> where
    QS: AppearsInFromClause<Alias<S>, Count = Once>
{
}

impl<S, QS> SelectableExpression<QS> for AliasRowid<S> where
    QS: AppearsInFromClause<Alias<S>, Count = Once>
{
}

impl<S, GB> ValidGrouping<GB> for AliasRowid<S> {
    type IsAggregate = is_aggregate::No;
}

impl<S: AliasSource> QueryFragment<Sqlite> for AliasRowid<S> {
    fn walk_ast<'b>(&'b self, mut out: AstPass<'_, 'b, Sqlite>) -> QueryResult<()> {
        out.push_identifier(S::NAME)?;
        out.push_sql(".rowid");
        Ok(())
    }
}

pub trait RowOperator: QueryId + Default {
    const SQL: &'static str;
}

macro_rules! row_operator {
    ($name:ident, $sql:literal, $fn:ident) => {
        #[derive(Debug, Clone, Copy, Default, QueryId)]
        pub struct $name;

        impl RowOperator for $name {
            const SQL: &'static str = $sql;
        }

        pub fn $fn<L, R>(left: L, right: R) -> RowCompare<L, R, $name> {
            RowCompare {
                left,
                right,
                op: PhantomData,
            }
        }
    };
}

row_operator!(RowLt, " < ", row_lt);
row_operator!(RowGt, " > ", row_gt);
row_operator!(RowLe, " <= ", row_le);
row_operator!(RowEq, " = ", row_eq);

#[derive(Debug, Clone, Copy, QueryId)]
pub struct RowCompare<L, R, Op> {
    left: L,
    right: R,
    op: PhantomData<Op>,
}

impl<L, R, Op> Expression for RowCompare<L, R, Op> {
    type SqlType = Bool;
}

impl<L, R, Op, QS> AppearsOnTable<QS> for RowCompare<L, R, Op>
where
    L: AppearsOnTable<QS>,
    R: AppearsOnTable<QS>,
{
}

impl<L, R, Op, QS> SelectableExpression<QS> for RowCompare<L, R, Op>
where
    L: SelectableExpression<QS>,
    R: SelectableExpression<QS>,
{
}

impl<L, R, Op, GB> ValidGrouping<GB> for RowCompare<L, R, Op>
where
    L: ValidGrouping<GB>,
    R: ValidGrouping<GB>,
    L::IsAggregate: MixedAggregates<R::IsAggregate>,
{
    type IsAggregate = <L::IsAggregate as MixedAggregates<R::IsAggregate>>::Output;
}

impl<L, R, Op, DB> QueryFragment<DB> for RowCompare<L, R, Op>
where
    DB: Backend,
    L: QueryFragment<DB>,
    R: QueryFragment<DB>,
    Op: RowOperator,
{
    fn walk_ast<'b>(&'b self, mut out: AstPass<'_, 'b, DB>) -> QueryResult<()> {
        out.push_sql("(");
        self.left.walk_ast(out.reborrow())?;
        out.push_sql(")");
        out.push_sql(Op::SQL);
        out.push_sql("(");
        self.right.walk_ast(out.reborrow())?;
        out.push_sql(")");
        Ok(())
    }
}

#[derive(Debug, Clone, QueryId)]
pub struct HasPrefix<E> {
    expr: E,
    prefix: String,
}

pub fn has_prefix<E>(expr: E, prefix: &str) -> HasPrefix<E>
where
    E: Expression<SqlType = Text>,
{
    HasPrefix {
        expr,
        prefix: prefix.to_owned(),
    }
}

impl<E> Expression for HasPrefix<E> {
    type SqlType = Bool;
}

impl<E: AppearsOnTable<QS>, QS> AppearsOnTable<QS> for HasPrefix<E> {}

impl<E: SelectableExpression<QS>, QS> SelectableExpression<QS> for HasPrefix<E> {}

impl<E: ValidGrouping<GB>, GB> ValidGrouping<GB> for HasPrefix<E> {
    type IsAggregate = E::IsAggregate;
}

impl<E: QueryFragment<Sqlite>> QueryFragment<Sqlite> for HasPrefix<E> {
    fn walk_ast<'b>(&'b self, mut out: AstPass<'_, 'b, Sqlite>) -> QueryResult<()> {
        out.push_sql("substr(");
        self.expr.walk_ast(out.reborrow())?;
        out.push_sql(", 1, length(");
        out.push_bind_param::<Text, _>(&self.prefix)?;
        out.push_sql(")) = ");
        out.push_bind_param::<Text, _>(&self.prefix)?;
        Ok(())
    }
}

#[derive(Debug, Clone, QueryId)]
pub struct AfterPrefix<E> {
    expr: E,
    prefix: String,
}

pub fn after_prefix<E>(expr: E, prefix: &str) -> AfterPrefix<E>
where
    E: Expression<SqlType = Text>,
{
    AfterPrefix {
        expr,
        prefix: prefix.to_owned(),
    }
}

impl<E> Expression for AfterPrefix<E> {
    type SqlType = Text;
}

impl<E: AppearsOnTable<QS>, QS> AppearsOnTable<QS> for AfterPrefix<E> {}

impl<E: SelectableExpression<QS>, QS> SelectableExpression<QS> for AfterPrefix<E> {}

impl<E: ValidGrouping<GB>, GB> ValidGrouping<GB> for AfterPrefix<E> {
    type IsAggregate = E::IsAggregate;
}

impl<E: QueryFragment<Sqlite>> QueryFragment<Sqlite> for AfterPrefix<E> {
    fn walk_ast<'b>(&'b self, mut out: AstPass<'_, 'b, Sqlite>) -> QueryResult<()> {
        out.push_sql("substr(");
        self.expr.walk_ast(out.reborrow())?;
        out.push_sql(", length(");
        out.push_bind_param::<Text, _>(&self.prefix)?;
        out.push_sql(") + 1)");
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, QueryId)]
pub struct Literal<ST> {
    sql: &'static str,
    quoted: bool,
    kind: PhantomData<ST>,
}

pub fn text_literal(text: &'static str) -> Literal<Text> {
    assert!(!text.contains('\''), "a text literal cannot hold a quote");
    Literal {
        sql: text,
        quoted: true,
        kind: PhantomData,
    }
}

pub fn integer_literal(value: u8) -> Literal<diesel::sql_types::Integer> {
    const DIGITS: [&str; 10] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];
    Literal {
        sql: DIGITS[usize::from(value)],
        quoted: false,
        kind: PhantomData,
    }
}

impl<ST: diesel::sql_types::SingleValue> Expression for Literal<ST> {
    type SqlType = ST;
}

impl<ST, QS> AppearsOnTable<QS> for Literal<ST> where Literal<ST>: Expression {}

impl<ST, QS> SelectableExpression<QS> for Literal<ST> where Literal<ST>: Expression {}

impl<ST, GB> ValidGrouping<GB> for Literal<ST> {
    type IsAggregate = is_aggregate::Never;
}

impl<ST> QueryFragment<Sqlite> for Literal<ST> {
    fn walk_ast<'b>(&'b self, mut out: AstPass<'_, 'b, Sqlite>) -> QueryResult<()> {
        if self.quoted {
            out.push_sql("'");
            out.push_sql(self.sql);
            out.push_sql("'");
        } else {
            out.push_sql(self.sql);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, QueryId)]
pub struct FtsMatch<T> {
    table: T,
    query: String,
}

pub fn fts_match<T: Table>(table: T, query: &str) -> FtsMatch<T> {
    FtsMatch {
        table,
        query: query.to_owned(),
    }
}

impl<T> Expression for FtsMatch<T> {
    type SqlType = Bool;
}

impl<T, QS> AppearsOnTable<QS> for FtsMatch<T> where QS: AppearsInFromClause<T, Count = Once> {}

impl<T, QS> SelectableExpression<QS> for FtsMatch<T> where QS: AppearsInFromClause<T, Count = Once> {}

impl<T, GB> ValidGrouping<GB> for FtsMatch<T> {
    type IsAggregate = is_aggregate::Never;
}

impl<T: QueryFragment<Sqlite>> QueryFragment<Sqlite> for FtsMatch<T> {
    fn walk_ast<'b>(&'b self, mut out: AstPass<'_, 'b, Sqlite>) -> QueryResult<()> {
        self.table.walk_ast(out.reborrow())?;
        out.push_sql(" MATCH ");
        out.push_bind_param::<Text, _>(&self.query)?;
        Ok(())
    }
}

diesel::infix_operator!(ShiftLeft, " << ", BigInt, backend: Sqlite);

pub fn shift_left<L, R>(left: L, right: R) -> ShiftLeft<L, R::Expression>
where
    L: Expression<SqlType = BigInt>,
    R: diesel::expression::AsExpression<BigInt>,
{
    ShiftLeft::new(left, right.as_expression())
}
