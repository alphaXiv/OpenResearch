use orx_system::command::{ErrorBody, IntoErrorBody, Message, StatusCode};

use crate::open::{is_db_locked, DB_BUSY};

#[derive(Debug)]
pub struct NotFound(pub String);

impl std::fmt::Display for NotFound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NotFound {}

#[derive(Debug)]
pub struct ApiError(pub StatusCode, pub String);

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.1)
    }
}

impl std::error::Error for ApiError {}

impl From<crate::error::Error> for ApiError {
    fn from(err: crate::error::Error) -> Self {
        let err = match err.downcast::<ApiError>() {
            Ok(error) => return error,
            Err(err) => err,
        };
        if is_db_locked(&err) {
            return Self(StatusCode::SERVICE_UNAVAILABLE, DB_BUSY.into());
        }
        if err.is::<NotFound>() {
            return Self(StatusCode::NOT_FOUND, format!("{err:#}"));
        }
        Self(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}"))
    }
}

impl IntoErrorBody for ApiError {
    fn into_error_body(self) -> (StatusCode, ErrorBody) {
        (self.0, ErrorBody::Message(Message { error: self.1 }))
    }
}

pub fn bad_request(err: impl std::fmt::Display) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, err.to_string())
}

pub fn refused(err: crate::error::Error) -> ApiError {
    match ApiError::from(err) {
        ApiError(StatusCode::INTERNAL_SERVER_ERROR, message) => bad_request(message),
        error => error,
    }
}

pub fn not_found(what: &str) -> ApiError {
    ApiError(StatusCode::NOT_FOUND, format!("{what} not found"))
}

pub async fn blocking_api<T: Send + 'static>(
    f: impl FnOnce() -> std::result::Result<T, ApiError> + Send + 'static,
) -> std::result::Result<T, ApiError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| ApiError::from(anyhow::anyhow!("Request worker failed: {e}")))?
}
