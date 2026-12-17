use std::borrow::Cow;

use serde_json::Value;

use crate::accounts::installs::Copies;
use crate::transcript::WirePart;

type Tool = for<'a> fn(&'a str, Option<&Value>) -> (Cow<'a, str>, Option<Value>);
type Questions = fn(&mut Turn<'_>, &str, &str, &str, Option<&Value>) -> Option<Vec<WirePart>>;

pub struct Dialect {
    pub native_tools: Option<NativeTools>,
    pub tool_output: fn(&str) -> String,
}

pub struct NativeTools {
    pub tool: Tool,
    pub questions: Questions,
}

pub static PLAIN: Dialect = Dialect {
    native_tools: None,
    tool_output: str::to_owned,
};

#[derive(Clone, Copy)]
pub struct Driver {
    pub dialect: &'static Dialect,
    pub copies: Copies,
}

pub type Turn<'a> = crate::shared::Turn<'a, Driver>;
