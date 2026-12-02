#![expect(
    clippy::await_holding_invalid_type,
    reason = "tokio guards held across awaits, not yet reworked (ORX-872)"
)]

use crate::engine::clock::Clock;
use crate::engine::handle::ApiAccount;
use crate::engine::*;
use crate::error::{anyhow, Result};
use async_trait::async_trait;
use futures::{stream, StreamExt};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::File;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

type ProviderFactory = fn(&ApiAccount, Arc<dyn Clock>, PathBuf) -> Result<Arc<dyn Backend>>;

pub struct Provider {
    pub kind: &'static str,
    pub build: ProviderFactory,
}

pub fn provider(kind: &str) -> Result<&'static Provider> {
    super::PROVIDERS
        .iter()
        .find(|provider| provider.kind == kind)
        .ok_or_else(|| anyhow!("Unknown API provider {kind}"))
}

pub fn handle(intent: &RunIntent, ids: Vec<String>) -> Handle {
    Handle::Api {
        provider: intent.launch.kind.clone(),
        account: ApiAccount {
            target: intent.launch.target.clone(),
            context: intent.launch.options["context"].as_str().map(str::to_owned),
        },
        ids,
    }
}

pub fn id<'a>(
    run: &'a WatchedRun,
    kind: &str,
    target: Option<&str>,
    context: Option<&str>,
) -> Result<&'a str> {
    let id = match &run.handle {
        Handle::Api {
            provider,
            account,
            ids,
        } if provider == kind
            && (target.is_none() || account.target.as_deref() == target)
            && (target.is_none() || account.context.as_deref() == context) =>
        {
            ids.first().map(String::as_str)
        }
        Handle::Legacy { descriptor }
            if descriptor.kind == kind
                && (target.is_none() || descriptor.namespace.as_deref() == target)
                && (target.is_none() || descriptor.context.as_deref() == context) =>
        {
            descriptor.job_id.as_deref()
        }
        _ => return Err(anyhow!("Run does not belong to this {kind} account")),
    };
    id.filter(|id| !id.is_empty())
        .ok_or_else(|| anyhow!("API handle has no job id"))
}

#[async_trait]
pub trait Api: Send + Sync {
    type Cursor: Clone + Default + Send + Serialize + DeserializeOwned + 'static;
    async fn launch(&self, intent: &RunIntent, fence: &Fence<'_>) -> Result<Handle, LaunchError>;
    async fn recover(&self, intent: &RunIntent) -> Recovery;
    async fn inspect(&self, run: &WatchedRun) -> Result<Observation>;
    async fn cancel(&self, run: &WatchedRun) -> Result<()>;
    async fn finish(&self, _run: &WatchedRun) -> Result<()> {
        Ok(())
    }
    async fn quote(&self, _run: &WatchedRun, _launch: &LaunchSpec) -> Result<Option<Quote>> {
        Ok(None)
    }
    /// Hands `sink` the bytes past `cursor` as they arrive, and says whether the stream closed
    /// before `window` ran out. An error means nothing reached `sink`. A cursor given with the
    /// bytes is where a later engine continues after them, saved beside the spool.
    async fn logs(
        &self,
        run: &WatchedRun,
        cursor: &mut Self::Cursor,
        window: Duration,
        sink: &mut (dyn for<'b, 'c> FnMut(&'b [u8], Option<&'c Self::Cursor>) + Send),
    ) -> Result<bool>;
    /// Where to continue a spool of `len` bytes that an earlier engine of this format left
    /// without a saved cursor; `None` starts it over.
    fn resume(_len: u64) -> Option<Self::Cursor> {
        None
    }
}

const PAGE_STREAM_WAIT: Duration = Duration::from_millis(20);
const DRAIN_WINDOW: Duration = Duration::from_secs(60);
/// How long one draining stream may stay open across callers' windows.
const DRAIN_STREAM_LIMIT: Duration = Duration::from_secs(24 * 60 * 60);
/// How long a provider stream may go without log data before it is reopened from its resume
/// point, since a stalled stream can keep sending keep-alives.
pub const STREAM_IDLE: Duration = Duration::from_secs(120);

/// Where a provider run's log is spooled as it arrives; pages and final collection read it.
pub fn spool_path(directory: &Path, run: &str) -> Result<PathBuf> {
    super::local::signals::validate_run(run)?;
    Ok(directory.join(format!("{run}.spool.log")))
}

/// The spool's first `len` bytes and the cursor that continues past them, written after those
/// bytes so it may lag the spool but never lead it. Saved as `null` when a spool starts, so a
/// spool with no file beside it is one an older orx wrote in lines, not the provider's bytes.
#[derive(Serialize, Deserialize)]
struct Checkpoint<C> {
    len: u64,
    cursor: C,
}

fn checkpoint_path(spool: &Path) -> PathBuf {
    spool.with_extension("json")
}

fn save_checkpoint<C: Serialize>(spool: &Path, saved: Option<Checkpoint<C>>) -> Result<()> {
    let path = checkpoint_path(spool);
    let part = path.with_extension("json.part");
    std::fs::write(&part, serde_json::to_vec(&saved)?)?;
    std::fs::rename(&part, &path)?;
    Ok(())
}

/// A provider log on disk, from the stream position `cursor` reached. A new engine continues
/// it when the provider can say where, and otherwise starts it over.
struct Spool<C> {
    path: PathBuf,
    /// `None` once the run is forgotten, so an aborted stream writes nothing more.
    file: Option<File>,
    len: u64,
    cursor: C,
    error: Option<String>,
    complete: bool,
    /// Final collection needs a pass started after the terminal observation.
    generation: u64,
    drain: Option<tokio::task::AbortHandle>,
}

impl<C> Spool<C> {
    /// A failed append leaves none of its bytes behind.
    fn append(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        let Some(file) = &mut self.file else {
            return Ok(());
        };
        file.seek(SeekFrom::Start(self.len))?;
        if let Err(error) = file.write_all(bytes) {
            file.set_len(self.len)?;
            return Err(error);
        }
        self.len += bytes.len() as u64;
        Ok(())
    }

    /// Drops what was appended past `len`.
    fn truncate(&mut self, len: u64) -> std::io::Result<()> {
        if let Some(file) = &self.file {
            file.set_len(len)?;
        }
        self.len = len;
        Ok(())
    }

    /// Stops the drain; it writes nothing more, as it may be mid-write when aborted.
    fn forget(&mut self) {
        self.file = None;
        if let Some(drain) = self.drain.take() {
            drain.abort();
        }
    }
}

type Shared<C> = Arc<std::sync::Mutex<Spool<C>>>;
type Drain = tokio::task::JoinHandle<Result<bool>>;

/// One run's spool, and the stream draining it through the end. The stream outlives a
/// caller's window, since reopening would replay the history and meet the same pauses again.
struct Log<C> {
    spool: Shared<C>,
    drain: tokio::sync::Mutex<Option<Drain>>,
}

impl<C> Drop for Log<C> {
    fn drop(&mut self) {
        lock(&self.spool).forget();
    }
}

fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub struct Adapter<A: Api> {
    account: Arc<A>,
    clock: Arc<dyn Clock>,
    spools: PathBuf,
    next_observe: tokio::sync::Mutex<Duration>,
    logs: std::sync::Mutex<HashMap<String, Arc<Log<A::Cursor>>>>,
    drain_window: Duration,
}

impl<A: Api + 'static> Adapter<A> {
    pub fn new(account: A, clock: Arc<dyn Clock>, spools: PathBuf) -> Self {
        Self {
            account: Arc::new(account),
            clock,
            spools,
            next_observe: tokio::sync::Mutex::new(Duration::ZERO),
            logs: std::sync::Mutex::default(),
            drain_window: DRAIN_WINDOW,
        }
    }

    fn log(&self, run: &WatchedRun) -> Result<Arc<Log<A::Cursor>>> {
        let mut logs = lock(&self.logs);
        if let Some(log) = logs.get(&run.id) {
            return Ok(log.clone());
        }
        let path = spool_path(&self.spools, &run.id)?;
        std::fs::create_dir_all(&self.spools)?;
        let (file, len, cursor) = match Self::reopen(&path)? {
            Some(kept) => kept,
            None => {
                let mut options = std::fs::OpenOptions::new();
                options.create(true).truncate(true).write(true);
                #[cfg(unix)]
                std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
                match std::fs::remove_file(checkpoint_path(&path)) {
                    Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                        return Err(error.into())
                    }
                    _ => {}
                }
                // Create before replacing the old spool so its inode cannot be reused.
                let part = path.with_extension("log.part");
                let file = options.open(&part)?;
                std::fs::rename(&part, &path)?;
                save_checkpoint::<A::Cursor>(&path, None)?;
                (file, 0, A::Cursor::default())
            }
        };
        let log = Arc::new(Log {
            spool: Arc::new(std::sync::Mutex::new(Spool {
                path,
                len,
                file: Some(file),
                cursor,
                error: None,
                complete: false,
                generation: 0,
                drain: None,
            })),
            drain: tokio::sync::Mutex::new(None),
        });
        logs.insert(run.id.clone(), log.clone());
        Ok(log)
    }

    /// The spool an earlier engine left, cut back to the length its cursor continues from.
    fn reopen(path: &Path) -> Result<Option<(File, u64, A::Cursor)>> {
        let file = match std::fs::OpenOptions::new().write(true).open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let len = file.metadata()?.len();
        let saved = match std::fs::read(checkpoint_path(path)) {
            Ok(bytes) => match serde_json::from_slice::<Option<Checkpoint<A::Cursor>>>(&bytes) {
                Ok(Some(saved)) if saved.len <= len => Some((saved.len, saved.cursor)),
                Ok(Some(_)) => None,
                Ok(None) => A::resume(len).map(|cursor| (len, cursor)),
                Err(error) => {
                    eprintln!(
                        "orx up: starting the provider log {} over, since its saved position \
                         is unreadable: {error}",
                        path.display()
                    );
                    None
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        let Some((len, cursor)) = saved else {
            return Ok(None);
        };
        file.set_len(len)?;
        Ok(Some((file, len, cursor)))
    }
}

#[async_trait]
impl<A: Api + 'static> Backend for Adapter<A> {
    async fn launch(&self, intent: &RunIntent, fence: &Fence<'_>) -> Result<Handle, LaunchError> {
        self.account.launch(intent, fence).await
    }

    async fn recover(&self, intent: &RunIntent) -> Recovery {
        self.account.recover(intent).await
    }

    async fn quote(&self, run: &WatchedRun, launch: &LaunchSpec) -> Result<Option<Quote>> {
        self.account.quote(run, launch).await
    }

    async fn observe(&self, runs: &[WatchedRun], budget: Duration) -> Vec<(String, Observation)> {
        let mut next = self.next_observe.lock().await;
        let now = self.clock.monotonic();
        if now < *next || runs.is_empty() {
            return vec![];
        }
        *next = now + Duration::from_secs(10);
        drop(next);
        let work: Vec<_> = runs
            .iter()
            .map(|run| async move {
                let result = tokio::time::timeout(budget, self.account.inspect(run)).await;
                let observation = match result {
                    Ok(Ok(observation)) => observation,
                    Ok(Err(error)) => observation_error(error),
                    Err(_) => Observation::Unreachable {
                        cause: "Provider observation timed out".into(),
                    },
                };
                let reachable = !matches!(
                    observation,
                    Observation::Unreachable { .. }
                        | Observation::Unreconciled { .. }
                        | Observation::NeedsAuth { .. }
                );
                let settled = observation.ends_run();
                let mut observations = vec![(run.id.clone(), observation)];
                if settled {
                    observations
                        .push((run.id.clone(), Observation::Lingering { pids: Vec::new() }));
                }
                // Every reachable run's log streams whether or not anyone reads it, since a
                // provider's replay at the end may keep only its newest part, and a run first
                // seen ended still has its last signals folded.
                if let Some(Ok(log)) = reachable.then(|| self.log(run)) {
                    {
                        let mut spool = lock(&log.spool);
                        spool.generation += 1;
                        spool.complete = false;
                    }
                    let _ = tokio::time::timeout(PAGE_STREAM_WAIT, self.drain_log(run)).await;
                    let len = lock(&log.spool).len;
                    observations.push((run.id.clone(), Observation::Log { len }));
                }
                observations
            })
            .collect();
        stream::iter(work)
            .buffer_unordered(8)
            .flat_map(stream::iter)
            .collect()
            .await
    }

    async fn finish(&self, run: &WatchedRun) -> Result<()> {
        self.account.finish(run).await
    }

    /// A finished run's spool goes with it; a later read starts a new one.
    async fn unwatch(&self, run: &WatchedRun) {
        self.forget_logs(&|id| id == run.id);
        if let Ok(path) = spool_path(&self.spools, &run.id) {
            let _ = std::fs::remove_file(checkpoint_path(&path));
            let _ = std::fs::remove_file(path);
        }
    }

    /// Their drains stop and write nothing more; spool files stay for whoever keeps or deletes
    /// them.
    fn forget_logs(&self, forgotten: &dyn Fn(&str) -> bool) {
        lock(&self.logs).retain(|id, log| {
            if !forgotten(id) {
                return true;
            }
            lock(&log.spool).forget();
            false
        });
    }

    async fn drain_log(&self, run: &WatchedRun) -> Result<()> {
        let log = self.log(run)?;
        let mut drain = log.drain.lock().await;
        loop {
            if lock(&log.spool).complete {
                return Ok(());
            }
            let task = match &mut *drain {
                Some(task) => task,
                None => {
                    let (account, run, spool) =
                        (self.account.clone(), run.clone(), log.spool.clone());
                    let (mut cursor, start, generation) = {
                        let spool = lock(&spool);
                        (spool.cursor.clone(), spool.len, spool.generation)
                    };
                    let task = tokio::spawn(async move {
                        let mut failed = None;
                        let mut saved: Option<(u64, A::Cursor)> = None;
                        let mut sink = |chunk: &[u8], next: Option<&A::Cursor>| {
                            let mut spool = lock(&spool);
                            // A forgotten spool takes no bytes, so no cursor past them either.
                            if failed.is_some() || spool.file.is_none() {
                                return;
                            }
                            failed = match (spool.append(chunk), next) {
                                (Ok(()), Some(next)) => {
                                    let error = save_checkpoint(
                                        &spool.path,
                                        Some(Checkpoint {
                                            len: spool.len,
                                            cursor: next,
                                        }),
                                    )
                                    .err();
                                    if error.is_none() {
                                        saved = Some((spool.len, next.clone()));
                                    }
                                    error
                                }
                                (written, _) => written.err().map(Into::into),
                            };
                        };
                        let closed = account
                            .logs(&run, &mut cursor, DRAIN_STREAM_LIMIT, &mut sink)
                            .await;
                        let mut spool = lock(&spool);
                        match (closed, failed) {
                            (Ok(closed), None) => {
                                spool.cursor = cursor;
                                spool.complete = closed && generation == spool.generation;
                                spool.error = None;
                                Ok(closed)
                            }
                            // What it appended past the last saved position goes.
                            (closed, failed) => {
                                if let Some((len, cursor)) = saved {
                                    spool.truncate(len)?;
                                    spool.cursor = cursor;
                                } else {
                                    spool.truncate(start)?;
                                }
                                Err(failed.unwrap_or_else(|| closed.unwrap_err()))
                            }
                        }
                    });
                    lock(&log.spool).drain = Some(task.abort_handle());
                    drain.insert(task)
                }
            };
            let Ok(joined) = tokio::time::timeout(self.drain_window, task).await else {
                return Err(anyhow!("The provider log is still streaming its history"));
            };
            *drain = None;
            let mut spool = lock(&log.spool);
            spool.drain = None;
            match joined {
                Ok(Ok(true)) => {}
                outcome => {
                    let error = match outcome {
                        Ok(Ok(_)) => anyhow!("The provider log stopped short of its end"),
                        Ok(Err(error)) => error,
                        Err(error) => anyhow!("Provider log drain stopped: {error}"),
                    };
                    spool.error = Some(error.to_string());
                    return Err(error);
                }
            }
        }
    }

    async fn cancel(&self, run: &WatchedRun) -> CancelOutcome {
        match self.account.cancel(run).await {
            Ok(()) => CancelOutcome::Pending,
            Err(error) => CancelOutcome::Undelivered {
                detail: error.to_string(),
            },
        }
    }

    async fn signals(
        &self,
        run: &WatchedRun,
        terminal: bool,
        previous: Option<&orx_signals::Snapshot>,
    ) -> Result<Option<(orx_signals::Snapshot, Option<(i64, i64)>)>> {
        // Opening one here would reopen a spool forgotten for collection or deletion.
        let Some(log) = lock(&self.logs).get(&run.id).cloned() else {
            return Err(anyhow!("Run {}'s provider log is not being read", run.id));
        };
        let spools = self.spools.clone();
        let now = self.clock.wall_ms();
        let run_id = run.id.clone();
        let held = previous.cloned();
        let scanned = tokio::task::spawn_blocking(move || -> Result<orx_signals::Snapshot> {
            use super::local::signals::{configured, load, note_replaced, resumes, scan};
            // Appends and cuts wait, so the scan reads one state of the spool.
            let spool = lock(&log.spool);
            if let Some(error) = &spool.error {
                return Err(anyhow!("Run {run_id} provider log: {error}"));
            }
            let data = spools
                .parent()
                .ok_or_else(|| anyhow!("Spool root has no data directory"))?;
            let path = data.join("run-signals").join(format!("{run_id}.json"));
            let info = match super::local::log::read(
                &spool.path,
                None,
                &ByteRange { start: 0, end: 0 },
                None,
            )? {
                LogPage::Data { ident, len, .. } => len.map(|len| (ident, len)),
                LogPage::Reset { info } => info.map(|info| (info.ident, info.len)),
            };
            let hash = configured(&path)?.0.hash();
            let reconfigured = held.as_ref().is_some_and(|held| held.config_hash != hash);
            let mut rebuild = false;
            if let (Some((ident, len)), Some(held)) = (&info, &held) {
                rebuild =
                    held.has_signals() && !resumes(held, &run_id, &spool.path, ident, *len, &hash)?;
                // The checkpoint the scan continues: a rebuild under way resumes its own.
                let staged = match rebuild.then(|| load(&path.with_extension("replay"))) {
                    Some(Err(e)) if e.kind() == std::io::ErrorKind::InvalidData => None,
                    staged => staged.transpose()?.flatten(),
                };
                let continued = staged.as_ref().unwrap_or(held);
                let identity = String::from(ident.clone());
                // A spool cut back to the provider's saved position is being fetched again,
                // and the bytes past it may come back the same: nothing is known until then.
                let cut = continued.cursor.ident == identity && *len < continued.cursor.offset;
                if cut && !(terminal && spool.complete) {
                    return Err(anyhow!(
                        "Run {run_id}'s provider log is being fetched again: it has {len} of \
                         the {} bytes already read",
                        continued.cursor.offset
                    ));
                }
            }
            let target = if rebuild {
                path.with_extension("replay")
            } else {
                path
            };
            let scanned = scan(
                &spool.path,
                &target,
                &run_id,
                terminal && spool.complete,
                now,
                None,
            )?;
            let Some(mut snapshot) = scanned else {
                return Err(anyhow!(
                    "Run {run_id}'s provider log spool {} is missing",
                    spool.path.display()
                ));
            };
            if rebuild && !reconfigured {
                let read = snapshot.cursor.offset;
                note_replaced(&mut snapshot, read);
            }
            Ok(snapshot)
        })
        .await??;
        Ok(Some((scanned, None)))
    }

    async fn read_log(
        &self,
        run: &WatchedRun,
        file: LogFile,
        range: ByteRange,
        ident: Option<&FileIdent>,
    ) -> Result<LogPage> {
        if file != LogFile::Log {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "Provider has no notify file",
            )
            .into());
        }
        let log = self.log(run)?;
        let deadline = tokio::time::Instant::now() + crate::config::paced(Duration::from_secs(2));
        loop {
            let _ = tokio::time::timeout(PAGE_STREAM_WAIT, self.drain_log(run)).await;
            let (len, error, path, complete) = {
                let spool = lock(&log.spool);
                (
                    spool.len,
                    spool.error.clone(),
                    spool.path.clone(),
                    spool.complete,
                )
            };
            if let Some(error) = error.filter(|_| len == 0) {
                return Err(anyhow!("{error}"));
            }
            if len > 0 || complete {
                return Ok(super::local::log::read(&path, ident, &range, None)?);
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(anyhow!(
                    "Provider log stream timed out before receiving any bytes"
                ));
            }
        }
    }
}

/// Hands `sink` each line of a stream, counting them into `received`.
pub fn lines<'a, C>(
    sink: &'a mut (dyn for<'b, 'c> FnMut(&'b [u8], Option<&'c C>) + Send),
    received: &'a mut u64,
) -> impl FnMut(&str) + Send + 'a {
    |line| {
        sink(format!("{line}\n").as_bytes(), None);
        *received += 1;
    }
}

/// An error means none of the stream's `received` lines arrived.
pub fn closed<T>(
    outcome: Result<Result<T>, tokio::time::error::Elapsed>,
    received: u64,
) -> Result<Option<T>> {
    match outcome {
        Ok(Ok(value)) => Ok(Some(value)),
        Ok(Err(error)) if received == 0 => Err(error),
        _ if received == 0 => Err(anyhow!(
            "Provider log stream timed out before receiving any bytes"
        )),
        _ => Ok(None),
    }
}

fn observation_error(error: crate::error::Error) -> Observation {
    let cause = error.to_string();
    let detail = cause.to_ascii_lowercase();
    let http_auth = error
        .downcast_ref::<reqwest::Error>()
        .and_then(reqwest::Error::status)
        .is_some_and(|status| matches!(status.as_u16(), 401 | 403));
    let sdk_auth = [
        "http 401:",
        "http 403:",
        "not authorized",
        "modal.exception.autherror:",
        "status.unauthenticated",
        "status.permission_denied",
        "error from server (unauthorized)",
        "error from server (forbidden)",
        "you must be logged in to the server",
    ]
    .iter()
    .any(|rejection| detail.contains(rejection));

    if http_auth || sdk_auth {
        Observation::NeedsAuth { cause }
    } else {
        Observation::Unreachable { cause }
    }
}

pub fn stage(
    stage: &str,
    message: Option<String>,
    exit_code: Option<i32>,
    started_at: Option<i64>,
    finished_at: Option<i64>,
) -> Observation {
    match stage {
        "COMPLETED" | "ERROR" | "FAILED" if exit_code.is_some() => Observation::Exited {
            started_at,
            finished_at,
            code: exit_code,
            signal: None,
        },
        "COMPLETED" => Observation::Exited {
            started_at,
            finished_at,
            code: Some(0),
            signal: None,
        },
        "ERROR" | "FAILED" => Observation::Failed {
            started_at,
            finished_at,
            reason: message.unwrap_or_else(|| stage.into()),
        },
        "CANCELED" | "CANCELLED" => Observation::Cancelled {
            started_at,
            finished_at,
            code: exit_code,
            signal: None,
        },
        "DELETED" | "GONE" => Observation::Gone {
            reason: "Outcome unavailable: the job was deleted before orx recorded its outcome"
                .into(),
        },
        "RUNNING" => Observation::Running { started_at },
        _ => Observation::Queued { detail: message },
    }
}

pub fn rejected(error: impl std::fmt::Display) -> LaunchError {
    LaunchError::Rejected {
        reason: error.to_string(),
    }
}

pub fn interrupted(error: impl std::fmt::Display) -> LaunchError {
    LaunchError::Interrupted {
        detail: error.to_string(),
    }
}

/// Whether an HTTP status refuses a launch for certain, so a retry would be refused too: a 4xx
/// other than a timeout, a conflict (the job may already exist) or a rate limit.
pub fn refuses(status: u16) -> bool {
    (400..500).contains(&status) && !matches!(status, 408 | 409 | 429)
}

/// A provider client's launch error: rejected when the provider refused it for certain.
pub fn launch_error(error: crate::error::Error) -> LaunchError {
    let refused = error
        .downcast_ref::<crate::jobs::Refused>()
        .is_some_and(|refused| refused.status.is_none_or(refuses));
    if refused {
        rejected(error)
    } else {
        interrupted(error)
    }
}

pub fn unknown(error: impl std::fmt::Display) -> Recovery {
    Recovery::Unknown {
        detail: error.to_string(),
    }
}
