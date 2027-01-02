use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path as AxumPath, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::Response;
use serde_json::json;

use super::{
    blocking, decode_path, json_ok, read_body_bounded, write_atomic, NotesBridge, NotesError,
};

const MAX_ASSET_BYTES: usize = 25 * 1024 * 1024;
const MAX_PDF_ASSET_BYTES: usize = 90 * 1024 * 1024;
const MEDIA_TYPES: &[(&str, &str)] = &[
    (".pdf", "application/pdf"),
    (".png", "image/png"),
    (".jpg", "image/jpeg"),
    (".jpeg", "image/jpeg"),
    (".webp", "image/webp"),
    (".gif", "image/gif"),
    (".svg", "image/svg+xml"),
    (".mp4", "video/mp4"),
    (".webm", "video/webm"),
    (".mov", "video/quicktime"),
];

fn lookup_mime(ext: &str) -> &'static str {
    MEDIA_TYPES
        .iter()
        .find(|(e, _)| *e == ext)
        .map_or("application/octet-stream", |(_, m)| *m)
}

fn is_safe_asset_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains("..")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

pub(super) async fn get_asset(
    State(bridge): State<Arc<NotesBridge>>,
    AxumPath(raw_name): AxumPath<String>,
    method: Method,
) -> Result<Response, NotesError> {
    let safe = decode_path(raw_name.trim_matches('/'))
        .map_err(|_| NotesError::bad("Invalid asset filename."))?;
    if !is_safe_asset_name(&safe) {
        return Err(NotesError::bad("Invalid asset filename."));
    }

    let path = bridge.path("notes-assets").join(&safe);
    let nf = format!("Asset not found: {safe}");
    let is_head = method == Method::HEAD;
    let (size, bytes) = blocking(move || {
        let meta = std::fs::symlink_metadata(&path)
            .map_err(|_| NotesError::msg(StatusCode::NOT_FOUND, &nf))?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(NotesError::msg(StatusCode::NOT_FOUND, &nf));
        }
        if is_head {
            return Ok((meta.len(), Vec::new()));
        }
        let data = std::fs::read(&path)?;
        Ok((data.len() as u64, data))
    })
    .await?;

    let ext = safe
        .rfind('.')
        .map(|i| safe[i..].to_ascii_lowercase())
        .unwrap_or_default();
    let mut b = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, lookup_mime(&ext))
        .header(header::CONTENT_LENGTH, size.to_string())
        .header(header::CACHE_CONTROL, "public, max-age=31536000, immutable")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    if ext == ".svg" {
        b = b.header(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(
                "sandbox; default-src 'none'; img-src 'self' data:; style-src 'unsafe-inline'",
            ),
        );
    }
    let body = if is_head {
        Body::empty()
    } else {
        Body::from(bytes)
    };
    Ok(b.body(body)?)
}

pub(super) async fn post_asset(
    State(bridge): State<Arc<NotesBridge>>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, NotesError> {
    let mime = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .map(|v| v.trim().to_ascii_lowercase())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "image/png".to_string());
    let decoded = headers
        .get("x-filename")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(|r| {
            urlencoding::decode(r).map_or_else(|_| r.to_string(), std::borrow::Cow::into_owned)
        })
        .unwrap_or_default();

    let ext = MEDIA_TYPES
        .iter()
        .find(|(_, m)| *m == mime)
        .or_else(|| {
            let e = decoded[decoded.rfind('.')?..].to_ascii_lowercase();
            MEDIA_TYPES.iter().find(|(k, _)| *k == e)
        })
        .map_or(".png", |(e, _)| *e);
    let max = if ext == ".pdf" {
        MAX_PDF_ASSET_BYTES
    } else {
        MAX_ASSET_BYTES
    };
    let bytes = read_body_bounded(body, max, "Asset payload").await?;
    if ext == ".pdf" && !bytes.starts_with(b"%PDF-") {
        return Err(NotesError::bad("Invalid PDF header."));
    }
    if bytes.is_empty() {
        return Err(NotesError::bad("Uploaded asset file is empty."));
    }

    let suffix = &uuid::Uuid::new_v4().simple().to_string()[..8];
    let file_name = format!("asset_{}_{suffix}{ext}", system::now_ms());
    let dest = bridge.path("notes-assets").join(&file_name);
    blocking(move || write_atomic(&dest, &bytes)).await?;

    let name = if decoded.is_empty() {
        file_name.clone()
    } else {
        decoded
    };
    Ok(json_ok(
        &json!({ "url": format!("/__notes/assets/{file_name}"), "name": name }),
    ))
}
