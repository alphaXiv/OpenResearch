use std::io::{BufRead as _, BufReader, Read as _, Seek as _, SeekFrom};
use std::sync::Once;
use std::time::SystemTime;

use axum::body::{Body, Bytes};
use axum::extract::Request;
use axum::http::HeaderName;
use futures::{stream, StreamExt as _};
use tokio_util::io::ReaderStream;

use super::*;

const LARGEST: usize = 32 * 1024 * 1024;
const FOLDER_LIMIT: u64 = 512 * 1024 * 1024;
const NOT_KEPT: [HeaderName; 5] = [
    header::ACCEPT_RANGES,
    header::CACHE_CONTROL,
    header::CONTENT_LENGTH,
    header::DATE,
    header::ETAG,
];

#[derive(Clone)]
pub(super) struct Keep;

#[derive(Serialize, Deserialize, PartialEq)]
struct Head {
    content: String,
    etag: Option<String>,
    immutable: bool,
    headers: Vec<(String, String)>,
}

pub(super) async fn keep(
    State(state): State<Server>,
    Path((id, _)): Path<(String, String)>,
    mut request: Request,
    next: Next,
) -> Response {
    if request.extensions_mut().remove::<Keep>().is_none() {
        return next.run(request).await;
    }
    let Ok(session) = state.remote_sessions.session(&id).await else {
        return next.run(request).await;
    };

    let direct = request.uri().to_string();
    let machine = remote_app::gateway::machine_key(&session.info.read().await.host);
    let asked = direct.trim_start_matches(&format!("/_orx/workspaces/{id}"));
    let name = format!("{:x}", Sha256::digest(asked));
    let folder = remote_app::gateway::pictures().join(&machine);
    let path = folder.join(&name);
    let address = |content: &str| {
        Response::new(Body::from(format!(
            "/api/pictures/{machine}/{name}/{content}"
        )))
    };

    let found = path.clone();
    let held = blocking(move || {
        create_private(&folder)?;
        let held = read(&found).ok().map(|(head, _)| head);
        if held.as_ref().is_some_and(|held| held.immutable) {
            touch(&found)?;
        }
        Ok(held)
    })
    .await;
    let held = match held {
        Ok(Some(held)) if held.immutable => return address(&held.content),
        Ok(held) => held,
        Err(error) => return not_kept(direct, &error),
    };
    let place = session.pictures.clone().acquire_owned().await;
    if let Some(etag) = held.as_ref().and_then(|held| held.etag.as_deref()) {
        if let Ok(etag) = etag.parse() {
            request.headers_mut().insert(header::IF_NONE_MATCH, etag);
        }
    }

    let (answer, body) = next.run(request).await.into_parts();
    let fetched = match answer.status {
        StatusCode::OK => match collect(&answer.headers, body).await {
            Ok(Some(bytes)) => Some(bytes),
            Ok(None) => return Response::new(Body::from(direct)),
            Err(error) => {
                let broken = stream::iter([Err::<Bytes, _>(error)]);
                return Response::new(Body::from_stream(broken));
            }
        },
        StatusCode::NOT_MODIFIED => None,
        _ => return Response::from_parts(answer, body),
    };

    let saved = blocking(move || {
        let _place = place;
        let bytes = match fetched {
            Some(bytes) => bytes,
            None => {
                let (head, mut file) = read(&path)?;
                if held.as_ref() != Some(&head) {
                    return Ok(head.content);
                }
                let mut bytes = Vec::new();
                file.read_to_end(&mut bytes)?;
                bytes
            }
        };
        let head = Head::new(&answer.headers, &bytes)?;
        if held.as_ref() == Some(&head) {
            touch(&path)?;
        } else {
            save(&path, &head, &bytes)?;
        }
        Ok(head.content)
    })
    .await;
    match saved {
        Ok(content) => address(&content),
        Err(error) => not_kept(direct, &error),
    }
}

pub(super) async fn picture(
    Path((machine, name, content)): Path<(String, String, String)>,
) -> std::result::Result<Response, ApiError> {
    let is_key = |part: &str| part.len() == 64 && part.bytes().all(|byte| byte.is_ascii_hexdigit());
    if !is_key(&machine) || !is_key(&name) {
        return Err(not_found("picture"));
    }
    let found = blocking(move || {
        let path = remote_app::gateway::pictures().join(machine).join(name);
        let Ok((head, mut file)) = read(&path) else {
            return Ok(None);
        };
        let length = file.metadata()?.len() - file.stream_position()?;
        Ok(Some((head, file, length)))
    })
    .await?;
    let Some((head, file, length)) = found.filter(|(head, ..)| head.content == content) else {
        return Err(not_found("picture"));
    };

    let mut response = Response::builder()
        .header(
            header::CACHE_CONTROL,
            "private, max-age=31536000, immutable",
        )
        .header(header::CONTENT_LENGTH, length);
    for (name, value) in head.headers {
        response = response.header(name, value);
    }
    let bytes = ReaderStream::new(tokio::fs::File::from_std(file));
    Ok(response
        .body(Body::from_stream(bytes))
        .context("Couldn't send the picture")?)
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(work).await?
}

impl Head {
    fn new(answered: &HeaderMap, bytes: &[u8]) -> Result<Self> {
        let mut headers = Vec::new();
        for (name, value) in answered {
            if !NOT_KEPT.contains(name) {
                headers.push((name.to_string(), value.to_str()?.to_owned()));
            }
        }
        headers.sort();

        let mut content = Sha256::new_with_prefix(serde_json::to_vec(&headers)?);
        content.update(bytes);
        let text = |name| answered.get(name).and_then(|value| value.to_str().ok());
        let rule = text(header::CACHE_CONTROL).unwrap_or_default();
        Ok(Self {
            content: format!("{:x}", content.finalize()),
            etag: text(header::ETAG).map(str::to_owned),
            immutable: rule.contains("immutable"),
            headers,
        })
    }
}

async fn collect(
    headers: &HeaderMap,
    body: Body,
) -> std::result::Result<Option<Vec<u8>>, axum::Error> {
    let declared = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|length| length.to_str().ok()?.parse::<usize>().ok());
    if declared.is_some_and(|length| length > LARGEST) {
        return Ok(None);
    }

    let mut bytes = Vec::with_capacity(declared.unwrap_or(0));
    let mut parts = body.into_data_stream();
    while let Some(part) = parts.next().await {
        bytes.extend_from_slice(&part?);
        if bytes.len() > LARGEST {
            return Ok(None);
        }
    }
    Ok(Some(bytes))
}

fn read(path: &std::path::Path) -> Result<(Head, std::fs::File)> {
    let mut reader = BufReader::new(std::fs::File::open(path)?);
    let mut line = Vec::new();
    let start = reader.read_until(b'\n', &mut line)?;
    let mut file = reader.into_inner();
    file.seek(SeekFrom::Start(start as u64))?;
    Ok((serde_json::from_slice(&line)?, file))
}

fn save(path: &std::path::Path, head: &Head, bytes: &[u8]) -> Result<()> {
    static SAVING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _saving = SAVING.blocking_lock();

    let mut file = serde_json::to_vec(head)?;
    file.push(b'\n');
    file.extend_from_slice(bytes);
    if crate::local::datadir::missing_bytes(path, file.len() as u64).is_some() {
        return Err(anyhow!("this computer has too little free space"));
    }
    system::paths::atomic_write_with_mode(path, &file, Some(0o600))?;

    let mut files = Vec::new();
    for folder in std::fs::read_dir(remote_app::gateway::pictures())?.flatten() {
        if !folder.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(folder.path()) else {
            continue;
        };
        for entry in entries.flatten() {
            if let Ok(metadata) = entry.metadata() {
                files.push((metadata.modified()?, metadata.len(), entry.path()));
            }
        }
    }
    files.sort();
    let mut total = files.iter().map(|(_, size, _)| size).sum::<u64>();
    for (_, size, path) in files {
        if total <= FOLDER_LIMIT {
            break;
        }
        if std::fs::remove_file(path).is_ok() {
            total -= size;
        }
    }
    Ok(())
}

fn touch(path: &std::path::Path) -> Result<()> {
    let file = std::fs::File::options().append(true).open(path)?;
    Ok(file.set_modified(SystemTime::now())?)
}

fn create_private(folder: &std::path::Path) -> Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    Ok(builder.create(folder)?)
}

fn not_kept(direct: String, error: &system::error::Error) -> Response {
    static LOGGED: Once = Once::new();
    LOGGED.call_once(|| {
        eprintln!(
            "orx up: couldn't keep a copy of a picture, so the page loads it from its machine: {error:#}"
        );
    });
    Response::new(Body::from(direct))
}
