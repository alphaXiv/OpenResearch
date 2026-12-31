use axum::body::{Body, BodyDataStream, HttpBody as _};
use axum::extract::Request;
use futures::TryStreamExt as _;
use remote_app::events::frames::ServerFrame;
use remote_app::gateway::Upload;
use tokio::fs::File;
use tokio::io::AsyncWriteExt as _;
use tokio::sync::{oneshot, watch, Mutex};

use super::*;
use crate::local::datadir::missing_bytes;

const PROGRESS_EVERY: Duration = Duration::from_millis(100);

pub(super) type Waiting = Arc<std::sync::Mutex<HashMap<String, oneshot::Sender<Result<File>>>>>;

#[derive(Clone)]
pub(super) struct Announced {
    pub(super) token: String,
    pub(super) id: u64,
    pub(super) frames: mpsc::Sender<ServerFrame>,
}

pub(super) async fn hold(
    State(state): State<Server>,
    mut request: Request,
    next: Next,
) -> std::result::Result<Response, ApiError> {
    let Some(Announced { token, id, frames }) = request.extensions_mut().remove() else {
        return Ok(next.run(request).await);
    };

    let (sender, file) = oneshot::channel();
    {
        let mut waiting = state.uploads.lock().unwrap();
        waiting.retain(|_, sender| !sender.is_closed());
        waiting.insert(token, sender);
    }
    let _ = frames.send(ServerFrame::Ready { id }).await;
    let file = file
        .await
        .map_err(|_| bad_request("The upload broke off."))?
        .context("Couldn't copy the file on this computer before sending it")?;

    let (sent, mut taken) = watch::channel(0);
    let file = Arc::new(Mutex::new(file));
    request.extensions_mut().insert(Upload { file, sent });
    let report = async {
        while taken.changed().await.is_ok() {
            let loaded = *taken.borrow_and_update();
            let _ = frames.send(ServerFrame::Progress { id, loaded }).await;
            tokio::time::sleep(PROGRESS_EVERY).await;
        }
        std::future::pending().await
    };
    tokio::select! {
        response = next.run(request) => Ok(response),
        response = report => response,
    }
}

pub(super) async fn receive(
    State(state): State<Server>,
    Path(token): Path<String>,
    body: Body,
) -> std::result::Result<StatusCode, ApiError> {
    let sender = state.uploads.lock().unwrap().remove(&token);
    let sender = sender.ok_or_else(|| not_found("upload"))?;
    let announced = body.size_hint().lower();
    let mut parts = body.into_data_stream();
    let _ = sender.send(store(announced, &mut parts).await);
    while let Ok(Some(_)) = parts.try_next().await {}
    Ok(StatusCode::NO_CONTENT)
}

async fn store(announced: u64, parts: &mut BodyDataStream) -> Result<File> {
    let nameless = tokio::task::spawn_blocking(move || {
        let folder = system::paths::cache_root();
        if let Some(missing) = missing_bytes(&folder, announced) {
            let missing = system::output::human_bytes(missing);
            return Err(no_room(&format!("about {missing}")).into());
        }
        std::fs::create_dir_all(&folder)?;
        let path = folder.join(format!("upload-{}", uuid::Uuid::new_v4()));

        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        #[cfg(windows)]
        std::os::windows::fs::OpenOptionsExt::custom_flags(
            &mut options,
            windows_sys::Win32::Storage::FileSystem::FILE_FLAG_DELETE_ON_CLOSE,
        );
        let file = options.open(path.as_path())?;
        #[cfg(unix)]
        std::fs::remove_file(path)?;
        Ok::<_, system::error::Error>((folder, file))
    });

    let (folder, file) = nameless.await??;
    let mut file = File::from_std(file);
    let mut left = announced;
    while let Some(part) = parts.try_next().await? {
        let size = part.len() as u64;
        if missing_bytes(&folder, left.max(size)).is_some() {
            return Err(no_room("some space").into());
        }
        file.write_all(&part).await?;
        left = left.saturating_sub(size);
    }
    file.flush().await?;
    if missing_bytes(&folder, 0).is_some() {
        return Err(no_room("some space").into());
    }
    Ok(file)
}

fn no_room(space: &str) -> ApiError {
    let text = format!("This computer doesn't have enough free space to send this file. Free up {space}, then try again.");
    ApiError(StatusCode::PAYLOAD_TOO_LARGE, text)
}
