use diesel::deserialize::{self, FromSql, FromSqlRow};
use diesel::prelude::QueryableByName;
use diesel::sql_types::{Bool, Jsonb, Nullable, Text};
use diesel::sqlite::{Sqlite, SqliteValue};
use serde::de::DeserializeOwned;
use serde_json::Value;

#[derive(FromSqlRow)]
pub struct Lossy<T>(pub(crate) T);

impl<T: DeserializeOwned + Default> FromSql<Jsonb, Sqlite> for Lossy<T> {
    fn from_sql(value: SqliteValue<'_, '_, '_>) -> deserialize::Result<Self> {
        <Self as FromSql<Nullable<Jsonb>, Sqlite>>::from_nullable_sql(Some(value))
    }
}

impl<T: DeserializeOwned + Default> FromSql<Nullable<Jsonb>, Sqlite> for Lossy<T> {
    fn from_sql(value: SqliteValue<'_, '_, '_>) -> deserialize::Result<Self> {
        <Self as FromSql<Nullable<Jsonb>, Sqlite>>::from_nullable_sql(Some(value))
    }

    fn from_nullable_sql(value: Option<SqliteValue<'_, '_, '_>>) -> deserialize::Result<Self> {
        let json: Option<Value> = FromSql::<Nullable<Jsonb>, Sqlite>::from_nullable_sql(value)?;
        Ok(Self(
            json.and_then(|json| serde_json::from_value(json).ok())
                .unwrap_or_default(),
        ))
    }
}

impl From<Lossy<Value>> for Value {
    fn from(json: Lossy<Value>) -> Self {
        json.0
    }
}

#[derive(QueryableByName)]
pub(super) struct ChatIdRow {
    #[diesel(sql_type = Text)]
    pub(super) id: String,
}

#[derive(QueryableByName)]
pub(super) struct Exists {
    #[diesel(sql_type = Bool)]
    pub(super) found: bool,
}
