use std::collections::BTreeMap;
use std::future::Future;

pub use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

pub mod mime;

#[derive(Clone, Copy, Serialize)]
pub struct Agent {
    pub tool: Option<Tool>,
    pub cli: bool,
}

#[derive(Clone, Copy, Serialize)]
pub struct Tool {
    pub name: &'static str,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    pub aliases: &'static [&'static str],
    pub access: &'static [SwarmToolAccess],
}

impl Tool {
    pub fn answers(&self, name: &str) -> bool {
        self.name == name || self.aliases.contains(&name)
    }
}

impl Agent {
    pub const NO: Self = Self {
        tool: None,
        cli: false,
    };
    pub const CLI: Self = Self {
        tool: None,
        cli: true,
    };

    pub const fn tool(
        name: &'static str,
        aliases: &'static [&'static str],
        access: &'static [SwarmToolAccess],
    ) -> Self {
        Self {
            tool: Some(Tool {
                name,
                aliases,
                access,
            }),
            cli: false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SwarmToolAccess {
    None,
    Observer,
    Companion,
    Member,
}

#[macro_export]
macro_rules! command {
    ($name:ident, $key:literal, $method:ident, $path:literal, $agent:expr, $params:ty, $input:ty, $output:ty, |$cx:pat_param, $p:pat_param, $i:pat_param| $body:expr) => {
        pub struct $name;

        impl $crate::Command for $name {
            const NAME: &'static str = $key;
            const METHOD: Option<$crate::Method> = Some($crate::Method::$method);
            const PATH: &'static str = $path;
            const AGENT: $crate::Agent = $agent;
            type Path = $params;
            type Input = $input;
            type Output = $output;
            type Error = ApiError;
            type Cx = Cx;

            async fn handle($cx: Cx, $p: $params, $i: $input) -> Answer<$output> {
                $body
            }
        }
    };
}

pub trait Command: 'static {
    const NAME: &'static str;
    const METHOD: Option<Method>;
    const PATH: &'static str;
    const AGENT: Agent = Agent::NO;
    const QUERY: bool = false;
    type Cx: Send + 'static;
    type Path: DeserializeOwned + JsonSchema + Send;
    type Input: DeserializeOwned + JsonSchema + Send;
    type Output: Serialize + JsonSchema;
    type Error: ErrorBody + JsonSchema;
    fn status(_: &Self::Output) -> StatusCode {
        StatusCode::OK
    }
    fn handle(
        cx: Self::Cx,
        path: Self::Path,
        input: Self::Input,
    ) -> impl Future<Output = Result<Self::Output, Self::Error>> + Send;
}

pub trait ErrorBody {
    fn status(&self) -> StatusCode;
    fn detail(self) -> ErrorDetail;
}

#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
pub enum ErrorDetail {
    FileChanged {
        error: String,
        code: FileChangedCode,
        #[serde(rename = "currentVersion")]
        current_version: Option<String>,
        exists: bool,
    },
    Unlisted {
        error: String,
        code: UnlistedCode,
    },
    Unavailable {
        error: String,
        host: Option<String>,
        since: i64,
        contact: &'static str,
    },
    Fields {
        error: String,
        fields: BTreeMap<&'static str, Vec<String>>,
    },
    TooSoon {
        error: String,
        #[serde(rename = "notBefore")]
        not_before: i64,
    },
    Message {
        error: String,
    },
}

#[derive(Serialize, JsonSchema)]
pub enum FileChangedCode {
    #[serde(rename = "fileChanged")]
    FileChanged,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum UnlistedCode {
    Unreachable,
    NeedsKey,
    NoModels,
}

impl ErrorDetail {
    pub fn message(self) -> String {
        match self {
            Self::FileChanged { error, .. }
            | Self::Unlisted { error, .. }
            | Self::Unavailable { error, .. }
            | Self::Fields { error, .. }
            | Self::TooSoon { error, .. }
            | Self::Message { error } => error,
        }
    }
}

pub fn error_response(status: StatusCode, detail: ErrorDetail) -> Response {
    (status, Json(detail)).into_response()
}

#[derive(Debug)]
pub struct ApiError(pub StatusCode, pub String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        error_response(self.status(), self.detail())
    }
}

impl ErrorBody for ApiError {
    fn status(&self) -> StatusCode {
        self.0
    }

    fn detail(self) -> ErrorDetail {
        ErrorDetail::Message { error: self.1 }
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.1)
    }
}

impl std::error::Error for ApiError {}

impl JsonSchema for ApiError {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "ApiError".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "object",
            "properties": { "error": { "type": "string" } },
            "required": ["error"],
        })
    }
}

const DB_BUSY: &str = "OpenResearch's database is busy. Try again in a moment.";

impl From<system::error::Error> for ApiError {
    fn from(err: system::error::Error) -> Self {
        let err = match err.downcast::<ApiError>() {
            Ok(error) => return error,
            Err(err) => err,
        };
        if store::is_db_locked(&err) {
            return Self(StatusCode::SERVICE_UNAVAILABLE, DB_BUSY.into());
        }
        if err.downcast_ref::<system::settings::Unreadable>().is_some() {
            return Self(StatusCode::BAD_REQUEST, format!("{err:#}"));
        }
        if err.is::<NotFound>() {
            return Self(StatusCode::NOT_FOUND, format!("{err:#}"));
        }
        Self(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}"))
    }
}

pub enum Admit<'a> {
    DataDir,
    Server,
    Project(&'a str),
    Hold(&'a str),
}

pub trait Host: Send + Sync {
    fn admit(&self, admit: Admit<'_>) -> Result<Box<dyn Send>, ApiError>;
    fn usage_changed(&self);
}

#[derive(Debug)]
pub struct NotFound(pub String);

impl std::fmt::Display for NotFound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NotFound {}

pub fn bad_request(err: impl std::fmt::Display) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, err.to_string())
}

pub fn not_found(what: &str) -> ApiError {
    ApiError(StatusCode::NOT_FOUND, format!("{what} not found"))
}

pub async fn blocking_api<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, ApiError> + Send + 'static,
) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| ApiError::from(system::error::anyhow!("Request worker failed: {e}")))?
}

#[derive(Serialize, JsonSchema, Deserialize)]
pub struct OkReply {
    ok: bool,
}

pub const OK: OkReply = OkReply { ok: true };

#[derive(Serialize, JsonSchema)]
pub struct Empty {}

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct ProjectIdPath {
    pub id: String,
}

#[derive(Serialize, JsonSchema)]
pub struct Acknowledged {
    pub ok: bool,
}
