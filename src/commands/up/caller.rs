use crate::commands::up::cmd::ApiErrorResponse as _;
use crate::store::StoreExt;

use axum::extract::{FromRequestParts, Request};
use axum::http::request::Parts;
use axum::http::{StatusCode, Uri};
use axum::middleware::Next;
use axum::response::Response;

use super::{bad_request, blocking_api, ApiError};
use crate::error::anyhow;
use crate::local::resolve::CURRENT_PROJECT;
use crate::store::Store;

pub(crate) use orx_runs::http::{Caller, VERSION_HEADER};

pub(crate) fn here() -> Caller {
    Caller {
        cwd: std::env::current_dir().ok(),
        chat_session_id: crate::local::chat::launching_chat_session(),
    }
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
        Some(refusal) => ApiError(StatusCode::CONFLICT, refusal).into_response(),
        None => next.run(request).await,
    }
}

pub(crate) async fn resolve_current_project(request: Request, next: Next) -> Response {
    let prefix = format!("/api/projects/{CURRENT_PROJECT}");
    let Some(rest) = request
        .uri()
        .path()
        .strip_prefix(&prefix)
        .filter(|rest| rest.is_empty() || rest.starts_with('/'))
        .map(str::to_owned)
    else {
        return next.run(request).await;
    };
    let (mut parts, body) = request.into_parts();
    match current_project_uri(&mut parts, &rest).await {
        Ok(uri) => {
            parts.uri = uri;
            next.run(Request::from_parts(parts, body)).await
        }
        Err(error) => error.into_response(),
    }
}

async fn current_project_uri(parts: &mut Parts, rest: &str) -> std::result::Result<Uri, ApiError> {
    let caller = Caller::from_request_parts(parts, &())
        .await
        .map_err(|super::RawError(error)| error)?;
    let id = blocking_api(move || {
        crate::local::resolve::current_project(&Store::open()?, &caller)?
            .map(|project| project.id)
            .ok_or_else(|| {
                bad_request(
                    "Name a project: this command runs outside any project's chat or folder. `orx projects` lists their ids.",
                )
            })
    })
    .await?;
    let query = parts
        .uri
        .query()
        .map(|query| format!("?{query}"))
        .unwrap_or_default();
    let mut uri = parts.uri.clone().into_parts();
    uri.path_and_query = Some(
        format!("/api/projects/{}{rest}{query}", urlencoding::encode(&id))
            .parse()
            .map_err(|error| anyhow!("Could not address project {id}: {error}"))?,
    );
    Ok(Uri::from_parts(uri).map_err(|error| anyhow!("Could not address project {id}: {error}"))?)
}
