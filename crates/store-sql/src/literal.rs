use diesel::expression::Expression;
use diesel::query_builder::{AstPass, QueryFragment};
use diesel::sql_types::{Bool, Text};
use diesel::sqlite::Sqlite;
use diesel::QueryResult;

use crate::{fragment, Fragment};

struct Literal(&'static str);

impl Expression for Literal {
    type SqlType = Text;
}

impl QueryFragment<Sqlite> for Literal {
    fn walk_ast<'b>(&'b self, mut out: AstPass<'_, 'b, Sqlite>) -> QueryResult<()> {
        out.push_sql("'");
        out.push_sql(self.0);
        out.push_sql("'");
        Ok(())
    }
}

pub fn literal(text: &'static str) -> Fragment<Text> {
    assert!(!text.contains('\''), "a text literal cannot hold a quote");
    fragment(Literal(text))
}

struct NoneOf {
    text: Fragment<Text>,
    values: Vec<Fragment<Text>>,
}

impl Expression for NoneOf {
    type SqlType = Bool;
}

impl QueryFragment<Sqlite> for NoneOf {
    fn walk_ast<'b>(&'b self, mut out: AstPass<'_, 'b, Sqlite>) -> QueryResult<()> {
        out.push_sql("(");
        self.text.walk_ast(out.reborrow())?;
        out.push_sql(" NOT IN (");
        for (i, value) in self.values.iter().enumerate() {
            if i > 0 {
                out.push_sql(", ");
            }
            value.walk_ast(out.reborrow())?;
        }
        out.push_sql("))");
        Ok(())
    }
}

pub fn none_of(text: Fragment<Text>, values: &[&'static str]) -> Fragment<Bool> {
    fragment(NoneOf {
        text,
        values: values.iter().map(|value| literal(value)).collect(),
    })
}
