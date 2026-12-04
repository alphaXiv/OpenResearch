use diesel::deserialize::{self, FromSql, FromSqlRow};
use diesel::sql_types::{Jsonb, Nullable};
use diesel::sqlite::{Sqlite, SqliteValue};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::error::{Context, Result};

pub(crate) fn jsonb(text: &str) -> Result<Value> {
    serde_json::from_str(text).context("internal: the store was handed malformed JSON")
}

pub(crate) fn jsonb_opt(text: Option<&str>) -> Result<Option<Value>> {
    text.map(jsonb).transpose()
}

pub(crate) fn json_text(value: Option<Value>) -> Option<String> {
    value.map(|value| value.to_string())
}

#[derive(FromSqlRow)]
pub struct JsonText<T>(T);

impl FromSql<Jsonb, Sqlite> for JsonText<String> {
    fn from_sql(value: SqliteValue<'_, '_, '_>) -> deserialize::Result<Self> {
        Ok(Self(
            <Value as FromSql<Jsonb, Sqlite>>::from_sql(value)?.to_string(),
        ))
    }
}

impl FromSql<Nullable<Jsonb>, Sqlite> for JsonText<Option<String>> {
    fn from_sql(value: SqliteValue<'_, '_, '_>) -> deserialize::Result<Self> {
        <Self as FromSql<Nullable<Jsonb>, Sqlite>>::from_nullable_sql(Some(value))
    }

    fn from_nullable_sql(value: Option<SqliteValue<'_, '_, '_>>) -> deserialize::Result<Self> {
        Ok(Self(json_text(
            FromSql::<Nullable<Jsonb>, Sqlite>::from_nullable_sql(value)?,
        )))
    }
}

impl From<JsonText<String>> for String {
    fn from(json: JsonText<String>) -> Self {
        json.0
    }
}

impl From<JsonText<Option<String>>> for Option<String> {
    fn from(json: JsonText<Option<String>>) -> Self {
        json.0
    }
}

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
