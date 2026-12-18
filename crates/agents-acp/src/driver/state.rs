use std::borrow::Cow;

use serde_json::Value;

use agents_contract::transcript::WirePart;
use agents_shared::accounts::installs::Copies;

type Tool = for<'a> fn(&'a str, Option<&Value>) -> (Cow<'a, str>, Option<Value>);
type Questions = fn(&mut Turn<'_>, &str, &str, &str, Option<&Value>) -> Option<Vec<WirePart>>;

#[derive(Clone, Copy)]
pub struct Flavor {
    pub copies: Copies,
    pub native_tools: Option<NativeTools>,
    pub tool_output: fn(&str) -> String,
}

impl Flavor {
    pub fn plain(copies: Copies) -> Self {
        Self {
            copies,
            native_tools: None,
            tool_output: str::to_owned,
        }
    }
}

#[derive(Clone, Copy)]
pub struct NativeTools {
    pub tool: Tool,
    pub questions: Questions,
}

pub type Turn<'a> = agents_shared::Turn<'a, Flavor>;
