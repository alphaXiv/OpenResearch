use std::any::TypeId;
use std::collections::BTreeMap;
use std::future::Future;

use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use reqwest::StatusCode;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Patch,
    Put,
    Delete,
}

impl Method {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Patch => "PATCH",
            Self::Put => "PUT",
            Self::Delete => "DELETE",
        }
    }

    pub fn reqwest(self) -> reqwest::Method {
        match self {
            Self::Get => reqwest::Method::GET,
            Self::Post => reqwest::Method::POST,
            Self::Patch => reqwest::Method::PATCH,
            Self::Put => reqwest::Method::PUT,
            Self::Delete => reqwest::Method::DELETE,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Agent {
    No,
    Tool {
        name: &'static str,
        roles: &'static [Role],
        aliases: &'static [&'static str],
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Role {
    Chat,
    Observer,
    Companion,
    Member,
}

pub const ENGINE_BODY_LIMIT: usize = 2 * 1024 * 1024;

pub trait Command: 'static {
    const NAME: &'static str;
    const METHOD: Method;
    const PATH: &'static str;
    const AGENT: Agent = Agent::No;
    const STATUS: StatusCode = StatusCode::OK;
    const SOURCE: Option<Source> = None;
    const BODY_LIMIT: Option<usize> = None;
    type Cx: Send + 'static;
    type Path: DeserializeOwned + Send;
    type Input: DeserializeOwned + JsonSchema + Send + 'static;
    type Output: Serialize + JsonSchema + Send;
    type Error: IntoErrorBody;
    fn handle(
        cx: Self::Cx,
        path: Self::Path,
        input: Self::Input,
    ) -> impl Future<Output = std::result::Result<Self::Output, Self::Error>> + Send;
    fn tool(_harness: &str, _role: Role) -> Value {
        Value::Null
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct Acknowledged {
    pub ok: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Source {
    None,
    Query,
    Body,
}

pub fn source<C: Command>() -> Source {
    if let Some(source) = C::SOURCE {
        source
    } else if TypeId::of::<C::Input>() == TypeId::of::<()>() {
        Source::None
    } else if matches!(C::METHOD, Method::Get | Method::Delete) {
        Source::Query
    } else {
        Source::Body
    }
}

pub fn params(path: &str) -> Vec<&str> {
    path.split('/')
        .filter_map(|segment| segment.strip_prefix('{')?.strip_suffix('}'))
        .collect()
}

pub trait IntoErrorBody: Send {
    fn into_error_body(self) -> (StatusCode, ErrorBody);
}

impl IntoErrorBody for (StatusCode, ErrorBody) {
    fn into_error_body(self) -> (StatusCode, ErrorBody) {
        self
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
pub enum ErrorBody {
    FileChanged(FileChanged),
    Unlisted(Unlisted),
    Fields(FieldErrors),
    TooSoon(TooSoon),
    Unavailable(PageUnavailable),
    Message(Message),
}

#[derive(Serialize, JsonSchema)]
pub struct Message {
    pub error: String,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FileChanged {
    pub error: String,
    pub code: &'static str,
    pub current_version: Option<String>,
    pub exists: bool,
}

#[derive(Serialize, JsonSchema)]
pub struct Unlisted {
    pub error: String,
    pub code: &'static str,
}

#[derive(Serialize, JsonSchema)]
pub struct FieldErrors {
    pub error: String,
    pub fields: BTreeMap<&'static str, Vec<String>>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TooSoon {
    pub error: String,
    pub not_before: i64,
}

#[derive(Serialize, JsonSchema)]
pub struct PageUnavailable {
    pub error: &'static str,
    pub host: Option<String>,
    pub since: i64,
    pub contact: &'static str,
}

pub fn double_option<'de, T, D>(d: D) -> std::result::Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}
