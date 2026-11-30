//! Typed reads of JSON the engine holds as a `serde_json::Value`: each key is spelled once, on
//! the struct that names it, and reads as tolerantly as `value["key"].as_str()` did.

use serde::de::{Deserialize, DeserializeOwned, Deserializer, IgnoredAny, MapAccess, SeqAccess};
use serde_json::Value;

use crate::store::LaunchSpec;

/// `value` as `T`. Every field of `T` is [`lenient`], [`lenient_str`], [`nested`] or a `Value`,
/// so an object always reads; a value that is not an object has none of the fields.
pub(crate) fn fields<'de, T: Deserialize<'de> + Default>(value: &'de Value) -> T {
    if !value.is_object() {
        return T::default();
    }
    T::deserialize(value).unwrap_or_default()
}

/// A field that is `None` when it is absent, null or of another type.
pub(crate) fn lenient<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    Ok(serde_json::from_value(Value::deserialize(deserializer)?).ok())
}

/// [`lenient`] for text borrowed from the `Value` it is read from.
pub(crate) fn lenient_str<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<&'de str>, D::Error> {
    struct Text;
    impl<'de> serde::de::Visitor<'de> for Text {
        type Value = Option<&'de str>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("any value")
        }
        fn visit_borrowed_str<E>(self, text: &'de str) -> Result<Self::Value, E> {
            Ok(Some(text))
        }
        fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_unit<E>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            while seq.next_element::<IgnoredAny>()?.is_some() {}
            Ok(None)
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
            Ok(None)
        }
    }
    deserializer.deserialize_any(Text)
}

/// A field that holds an object of its own, read as [`fields`] reads one.
pub(crate) fn nested<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned + Default,
{
    Ok(fields(&Value::deserialize(deserializer)?))
}

/// The launch options the engine itself reads.
#[derive(Default, serde::Deserialize)]
#[serde(default)]
pub(crate) struct LaunchOptions {
    #[serde(deserialize_with = "lenient")]
    pub root: Option<String>,
    #[serde(deserialize_with = "lenient")]
    pub context: Option<String>,
    #[serde(deserialize_with = "lenient")]
    pub flavor: Option<String>,
    #[serde(deserialize_with = "lenient")]
    pub disk_gb: Option<i64>,
    #[serde(deserialize_with = "lenient")]
    pub provider: Option<String>,
    #[serde(deserialize_with = "lenient")]
    pub timeout_seconds: Option<u64>,
}

impl LaunchOptions {
    pub(crate) fn of(launch: &LaunchSpec) -> Self {
        fields(&launch.options)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[derive(Default, serde::Deserialize)]
    #[serde(default, rename_all = "camelCase")]
    struct Outer {
        #[serde(deserialize_with = "lenient")]
        last_at: Option<i64>,
        #[serde(deserialize_with = "lenient")]
        name: Option<String>,
        #[serde(deserialize_with = "nested")]
        inner: Inner,
    }

    #[derive(Default, serde::Deserialize)]
    #[serde(default)]
    struct Borrowed<'a> {
        #[serde(borrow, deserialize_with = "lenient_str")]
        name: Option<&'a str>,
    }

    #[derive(Default, serde::Deserialize)]
    #[serde(default)]
    struct Inner {
        #[serde(deserialize_with = "lenient")]
        done: Option<f64>,
    }

    #[test]
    fn a_field_reads_as_indexing_read_it() {
        for value in [
            json!({"lastAt": 7, "name": "x", "inner": {"done": 2}, "other": [1]}),
            json!({"lastAt": 7.5, "name": 3, "inner": {"done": "2"}}),
            json!({"lastAt": null, "inner": null}),
            json!({"inner": [2.0]}),
            json!({}),
            json!([7, "x", {"done": 2}]),
            json!(null),
            json!("text"),
        ] {
            let read: Outer = fields(&value);
            assert_eq!(read.last_at, value["lastAt"].as_i64(), "{value}");
            assert_eq!(read.name.as_deref(), value["name"].as_str(), "{value}");
            assert_eq!(read.inner.done, value["inner"]["done"].as_f64(), "{value}");
            for name in [
                json!("x"),
                json!(3),
                json!(1.5),
                json!(true),
                json!([1]),
                value,
            ] {
                let value = json!({"name": name});
                let read: Borrowed = fields(&value);
                assert_eq!(read.name, value["name"].as_str(), "{value}");
            }
        }
    }
}
