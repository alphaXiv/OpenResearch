use std::path::{Path, PathBuf};

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use axum::Json;

use crate::error::{anyhow, Result};
use orx_store::api_error::{bad_request, ApiError};
use orx_system::command::IntoErrorBody;

pub fn respond(error: impl IntoErrorBody) -> Response {
    let (status, body) = error.into_error_body();
    (status, Json(body)).into_response()
}

pub trait ApiErrorResponse {
    fn into_response(self) -> Response;
}

impl ApiErrorResponse for ApiError {
    fn into_response(self) -> Response {
        respond(self)
    }
}

#[derive(Debug)]
pub struct RawError(pub ApiError);

impl From<ApiError> for RawError {
    fn from(error: ApiError) -> Self {
        Self(error)
    }
}

impl From<crate::error::Error> for RawError {
    fn from(error: crate::error::Error) -> Self {
        Self(ApiError::from(error))
    }
}

impl IntoResponse for RawError {
    fn into_response(self) -> Response {
        respond(self.0)
    }
}

pub const VERSION_HEADER: &str = "x-orx-version";
pub const CHAT_HEADER: &str = "x-orx-chat";
pub const CWD_HEADER: &str = "x-orx-cwd";

#[derive(Clone, Debug, Default)]
pub struct Caller {
    pub cwd: Option<PathBuf>,
    pub chat_session_id: Option<String>,
}

impl Caller {
    pub fn send(&self, mut request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        if let Some(cwd) = &self.cwd {
            request = request.header(
                CWD_HEADER,
                urlencoding::encode(&cwd.to_string_lossy()).into_owned(),
            );
        }
        if let Some(chat) = &self.chat_session_id {
            request = request.header(CHAT_HEADER, chat);
        }
        request
    }

    pub fn cwd(&self) -> Result<&Path> {
        self.cwd.as_deref().ok_or_else(|| {
            anyhow!(
                "This request did not say which folder it came from, so orx can't tell the current project. Run `orx` from the project's folder, or name the project."
            )
        })
    }

    pub fn path(&self, path: &str) -> Result<PathBuf> {
        let trimmed = path.trim();
        if !trimmed.is_empty() && !trimmed.starts_with('~') && Path::new(trimmed).is_relative() {
            return Ok(self.cwd()?.join(trimmed));
        }
        orx_projects::projects::expand_path(trimmed)
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Caller {
    type Rejection = RawError;

    async fn from_request_parts(
        parts: &mut Parts,
        _: &S,
    ) -> std::result::Result<Self, Self::Rejection> {
        let header = |name: &str| {
            parts
                .headers
                .get(name)
                .map(|value| {
                    value
                        .to_str()
                        .map_err(|_| bad_request(format!("The {name} header is not valid text.")))
                })
                .transpose()
        };
        let cwd = header(CWD_HEADER)?
            .map(|cwd| {
                urlencoding::decode(cwd)
                    .map(|cwd| PathBuf::from(cwd.into_owned()))
                    .map_err(|_| bad_request(format!("The {CWD_HEADER} header is not a folder.")))
            })
            .transpose()?;
        Ok(Self {
            cwd,
            chat_session_id: header(CHAT_HEADER)?
                .filter(|chat| !chat.is_empty())
                .map(str::to_owned),
        })
    }
}
