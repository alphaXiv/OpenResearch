use std::borrow::Cow;

use serde_json::Value;

use crate::api::WirePart;

type Tool = for<'a> fn(&'a str, Option<&Value>) -> (Cow<'a, str>, Option<Value>);
type Questions = fn(&mut Turn<'_>, &str, &str, &str, Option<&Value>) -> Option<Vec<WirePart>>;

pub struct Dialect {
    pub tool: Tool,
    pub questions: Questions,
    pub tool_output: fn(&str) -> String,
}

pub type Turn<'a> = crate::kit::Turn<'a, Option<&'static Dialect>>;
