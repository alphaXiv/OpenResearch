use std::path::PathBuf;

use axum::body::Body;
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::Response;
use tokio_util::io::ReaderStream;

use system::error::{anyhow, Result};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Serve {
    Raw,
    Frame,
}

const FRAME_SCRIPT: &str = concat!("<script>", include_str!("html_frame.js"), "</script>");
const HTML: &str = "text/html; charset=utf-8";

fn framed(type_path: &str, serve: Serve) -> bool {
    serve == Serve::Frame && api::mime::content_type_for_path(type_path) == HTML
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ByteRange {
    start: u64,
    length: u64,
}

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
    framed: bool,
    size: u64,
    range: Option<ByteRange>,
    cache_control: &'static str,
    body: Body,
) -> Result<Response> {
    let content_type = api::mime::content_type_for_path(type_path);
    let selected_length = range.map_or(size, |range| range.length);
    let length = if framed {
        selected_length + FRAME_SCRIPT.len() as u64
    } else {
        selected_length
    };
    let mut response = Response::builder()
        .status(if range.is_some() {
            StatusCode::PARTIAL_CONTENT
        } else {
            StatusCode::OK
        })
        .header(header::CONTENT_TYPE, content_type)
        .header(
            header::CONTENT_DISPOSITION,
            if framed {
                "inline"
            } else {
                api::mime::content_disposition_for_path(type_path)
            },
        )
        .header(header::CACHE_CONTROL, cache_control)
        .header(header::CONTENT_LENGTH, length.to_string())
        .header("x-content-type-options", "nosniff")
        .header(
            "x-openresearch-presentation",
            api::mime::presentation_for_path(type_path).as_str(),
        );
    if !framed {
        response = response.header(header::ACCEPT_RANGES, "bytes");
    }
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
    if framed {
        response = response.header(
            "content-security-policy",
            "sandbox allow-scripts allow-popups allow-downloads; frame-ancestors 'self'",
        );
    } else if matches!(content_type, "image/svg+xml" | HTML | "application/xml") {
        response = response.header(
            "content-security-policy",
            "sandbox; default-src 'none'; img-src data:; style-src 'unsafe-inline'; frame-ancestors 'none'",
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
    framed: bool,
) -> std::result::Result<Option<ByteRange>, ()> {
    if method != Method::GET || framed {
        return Ok(None);
    }
    requested_byte_range(headers, size)
}

fn stream<R>(reader: R, framed: bool) -> Body
where
    R: tokio::io::AsyncRead + Send + 'static,
{
    use tokio::io::AsyncReadExt as _;
    if framed {
        Body::from_stream(ReaderStream::new(reader.chain(FRAME_SCRIPT.as_bytes())))
    } else {
        Body::from_stream(ReaderStream::new(reader))
    }
}

pub async fn disk_response(
    type_path: &str,
    file: std::fs::File,
    serve: Serve,
    method: &Method,
    headers: &HeaderMap,
    cache_control: &'static str,
) -> Result<Response> {
    let framed = framed(type_path, serve);
    let mut file = tokio::fs::File::from_std(file);
    let metadata = file
        .metadata()
        .await
        .map_err(|error| anyhow!("stat failed: {error}"))?;
    let size = metadata.len();
    let range = match range_for(method, headers, size, framed) {
        Ok(range) => range,
        Err(()) => return range_not_satisfiable(size),
    };
    let etag = metadata.modified().ok().map(|modified| {
        let version = projects::artifacts::version(size, modified.max(std::time::UNIX_EPOCH));
        format!("W/\"{version}\"")
    });
    let whole = method == Method::GET && !framed && range.is_none();
    let asked = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|tag| tag.to_str().ok());
    let unchanged = whole && asked.is_some() && asked == etag.as_deref();

    let body = if unchanged || method == Method::HEAD || (size == 0 && !framed) {
        Body::empty()
    } else {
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
        stream(file.take(selection.length), framed)
    };
    let mut result = response(type_path, framed, size, range, cache_control, body)?;
    if unchanged {
        *result.status_mut() = StatusCode::NOT_MODIFIED;
    }
    if let Some(etag) = etag.filter(|_| whole || method == Method::HEAD) {
        result.headers_mut().insert(header::ETAG, etag.parse()?);
    }
    Ok(result)
}

pub async fn git_response(
    type_path: &str,
    repo: PathBuf,
    spec: String,
    size: u64,
    serve: Serve,
    method: &Method,
    headers: &HeaderMap,
) -> Result<Response> {
    let framed = framed(type_path, serve);
    let range = match range_for(method, headers, size, framed) {
        Ok(range) => range,
        Err(()) => return range_not_satisfiable(size),
    };
    if method == Method::HEAD || (size == 0 && !framed) {
        return response(type_path, framed, size, range, "no-cache", Body::empty());
    }

    use std::process::Stdio;
    use tokio::io::AsyncReadExt as _;
    let mut child = tokio::process::Command::from(system::git::command())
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
        framed,
        size,
        range,
        "no-cache",
        stream(reader, framed),
    )
}
