use diesel::deserialize::{self, FromSql, FromSqlRow};
use diesel::sql_types::{Jsonb, Nullable};
use diesel::sqlite::{Sqlite, SqliteValue};
use serde::de::DeserializeOwned;
use serde_json::Value;

#[derive(FromSqlRow)]
pub struct Lossy<T>(pub T);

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
            json.and_then(|json| {
                serde_json::from_value(json)
                    .inspect_err(|error| {
                        eprintln!("orx: ignoring an unreadable saved setting: {error}")
                    })
                    .ok()
            })
            .unwrap_or_default(),
        ))
    }
}

impl From<Lossy<Value>> for Value {
    fn from(json: Lossy<Value>) -> Self {
        json.0
    }
}

impl<T> From<Lossy<Self>> for Option<T> {
    fn from(json: Lossy<Self>) -> Self {
        json.0
    }
}

impl<T> From<Lossy<Self>> for Vec<T> {
    fn from(json: Lossy<Self>) -> Self {
        json.0
    }
}

impl<K, V> From<Lossy<Self>> for std::collections::BTreeMap<K, V> {
    fn from(json: Lossy<Self>) -> Self {
        json.0
    }
}

#[macro_export]
macro_rules! mirror_rows {
    ($row:ty, $domain:ty, [$($field:ident),* $(,)?]) => {
        impl From<$row> for $domain {
            fn from(row: $row) -> Self {
                Self { $($field: row.$field),* }
            }
        }

        impl From<&$domain> for $row {
            fn from(domain: &$domain) -> Self {
                let domain = domain.clone();
                Self { $($field: domain.$field),* }
            }
        }
    };
}
