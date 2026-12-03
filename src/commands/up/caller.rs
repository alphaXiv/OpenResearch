use std::path::{Path, PathBuf};

use axum::extract::{FromRequestParts, Request};
use axum::http::request::Parts;
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

use crate::error::{anyhow, Result};

pub(crate) const VERSION_HEADER: &str = "x-orx-version";
pub(crate) const CHAT_HEADER: &str = "x-orx-chat";
pub(crate) const CWD_HEADER: &str = "x-orx-cwd";

#[derive(Clone, Debug, Default)]
pub(crate) struct Caller {
    pub cwd: Option<PathBuf>,
    pub chat_session_id: Option<String>,
}

impl Caller {
    pub(crate) fn here() -> Self {
        Self {
            cwd: std::env::current_dir().ok(),
            chat_session_id: crate::local::chat::launching_chat_session(),
        }
    }

    pub(crate) fn send(&self, mut request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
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

    pub(crate) fn cwd(&self) -> Result<&Path> {
        self.cwd.as_deref().ok_or_else(|| {
            anyhow!(
                "This request did not say which folder it came from, so orx can't tell the current project. Run `orx` from the project's folder, or name the project."
            )
        })
    }

    pub(crate) fn path(&self, path: &str) -> Result<PathBuf> {
        let trimmed = path.trim();
        if !trimmed.is_empty() && !trimmed.starts_with('~') && Path::new(trimmed).is_relative() {
            return Ok(self.cwd()?.join(trimmed));
        }
        crate::local::projects::expand_path(trimmed)
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Caller {
    type Rejection = (StatusCode, Json<serde_json::Value>);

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

fn bad_request(message: String) -> (StatusCode, Json<serde_json::Value>) {
    (StatusCode::BAD_REQUEST, Json(json!({ "error": message })))
}

pub(crate) fn version_mismatch(cli: &str, server: &str) -> Option<String> {
    if cli == server || server.is_empty() {
        return None;
    }
    let older = match (semver::Version::parse(cli), semver::Version::parse(server)) {
        (Ok(cli), Ok(server)) if cli < server => "this orx: run `orx update`",
        (Ok(_), Ok(_)) => "the OpenResearch app, or restart `orx up` from this orx",
        _ => "whichever is older: `orx update` for this orx, or the OpenResearch app",
    };
    Some(format!(
        "This orx is {cli} but OpenResearch is running {server}, and they must match. Update {older}, then try again."
    ))
}

pub(crate) async fn refuse_other_versions(request: Request, next: Next) -> Response {
    let refusal = request
        .headers()
        .get(VERSION_HEADER)
        .map(|value| value.to_str().unwrap_or_default())
        .and_then(|caller| version_mismatch(caller, env!("CARGO_PKG_VERSION")));
    match refusal {
        Some(refusal) => (StatusCode::CONFLICT, Json(json!({ "error": refusal }))).into_response(),
        None => next.run(request).await,
    }
}
