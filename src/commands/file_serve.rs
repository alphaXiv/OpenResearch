use std::path::PathBuf;

use axum::body::Body;
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::Response;
use tokio_util::io::ReaderStream;

use crate::error::{anyhow, Result};
use crate::local::files::{self, FilePresentation};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ByteRange {
    start: u64,
    length: u64,
}

/// `Ok(None)` means no usable single range was requested. Unsupported or
/// malformed ranges are ignored per HTTP semantics; only a valid but
/// unsatisfiable range returns `Err(())` and becomes 416.
fn requested_byte_range(
    headers: &HeaderMap,
    size: u64,
) -> std::result::Result<Option<ByteRange>, ()> {
    let Some(value) = headers.get(header::RANGE) else {
        return Ok(None);
    };
    let Ok(value) = value.to_str() else {
        return Ok(None);
    };
    let Some(spec) = value.strip_prefix("bytes=") else {
        return Ok(None);
    };
    if spec.contains(',') {
        return Ok(None);
    }
    let Some((start, end)) = spec.split_once('-') else {
        return Ok(None);
    };
    if start.is_empty() {
        let Ok(suffix) = end.parse::<u64>() else {
            return Ok(None);
        };
        if suffix == 0 || size == 0 {
            return Err(());
        }
        let length = suffix.min(size);
        return Ok(Some(ByteRange {
            start: size - length,
            length,
        }));
    }
    let Ok(start) = start.parse::<u64>() else {
        return Ok(None);
    };
    if start >= size {
        return Err(());
    }
    let end = if end.is_empty() {
        size - 1
    } else {
        let Ok(end) = end.parse::<u64>() else {
            return Ok(None);
        };
        end.min(size - 1)
    };
    if end < start {
        return Err(());
    }
    Ok(Some(ByteRange {
        start,
        length: end - start + 1,
    }))
}

fn range_not_satisfiable(size: u64) -> Result<Response> {
    Response::builder()
        .status(StatusCode::RANGE_NOT_SATISFIABLE)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_RANGE, format!("bytes */{size}"))
        .body(Body::empty())
        .map_err(|error| anyhow!("file response failed: {error}"))
}

fn response(
    type_path: &str,
    presentation: FilePresentation,
    size: u64,
    range: Option<ByteRange>,
    cache_control: &'static str,
    body: Body,
) -> Result<Response> {
    let selected_length = range.map_or(size, |range| range.length);
    let mut response = Response::builder()
        .status(if range.is_some() {
            StatusCode::PARTIAL_CONTENT
        } else {
            StatusCode::OK
        })
        .header(
            header::CONTENT_TYPE,
            files::content_type_for_path(type_path),
        )
        .header(
            header::CONTENT_DISPOSITION,
            files::content_disposition_for_path(type_path),
        )
        .header(header::CACHE_CONTROL, cache_control)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, selected_length.to_string())
        .header("x-content-type-options", "nosniff")
        .header("x-openresearch-presentation", presentation.as_str());
    if let Some(range) = range {
        response = response.header(
            header::CONTENT_RANGE,
            format!(
                "bytes {}-{}/{}",
                range.start,
                range.start + range.length - 1,
                size
            ),
        );
    }
    if matches!(
        files::content_type_for_path(type_path),
        "image/svg+xml" | "text/html; charset=utf-8" | "application/xml"
    ) {
        response = response.header(
            "content-security-policy",
            "sandbox; default-src 'none'; img-src data:; style-src 'unsafe-inline'",
        );
    }
    response
        .body(body)
        .map_err(|error| anyhow!("file response failed: {error}"))
}

fn range_for(
    method: &Method,
    headers: &HeaderMap,
    size: u64,
) -> std::result::Result<Option<ByteRange>, ()> {
    if method != Method::GET {
        return Ok(None);
    }
    requested_byte_range(headers, size)
}

/// `type_path` must be the path the bytes actually came from: content type and
/// disposition are derived from its extension, and an in-repo symlink would
/// otherwise let a requested name dictate the type of another file's contents.
pub async fn disk_response(
    type_path: &str,
    file: std::fs::File,
    presentation: FilePresentation,
    method: &Method,
    headers: &HeaderMap,
    cache_control: &'static str,
) -> Result<Response> {
    let mut file = tokio::fs::File::from_std(file);
    let metadata = file
        .metadata()
        .await
        .map_err(|error| anyhow!("stat failed: {error}"))?;
    let size = metadata.len();
    let range = match range_for(method, headers, size) {
        Ok(range) => range,
        Err(()) => return range_not_satisfiable(size),
    };
    if method == Method::HEAD || size == 0 {
        let mut result = response(
            type_path,
            presentation,
            size,
            range,
            cache_control,
            Body::empty(),
        )?;
        if let Ok(modified) = metadata.modified() {
            let version = files::artifact_version(size, modified.max(std::time::UNIX_EPOCH));
            result
                .headers_mut()
                .insert(header::ETAG, format!("W/\"{version}\"").parse()?);
        }
        return Ok(result);
    }
    use tokio::io::{AsyncReadExt as _, AsyncSeekExt as _};
    let selection = range.unwrap_or(ByteRange {
        start: 0,
        length: size,
    });
    if selection.start > 0 {
        file.seek(std::io::SeekFrom::Start(selection.start))
            .await
            .map_err(|error| anyhow!("seek failed: {error}"))?;
    }
    response(
        type_path,
        presentation,
        size,
        range,
        cache_control,
        Body::from_stream(ReaderStream::new(file.take(selection.length))),
    )
}

/// See [`disk_response`] for `type_path`.
pub async fn git_response(
    type_path: &str,
    repo: PathBuf,
    spec: String,
    size: u64,
    presentation: FilePresentation,
    method: &Method,
    headers: &HeaderMap,
) -> Result<Response> {
    let range = match range_for(method, headers, size) {
        Ok(range) => range,
        Err(()) => return range_not_satisfiable(size),
    };
    if method == Method::HEAD || size == 0 {
        return response(
            type_path,
            presentation,
            size,
            range,
            "no-cache",
            Body::empty(),
        );
    }

    use std::process::Stdio;
    use tokio::io::AsyncReadExt as _;
    let mut child = tokio::process::Command::from(crate::local::git::git_command())
        .current_dir(repo)
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(["cat-file", "blob", &spec])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| anyhow!("Could not run git: {error}"))?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow!("git stdout unavailable"))?;
    let selection = range.unwrap_or(ByteRange {
        start: 0,
        length: size,
    });
    if selection.start > 0 {
        if let Err(error) = tokio::io::copy(
            &mut (&mut stdout).take(selection.start),
            &mut tokio::io::sink(),
        )
        .await
        {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err(anyhow!("git stream failed: {error}"));
        }
    }
    let reader = stdout.take(selection.length);
    tokio::spawn(async move {
        let _ = child.wait().await;
    });
    response(
        type_path,
        presentation,
        size,
        range,
        "no-cache",
        Body::from_stream(ReaderStream::new(reader)),
    )
}
