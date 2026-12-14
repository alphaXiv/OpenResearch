use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use async_trait::async_trait;
use orx_compute::kept::{kept_log, kept_page};
use serde_json::Value;

use super::{handle_of, lock, Backend, ByteRange, Engine, FileIdent, LogFile, LogPage, WatchedRun};
use crate::compute::RunRequest;
use crate::error::{anyhow, Result};
use crate::store::{RunStoreExt, Store, StoredRun};

#[async_trait]
pub trait Commands: Send + Sync {
    async fn run(&self, request: RunRequest, admission: Box<dyn Send>) -> Result<String>;
    fn backend(&self, run: &StoredRun) -> Result<Arc<dyn Backend>>;
    async fn cancel(
        &self,
        run: &StoredRun,
        reason: &str,
        stop: Option<&crate::store::StopContext>,
    ) -> Result<()>;
    async fn cleanup(&self, run: &WatchedRun) -> Result<Value>;
    async fn connect(
        &self,
        action: &str,
        args: &Value,
        prompt: Option<crate::engine::transport::Prompt>,
    ) -> Result<()>;
    fn follow_log(&self, run: &str) -> Result<Box<dyn Send>>;
    fn collect_signals_now(&self);
    fn host_states(&self, alias: &str) -> Vec<(String, crate::engine::transport::HostState)>;
    async fn retry_host(&self, alias: &str);
    fn host_target(&self, host: &str, slurm: bool) -> Result<crate::jobs::ssh::SshTarget>;
}

struct Served {
    engine: Arc<Engine>,
    commands: Arc<dyn Commands>,
    data_dir: PathBuf,
    store: Mutex<Store>,
}

static SERVED: OnceLock<Served> = OnceLock::new();

pub fn install(engine: Arc<Engine>, commands: Arc<dyn Commands>, data_dir: PathBuf) -> Result<()> {
    let store = Mutex::new(Store::open_at(data_dir.clone())?);
    SERVED
        .set(Served {
            engine,
            commands,
            data_dir,
            store,
        })
        .map_err(|_| anyhow!("The run engine is already installed"))
}

fn installed() -> Result<&'static Served> {
    SERVED
        .get()
        .ok_or_else(|| anyhow!("Run engine is not initialized"))
}

pub fn notices_queued(chats: Vec<String>) {
    if let (Ok(served), false) = (installed(), chats.is_empty()) {
        served
            .engine
            .bus
            .publish(super::bus::RunEvent::Notices { chats });
    }
}

pub fn flag_changed(run_id: String) {
    if let Ok(served) = installed() {
        served
            .engine
            .bus
            .publish(super::bus::RunEvent::FlagReview { run_id });
    }
}

pub fn flag_turn_changed(store: &Store, turn_id: &str) {
    match store.flag_wake_runs_for_turn(turn_id) {
        Ok(runs) => runs.into_iter().for_each(flag_changed),
        Err(error) => eprintln!("orx up: could not refresh flags for turn {turn_id}: {error:#}"),
    }
}

pub async fn cancel_run(
    run: &StoredRun,
    reason: &str,
    stop: Option<&crate::store::StopContext>,
) -> Result<()> {
    installed()?.commands.cancel(run, reason, stop).await
}

pub fn cancel_error(run_id: &str) -> Option<String> {
    installed().ok()?.engine.cancel_error(run_id)
}

pub async fn run_log(id: &str, range: ByteRange, expected: Option<FileIdent>) -> Result<LogPage> {
    let Ok(served) = installed() else {
        let data_dir = crate::store::data_dir();
        return kept_page(&kept_log(&data_dir, id)?, &range, expected.as_ref())?
            .ok_or_else(|| anyhow!("This computer keeps none of run {id}'s log"));
    };
    let read = read_log(
        &served.store,
        &served.data_dir,
        served.commands.as_ref(),
        id,
        range,
        expected,
    )
    .await;
    match read {
        Ok(Ok(page)) => Ok(page),
        Ok(Err(Unavailable { host, .. })) => Err(anyhow!(
            "The log is on {}, which is out of contact",
            host.as_deref().unwrap_or("the run's machine")
        )),
        Err(error) => Err(anyhow!("{error}")),
    }
}

pub struct Unavailable {
    pub host: Option<String>,
    pub since: i64,
    pub contact: &'static str,
}

pub enum LogError {
    Range,
    NotFound(&'static str),
    Refused(crate::error::Error),
    Failed(crate::error::Error),
}

impl From<crate::error::Error> for LogError {
    fn from(error: crate::error::Error) -> Self {
        Self::Failed(error)
    }
}

impl std::fmt::Display for LogError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Range => f.write_str("Choose a log range of at most 1 MiB"),
            Self::NotFound(message) => f.write_str(message),
            Self::Refused(error) => write!(f, "{error}"),
            Self::Failed(error) if crate::store::is_db_locked(error) => {
                f.write_str(crate::store::DB_BUSY)
            }
            Self::Failed(error) => write!(f, "{error:#}"),
        }
    }
}

pub async fn read_log(
    store: &Mutex<Store>,
    data_dir: &Path,
    commands: &dyn Commands,
    id: &str,
    range: ByteRange,
    expected: Option<FileIdent>,
) -> std::result::Result<std::result::Result<LogPage, Unavailable>, LogError> {
    if range.end < range.start || range.end - range.start > orx_host_proto::MAX_PAGE_LEN {
        return Err(LogError::Range);
    }
    let run = orx_projects::resolve::resolve_run(&lock(store), id)?;
    let terminal = crate::store::is_terminal_status(&run.status)
        && !lock(store).collection_pending(id, crate::store::CollectionKind::Log)?;
    let kept = kept_log(data_dir, id)?;
    match kept_page(&kept, &range, expected.as_ref())? {
        Some(LogPage::Data {
            len,
            ident,
            start,
            bytes,
            eof,
        }) => {
            let filled = start + bytes.len() as u64 == range.end;
            if !bytes.is_empty() || filled || eof && terminal {
                return Ok(Ok(LogPage::Data {
                    len,
                    ident,
                    start,
                    bytes,
                    eof: eof && (terminal || filled),
                }));
            }
        }
        Some(reset) => return Ok(Ok(reset)),
        None => {}
    }

    let legacy_log = data_dir.join("run-logs").join(format!("{id}.log"));
    if !crate::engine::is_engine_row(&run)
        && (legacy_log.is_file() || legacy_log.with_extension("cursor.json").is_file())
    {
        let snapshot = crate::jobs::ssh::service::logs::read_from(
            data_dir,
            id,
            range.start,
            range.end - range.start,
            None,
        )?;
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(snapshot.generation.as_bytes());
        let ident = FileIdent {
            dev: 0,
            ino: u64::from_be_bytes(digest[..8].try_into().unwrap()),
        };
        if snapshot.offset != range.start || expected.as_ref().is_some_and(|e| *e != ident) {
            return Ok(Ok(LogPage::Reset {
                info: Some(orx_host_proto::LogInfo {
                    ident,
                    len: snapshot.size,
                }),
            }));
        }
        let eof = snapshot.offset + snapshot.bytes.len() as u64 >= snapshot.size;
        return Ok(Ok(LogPage::Data {
            len: Some(snapshot.size),
            ident,
            start: range.start,
            bytes: snapshot.bytes,
            eof,
        }));
    }

    let Some(handle) = handle_of(&run) else {
        let message = if terminal {
            "This run never started, so it has no log"
        } else {
            "This run hasn't started yet, so it has no log"
        };
        return Err(LogError::NotFound(message));
    };
    let fetch = async {
        let backend = commands.backend(&run)?;
        let watched = WatchedRun {
            id: id.to_owned(),
            handle,
        };
        let page = backend
            .read_log(&watched, LogFile::Log, range, expected.as_ref())
            .await;
        if terminal {
            backend.unwatch(&watched).await;
        }
        page
    }
    .await;
    let error = match fetch {
        Ok(page) => return Ok(Ok(page)),
        Err(error) => error,
    };
    let transport = error.chain().any(|cause| {
        cause.downcast_ref::<std::io::Error>().is_some_and(|error| {
            matches!(
                error.kind(),
                std::io::ErrorKind::ConnectionRefused
                    | std::io::ErrorKind::ConnectionAborted
                    | std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::NotConnected
                    | std::io::ErrorKind::BrokenPipe
                    | std::io::ErrorKind::TimedOut
            )
        }) || cause
            .downcast_ref::<reqwest::Error>()
            .is_some_and(|error| error.is_connect() || error.is_timeout())
    });
    let state = error
        .downcast_ref::<crate::engine::transport::Unavailable>()
        .map(|error| &error.state);
    if state.is_none() && !transport {
        return Err(LogError::Refused(error));
    }
    let contact =
        if state.is_some_and(|state| state.status == crate::engine::transport::Status::NeedsAuth) {
            "needs_auth"
        } else {
            "unreachable"
        };
    let since = state
        .map(|state| state.since_ms)
        .filter(|since| *since > 0)
        .unwrap_or_else(crate::store::now_ms);
    let host = crate::plane::run_host(&lock(store), &run).ok().flatten();
    Ok(Err(Unavailable {
        host,
        since,
        contact,
    }))
}

impl orx_system::command::IntoErrorBody for Unavailable {
    fn into_error_body(
        self,
    ) -> (
        orx_system::command::StatusCode,
        orx_system::command::ErrorBody,
    ) {
        (
            orx_system::command::StatusCode::SERVICE_UNAVAILABLE,
            orx_system::command::ErrorBody::Unavailable(orx_system::command::PageUnavailable {
                error: "Page not on this computer",
                host: self.host,
                since: self.since,
                contact: self.contact,
            }),
        )
    }
}

const MAX_REASON: usize = 2048;

pub fn exp_cancel_stop(
    chat_session_id: Option<&str>,
    reason: Option<&str>,
) -> std::result::Result<(String, crate::store::StopContext), String> {
    let reason = reason.map(str::trim);
    if let Some(reason) = reason.filter(|r| r.is_empty() || r.len() > MAX_REASON) {
        return Err(format!(
            "--reason must be 1 to {MAX_REASON} bytes of text (got {} bytes).",
            reason.len()
        ));
    }
    let asked = match chat_session_id {
        Some(id) => format!("Cancel requested by agent session {id} with `orx exp cancel`"),
        None => "Cancel requested with `orx exp cancel`".into(),
    };
    let words = match reason {
        Some(reason) => format!("{asked}: {reason}"),
        None => format!("{asked}."),
    };
    let by = match chat_session_id {
        Some(_) => crate::store::StopBy::Agent,
        None => crate::store::StopBy::User,
    };
    let stop = crate::store::StopContext {
        reason: reason.map(str::to_owned),
        ..crate::store::StopContext::by(by)
    };
    Ok((words, stop))
}
