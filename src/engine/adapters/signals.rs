#![expect(
    clippy::await_holding_invalid_type,
    reason = "tokio guards held across awaits, not yet reworked (ORX-872)"
)]

use super::local::signals::{
    configure, load, note_replaced, publish as publish_snapshot, validate_run,
};
use crate::engine::runtime::Key;
use crate::engine::{Backend, ByteRange, FileIdent, LogFile, LogPage, WatchedRun};
use crate::error::{anyhow, bail, Result};
use orx_signals::{Config, Patterns, Snapshot};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

pub(crate) const REFOLD_FAILED: &str = "refold_failed";

fn collection_lock(path: &Path) -> Result<Arc<tokio::sync::Mutex<()>>> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Weak<tokio::sync::Mutex<()>>>>> = OnceLock::new();
    let mut locks = LOCKS
        .get_or_init(Mutex::default)
        .lock()
        .map_err(|_| anyhow!("Signal collection lock registry is poisoned"))?;
    locks.retain(|_, lock| lock.strong_count() > 0);
    let entry = locks.entry(path.to_path_buf()).or_default();
    if let Some(lock) = entry.upgrade() {
        return Ok(lock);
    }
    let lock = Arc::new(tokio::sync::Mutex::new(()));
    *entry = Arc::downgrade(&lock);
    Ok(lock)
}

fn checkpoint_lock(path: &Path) -> std::io::Result<fd_lock::RwLock<std::fs::File>> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    Ok(fd_lock::RwLock::new(
        options.open(path.with_extension("lock"))?,
    ))
}

/// The laptop's one place to publish a run's checkpoint, and whether `snapshot` is now the
/// published one. A checkpoint is never replaced by one that knows less: another generation
/// that covers fewer bytes is a rebuild, kept as a staging checkpoint beside the published one
/// until it covers them. Meanwhile the published one stands, marked rebuilding; if the rebuild
/// ends first, it stands marked as not read to the end and the staging one goes. Identity is
/// not compared: a spool refetched with other bytes keeps it.
pub(crate) fn publish(path: &Path, snapshot: &Snapshot) -> std::io::Result<bool> {
    let mut lock = checkpoint_lock(path)?;
    let _guard = lock.try_write()?;
    let staging = path.with_extension("replay");
    let held = load(path)?;
    let rebuilt = held
        .as_ref()
        .is_some_and(|held| held.generation != snapshot.generation);
    let Some(mut held) = held.filter(|held| knows_less(snapshot, held)) else {
        publish_snapshot(path, snapshot)?;
        crate::engine::monitor::hand_over(path, snapshot);
        // Also what a crash after an earlier promotion left behind.
        if rebuilt || !rebuilding(snapshot) {
            remove_staging(&staging)?;
        }
        return Ok(true);
    };
    let before = held.clone();
    if finished(snapshot) {
        held.remove_reason("rebuilding");
        set_aside(&mut held, true);
    } else {
        publish_snapshot(&staging, snapshot)?;
        held.coverage.add_reason("rebuilding");
    }
    if held != before {
        publish_snapshot(path, &held)?;
        crate::engine::monitor::hand_over(path, &held);
    }
    if finished(snapshot) {
        remove_staging(&staging)?;
    }
    Ok(false)
}

fn remove_staging(staging: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(staging) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Marks a checkpoint whose log was not read to the end; `last` when nothing will read further.
/// Whether that changed it.
fn set_aside(held: &mut Snapshot, last: bool) -> bool {
    let before = held.clone();
    held.coverage.add_reason("log_replaced");
    if last && !finished(held) {
        held.extra.insert("terminal".into(), true.into());
        held.rev += 1;
    }
    *held != before
}

fn rebuilding(snapshot: &Snapshot) -> bool {
    snapshot.coverage.reasons.iter().any(|r| r == "rebuilding")
}

fn finished(snapshot: &Snapshot) -> bool {
    snapshot.extra.get("terminal") == Some(&serde_json::Value::Bool(true))
}

fn knows_less(new: &Snapshot, held: &Snapshot) -> bool {
    let covered = |&(from, to): &(u64, u64)| {
        new.coverage
            .ranges
            .iter()
            .any(|&(start, end)| start <= from && to <= end)
    };
    new.generation != held.generation
        && held.has_signals()
        && !held.coverage.ranges.iter().all(covered)
}

/// Older serve and adopted supervisors expose only the frozen byte-page log API.
pub(crate) async fn collect(
    data: &Path,
    backend: &dyn Backend,
    run: &WatchedRun,
    terminal: bool,
    now: i64,
    desired: impl Fn() -> Result<Config>,
) -> Result<bool> {
    collect_from(data, Some(backend), run, terminal, now, None, desired).await
}

/// One pass over the kept log: it reads until `deadline`, at least one page, and publishes once.
pub(crate) async fn collect_kept(
    data: &Path,
    run: &WatchedRun,
    now: i64,
    as_of: i64,
    deadline: tokio::time::Instant,
    run_duration: Option<Duration>,
    desired: impl Fn() -> Result<Config>,
) -> Result<bool> {
    let kept = KeptFold {
        as_of,
        deadline,
        run_duration,
    };
    collect_from(data, None, run, true, now, Some(kept), desired).await
}

struct KeptFold {
    as_of: i64,
    deadline: tokio::time::Instant,
    run_duration: Option<Duration>,
}

async fn page(
    data: &Path,
    backend: Option<&dyn Backend>,
    run: &WatchedRun,
    range: ByteRange,
    ident: Option<&FileIdent>,
) -> Result<LogPage> {
    if let Some(backend) = backend {
        return backend.read_log(run, LogFile::Log, range, ident).await;
    }
    let kept = crate::commands::up::api_v2::kept_log(data, &run.id)?;
    let Some(last) = kept.last() else {
        return Ok(LogPage::Reset { info: None });
    };
    // The host's identity, so a checkpoint the host folded resumes over the bytes kept from it.
    let actual = last.ident.clone();
    let len = last.offset + last.len;
    if range.start > len || ident.is_some_and(|e| *e != actual) {
        return Ok(LogPage::Reset {
            info: Some(orx_host_proto::LogInfo { ident: actual, len }),
        });
    }
    // A fold reads on from the next kept byte; the page's start says what it skipped.
    let start = kept
        .iter()
        .find(|r| range.start < r.offset + r.len)
        .map_or(len, |r| r.offset.max(range.start));
    let skipped = ByteRange {
        start,
        end: range.end.max(start),
    };
    let bytes = match crate::commands::up::api_v2::kept_page(&kept, &skipped, Some(&actual))? {
        Some(LogPage::Data { bytes, .. }) => bytes,
        Some(LogPage::Reset { .. }) => {
            bail!("Run {}'s saved log has more than one identity", run.id)
        }
        None => Vec::new(),
    };
    Ok(LogPage::Data {
        ident: actual,
        start,
        len: Some(len),
        eof: start + bytes.len() as u64 == len,
        bytes,
    })
}

/// Whether `old` is a fold of the log at `ident` that reading on from its cursor continues.
async fn continues(
    data: &Path,
    backend: Option<&dyn Backend>,
    run: &WatchedRun,
    old: &Snapshot,
    ident: &FileIdent,
    len: Option<u64>,
) -> Result<bool> {
    let same = old.cursor.ident == String::from(ident.clone())
        && len.is_none_or(|len| old.cursor.offset <= len)
        && (!finished(old) || len == Some(old.cursor.offset));
    let Some(anchor) = old
        .extra
        .get("anchorBase64")
        .and_then(serde_json::Value::as_str)
        .filter(|_| same)
    else {
        return Ok(same);
    };
    use base64::Engine;
    let expected = base64::engine::general_purpose::STANDARD.decode(anchor)?;
    let start = old.cursor.offset.saturating_sub(expected.len() as u64);
    let kept_anchor = backend.is_some()
        || crate::commands::up::api_v2::kept_log(data, &run.id)?
            .iter()
            .any(|r| r.offset <= start && old.cursor.offset <= r.offset + r.len);
    // A cursor inside a gap the laptop did not keep resumes on identity alone.
    if !kept_anchor {
        return Ok(true);
    }
    let range = ByteRange {
        start,
        end: old.cursor.offset,
    };
    let page = page(data, backend, run, range, Some(ident)).await?;
    Ok(matches!(page, LogPage::Data { bytes, .. } if bytes == expected))
}

async fn collect_from(
    data: &Path,
    backend: Option<&dyn Backend>,
    run: &WatchedRun,
    terminal: bool,
    now: i64,
    kept: Option<KeptFold>,
    desired: impl Fn() -> Result<Config>,
) -> Result<bool> {
    validate_run(&run.id)?;
    let directory = data.join("run-signals");
    std::fs::create_dir_all(&directory)?;
    let path = std::fs::canonicalize(directory)?.join(format!("{}.json", run.id));
    let lock = collection_lock(&path)?;
    let _guard = lock.lock().await;
    let previous = match load(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::InvalidData => {
            let mut lock = checkpoint_lock(&path)?;
            let _guard = lock.try_write()?;
            // A scanner whose caller timed out can still have published in the meantime.
            match load(&path) {
                Err(error) if error.kind() == std::io::ErrorKind::InvalidData => {
                    let reason = format!(
                        "Couldn't read the saved progress in {}. OpenResearch is trying to rebuild it from the run log.",
                        path.display()
                    );
                    availability(data, &run.id, "unavailable", Some(&reason))?;
                    let damaged =
                        path.with_extension(format!("corrupt-{}.json", uuid::Uuid::new_v4()));
                    std::fs::rename(&path, &damaged)?;
                    eprintln!(
                        "orx up: run {}: unreadable signal checkpoint. {error}. Retained at {}",
                        run.id,
                        damaged.display()
                    );
                    None
                }
                result => result?,
            }
        }
        result => result?,
    };
    let previous_error = previous
        .as_ref()
        .and_then(|s| s.extra.get("collectionError"))
        .cloned();
    let config = desired()?;
    let hash = config.hash();
    // A host folds with the patterns it was given; one folded under others is given these.
    let reconfigured = previous
        .as_ref()
        .map_or(!config.patterns.is_empty(), |p| p.config_hash != hash);
    let native = if let Some(backend) = backend {
        let key = Key::of_handle(&run.handle);
        if matches!(key, Ok(Key::Local | Key::Api { .. }))
            && (!config.patterns.is_empty() || path.with_extension("config.json").try_exists()?)
        {
            // The shared scanner reads the applied config beside its checkpoint.
            configure(&path, &config)?;
        }
        if reconfigured {
            backend.configure_signals(run, &config).await?;
        }
        // The local scanner publishes directly. Stage its replay until it covers the old fold.
        if matches!(key, Ok(Key::Local)) && reconfigured && previous.is_some() {
            None
        } else {
            backend
                .signals(run, terminal, previous.as_ref())
                .await?
                .map(|snapshot| (backend, snapshot))
        }
    } else {
        None
    };
    if let Some((backend, (mut snapshot, clock))) = native {
        if desired()? != config {
            return Ok(false);
        }
        if snapshot.config_hash != hash {
            if !reconfigured {
                backend.configure_signals(run, &config).await?;
            }
            return Ok(false);
        }
        let complete = finished(&snapshot);
        apply_incomplete(data, &run.id, &mut snapshot)?;
        let changed = previous.as_ref().is_none_or(|p| p != &snapshot);
        let accepted = !changed || publish(&path, &snapshot)?;
        if snapshot
            .coverage
            .reasons
            .iter()
            .any(|r| r == "collection_incomplete")
        {
            let reason = snapshot
                .extra
                .get("collectionError")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("The job host stopped before final signal collection finished");
            bail!("{reason}");
        }
        let clock = clock.filter(|_| accepted);
        collected(data, &snapshot, now, changed, clock, accepted)?;
        return Ok(complete);
    }
    let held = previous;
    let info = match page(data, backend, run, ByteRange { start: 0, end: 0 }, None).await? {
        LogPage::Data { ident, len, .. } => Some((ident, len)),
        LogPage::Reset { info } => info.map(|i| (i.ident, Some(i.len))),
    };
    let Some((ident, len)) = info else {
        if backend.is_none() {
            return Ok(false);
        }
        if held.as_ref().is_some_and(finished) {
            return Ok(true);
        }
        if terminal || held.is_some() {
            bail!(
                "Run {} has no readable log for final signal collection",
                run.id
            );
        }
        return Ok(false);
    };
    let identity: String = ident.clone().into();
    let seconds_per_byte = match (kept.as_ref().and_then(|k| k.run_duration), len) {
        (Some(duration), Some(len))
            if len > 0
                && crate::commands::up::api_v2::kept_log(data, &run.id)?
                    .last()
                    .is_some_and(|range| range.eof) =>
        {
            Some(duration.as_secs_f64() / len as f64)
        }
        _ => None,
    };
    let mut old = held.clone();
    let refolding = held.as_ref().is_some_and(|held| {
        held.config_hash != hash
            || seconds_per_byte.is_some()
                && !held.latest.is_empty()
                && held.series.is_empty()
                && held.phases.iter().all(|phase| phase.done.is_none())
    });
    let mut resume = match &held {
        Some(held) => !refolding && continues(data, backend, run, held, &ident, len).await?,
        None => false,
    };
    if let Some(mut held) = held.clone().filter(|held| {
        !resume && !refolding && kept.is_some() && held.has_signals() && !rebuilding(held)
    }) {
        // The kept bytes are not the log the held checkpoint read: it stands, read no further.
        if desired()? != config {
            return Ok(false);
        }
        if set_aside(&mut held, true) {
            publish(&path, &held)?;
        }
        return Ok(true);
    }
    if !resume && held.as_ref().is_some_and(Snapshot::has_signals) {
        // Another log, folded from its start: a rebuild resumes its own staging checkpoint.
        old = match load(&path.with_extension("replay")) {
            Ok(staged) => staged,
            Err(error) if error.kind() == std::io::ErrorKind::InvalidData => None,
            Err(error) => return Err(error.into()),
        };
        resume = match &old {
            Some(staged) if staged.config_hash == hash => {
                continues(data, backend, run, staged, &ident, len).await?
            }
            _ => false,
        };
    }
    // A fold the laptop continues keeps the clock the checkpoint was written on.
    let offset = clock(data, &run.id)?.map_or(0, |(host, laptop)| host - laptop);
    let folded_at = now + offset;
    // A kept log ended with the run; a page read carries no time the log last changed.
    let end = kept.as_ref().map_or(folded_at, |kept| kept.as_of + offset);
    let mut snapshot = if resume {
        old.unwrap()
    } else {
        Snapshot::new(&run.id, &identity, &uuid::Uuid::new_v4().to_string())
    };
    if !resume && !refolding && held.as_ref().is_some_and(Snapshot::has_signals) {
        note_replaced(&mut snapshot, len.unwrap_or(0));
    }
    let patterns = (!config.patterns.is_empty())
        .then(|| Patterns::compile(&config))
        .transpose()
        .map_err(|error| {
            anyhow!(
                "Run {} pattern {}: {}",
                run.id,
                error.index + 1,
                error.reason
            )
        })?;
    snapshot.configure(patterns.map(Arc::new));
    if !resume {
        snapshot.updated_at = folded_at;
        if refolding {
            snapshot.timing.started_ms = held.as_ref().and_then(|old| old.timing.started_ms);
        }
        if let Some(cause) = previous_error {
            snapshot.extra.insert("collectionError".into(), cause);
        }
    }
    let observed = resume && backend.is_some();
    let before_rev = snapshot.rev;
    let before_coverage = snapshot.coverage.clone();
    let mut eof = false;
    for read in 1.. {
        let offset = snapshot.cursor.offset;
        let LogPage::Data {
            start,
            bytes,
            eof: last,
            ..
        } = page(
            data,
            backend,
            run,
            ByteRange {
                start: offset,
                end: offset + 256 * 1024,
            },
            Some(&FileIdent::try_from(identity.clone()).map_err(|e| anyhow!(e))?),
        )
        .await?
        else {
            bail!("Run {} log changed during signal replay", run.id)
        };
        if start < offset {
            bail!(
                "Run {} signal log page begins at {start}, expected {offset}",
                run.id
            );
        }
        if start > offset {
            snapshot.coverage.add_reason(if offset == 0 {
                "missing_prefix"
            } else {
                "missing_middle"
            });
            snapshot.cursor.offset = start;
            snapshot.cursor.frame_start = start;
            snapshot.cursor.pending_base64.clear();
        }
        eof = last;
        if terminal && eof {
            snapshot.remove_reason("collection_incomplete");
            if backend.is_none()
                && crate::commands::up::api_v2::kept_log(data, &run.id)?
                    .last()
                    .is_some_and(|r| !r.eof)
            {
                snapshot.coverage.add_reason("missing_suffix");
            }
        }
        match seconds_per_byte {
            Some(scale) => snapshot.feed_replay(&bytes, terminal && eof, folded_at, scale),
            None => snapshot.feed(&bytes, terminal && eof, folded_at, observed),
        }
        .map_err(|e| anyhow!(e))?;

        // A kept fold is local work: it yields at its deadline instead of holding up other runs,
        // and publishes once per pass. A fetched page is published as it lands.
        let stop = eof
            || match &kept {
                Some(kept) => tokio::time::Instant::now() >= kept.deadline,
                None => read == 4,
            };
        if !stop && kept.is_some() {
            tokio::task::yield_now().await;
            continue;
        }
        if eof {
            snapshot.remove_reason("catching_up");
            snapshot.reached_end(end);
        } else {
            snapshot.coverage.add_reason("catching_up");
        }
        if kept.is_some() {
            snapshot.updated_at = end;
        }
        if snapshot.source_complete() {
            snapshot.extra.remove("collectionError");
            snapshot.extra.remove("hostGone");
        }
        use base64::Engine;
        let anchor = page(
            data,
            backend,
            run,
            ByteRange {
                start: snapshot.cursor.offset.saturating_sub(64),
                end: snapshot.cursor.offset,
            },
            Some(&ident),
        )
        .await?;
        if let LogPage::Data { bytes, .. } = anchor {
            snapshot.extra.insert(
                "anchorBase64".into(),
                serde_json::Value::String(base64::engine::general_purpose::STANDARD.encode(bytes)),
            );
        }
        apply_incomplete(data, &run.id, &mut snapshot)?;
        let changed = !resume || snapshot.rev != before_rev || snapshot.coverage != before_coverage;
        if desired()? != config {
            return Ok(false);
        }
        let accepted = !changed || publish(&path, &snapshot)?;
        collected(data, &snapshot, now, changed, None, accepted)?;
        if !accepted
            && terminal
            && eof
            && kept.is_some()
            && held.as_ref().is_some_and(|held| held.config_hash != hash)
        {
            availability(
                data,
                &run.id,
                REFOLD_FAILED,
                Some("The saved log covers less of the run than the previous reading. OpenResearch kept the previous metrics."),
            )?;
        }
        if stop {
            break;
        }
    }
    Ok(eof)
}

pub(crate) fn availability(
    data: &Path,
    run: &str,
    state: &str,
    reason: Option<&str>,
) -> Result<()> {
    validate_run(run)?;
    let directory = data.join("run-signals");
    std::fs::create_dir_all(&directory)?;
    let path = directory.join(format!("{run}.status.json"));
    let previous = read_availability(data, run)?;
    if state != REFOLD_FAILED
        && previous.as_ref().is_some_and(|v| {
            v["state"] == "incomplete"
                || v["state"] == "unavailable" && matches!(state, "cached" | "stale")
        })
    {
        return Ok(());
    }
    let reason = reason.map(|text| {
        let mut bounded = text.chars().take(4096).collect::<String>();
        if bounded.len() < text.len() {
            bounded.push_str("… (reason truncated)");
        }
        bounded
    });
    let mut next = previous.clone().unwrap_or_else(|| serde_json::json!({}));
    next["state"] = serde_json::json!(state);
    next["reason"] = serde_json::json!(reason);
    if previous.as_ref() != Some(&next) {
        crate::local::git::atomic_write_with_mode(&path, &serde_json::to_vec(&next)?, Some(0o600))?;
    }
    Ok(())
}

/// Records a successful fetch, and with it the `(host, laptop)` clocks of the answer that
/// brought it: the pair a checkpoint's host times are read through. A fetch that found nothing
/// new rewrites at most once a minute, so the time never trails the data it brought.
fn collected(
    data: &Path,
    snapshot: &Snapshot,
    now: i64,
    changed: bool,
    clock: Option<(i64, i64)>,
    accepted: bool,
) -> Result<()> {
    let run = &snapshot.run_id;
    let previous = read_availability(data, run)?.unwrap_or_else(|| serde_json::json!({}));
    let mut status = previous.clone();
    let recovered = match status["state"].as_str() {
        Some("incomplete") => snapshot.source_complete(),
        Some("unavailable") => accepted,
        _ => true,
    };
    if recovered {
        status["state"] = serde_json::json!("cached");
        status["reason"] = serde_json::Value::Null;
    }
    let checkpoint = if accepted {
        serde_json::json!([snapshot.generation, snapshot.rev])
    } else {
        serde_json::Value::Null
    };
    let recent = previous["lastCollectedAt"]
        .as_i64()
        .is_some_and(|at| (0..60_000).contains(&(now - at)));
    let sample_at = clock.map_or(now, |(_, laptop)| laptop);
    let sample_due = accepted
        && previous["sample"]["at"]
            .as_i64()
            .is_none_or(|at| sample_at.saturating_sub(at) >= 60_000);
    if status == previous
        && recent
        && !changed
        && !sample_due
        && status["sample"]["checkpoint"] == checkpoint
    {
        return Ok(());
    }
    status["lastCollectedAt"] = serde_json::json!(now);
    if accepted {
        status["sample"] = serde_json::json!({"checkpoint": checkpoint, "at": sample_at});
    } else if let Some(status) = status.as_object_mut() {
        status.remove("sample");
    }
    if let Some(clock) = clock {
        status["clock"] = serde_json::json!(clock);
    }
    let path = data.join("run-signals").join(format!("{run}.status.json"));
    crate::local::git::atomic_write_with_mode(&path, &serde_json::to_vec(&status)?, Some(0o600))?;
    Ok(())
}

/// The `(host, laptop)` clocks stored by the last successful collection from a host.
pub(crate) fn clock(data: &Path, run: &str) -> Result<Option<(i64, i64)>> {
    let status = read_availability(data, run)?;
    Ok(status.and_then(|status| serde_json::from_value(status["clock"].clone()).ok()))
}

pub(crate) fn read_availability(data: &Path, run: &str) -> Result<Option<serde_json::Value>> {
    validate_run(run)?;
    let path = data.join("run-signals").join(format!("{run}.status.json"));
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(anyhow!(
                "Read signal availability {}: {error}",
                path.display()
            ))
        }
    };
    let value: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|error| anyhow!("Parse signal availability {}: {error}", path.display()))?;
    if !value.is_object() || !value["state"].is_string() {
        bail!(
            "Signal availability {} is malformed; remove that cache file to regenerate it",
            path.display()
        );
    }
    Ok(Some(value))
}

fn apply_incomplete(data: &Path, run: &str, snapshot: &mut Snapshot) -> Result<()> {
    if snapshot.source_complete() {
        return Ok(());
    }
    if let Some(status) = read_availability(data, run)?.filter(|v| v["state"] == "incomplete") {
        snapshot.coverage.add_reason("collection_incomplete");
        snapshot
            .extra
            .insert("collectionError".into(), status["reason"].clone());
    }
    Ok(())
}

/// Records why collection is behind without settling it; a later fold may still finish. The
/// first cause stands. A run that has reported nothing has nothing to be behind on.
pub(crate) fn delayed(data: &Path, run: &str, cause: &str) -> Result<()> {
    behind(data, run, "collectionError", cause, false)
}

/// The host no longer has the run, in the words of how it went: a cause more specific than any
/// failure to reach it.
#[derive(Debug)]
pub(crate) struct HostGone(pub String);

impl std::fmt::Display for HostGone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for HostGone {}

/// Records that the host no longer has the run, in the words of how it went: the most specific
/// cause, which a later settlement names over any earlier one.
pub(crate) fn host_gone(data: &Path, run: &str, cause: &str) -> Result<()> {
    behind(data, run, "hostGone", cause, true)
}

fn behind(data: &Path, run: &str, key: &str, cause: &str, replace: bool) -> Result<()> {
    validate_run(run)?;
    let held = load(&data.join("run-signals").join(format!("{run}.json")));
    if held.is_ok_and(|held| !held.is_some_and(|snapshot| snapshot.has_signals())) {
        return Ok(());
    }
    availability(data, run, "stale", Some(cause))?;
    with_checkpoint(data, run, |snapshot| {
        if snapshot.source_complete() {
            return false;
        }
        let entry = snapshot.extra.entry(key.to_owned());
        if replace {
            *entry.or_default() = serde_json::json!(cause);
        } else {
            entry.or_insert_with(|| serde_json::json!(cause));
        }
        true
    })
}

/// Settles collection as incomplete: nothing will read further, so nothing says it is reading.
pub(crate) fn settle_incomplete(data: &Path, run: &str, cause: &str) -> Result<()> {
    availability(data, run, "incomplete", Some(cause))?;
    with_checkpoint(data, run, |snapshot| {
        snapshot.remove_reason("catching_up");
        if rebuilding(snapshot) {
            snapshot.remove_reason("rebuilding");
            snapshot.coverage.add_reason("log_replaced");
        }
        apply_incomplete(data, run, snapshot).is_ok()
    })
}

/// Rewrites the published checkpoint unless a collection holds it; that collection republishes.
fn with_checkpoint(
    data: &Path,
    run: &str,
    change: impl FnOnce(&mut Snapshot) -> bool,
) -> Result<()> {
    let directory = data.join("run-signals");
    std::fs::create_dir_all(&directory)?;
    let path = std::fs::canonicalize(directory)?.join(format!("{run}.json"));
    let lock = collection_lock(&path)?;
    if let Ok(_guard) = lock.try_lock() {
        // An unreadable checkpoint has nothing to rewrite; its status says why.
        if let Ok(Some(mut snapshot)) = load(&path) {
            if change(&mut snapshot) {
                publish(&path, &snapshot)?;
            }
        }
    }
    Ok(())
}

/// Whether the host that ran a finished run can still be asked for its signals.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Host {
    Has,
    Unreachable(String),
    Gone(String),
}

/// The next step for a finished run's signals.
#[derive(Debug, PartialEq)]
pub(crate) enum Next {
    /// Ask the host to fold its log to the end and fetch that checkpoint.
    AskHost,
    /// Release the machine; nothing more is asked of it first.
    Release,
    /// Continue the fold over the log the laptop kept.
    FoldKept,
    /// Keep the debt open and try again with the log debt's backoff.
    Retry(String),
    /// Settle the debt: complete, or incomplete for this cause.
    Settle(Option<String>),
}

/// The end of a run as one decision over persisted state, so a restart decides the same.
/// The host's own checkpoint is the answer while the host has the run; once it cannot be
/// asked, the laptop continues over what it kept, only where that continues the checkpoint.
/// `held` is the checkpoint, or why it cannot be read: unknown, never absent.
pub(crate) fn decide(
    released: bool,
    host: &Host,
    held: Result<Option<&Snapshot>, &str>,
    kept: &[crate::commands::up::api_v2::KeptRange],
) -> Next {
    let snapshot = held.ok().flatten();
    let finished = snapshot.filter(|s| finished(s) && !rebuilding(s));
    if !released {
        return if finished.is_none() && *host == Host::Has {
            Next::AskHost
        } else {
            Next::Release
        };
    }
    // Nothing the payload reported is nothing to lose: such a run settles quietly.
    let reported = held.map_or(true, |held| held.is_some_and(Snapshot::has_signals));
    if let Some(snapshot) = finished {
        let short = reported && !snapshot.source_complete();
        return Next::Settle(short.then(|| shortfall(snapshot)));
    }
    let cause = match host {
        Host::Has => return Next::AskHost,
        Host::Unreachable(cause) => return Next::Retry(cause.clone()),
        Host::Gone(cause) => cause,
    };
    let held = match held {
        Ok(held) => held,
        Err(error) => return Next::Settle(Some(error.to_owned())),
    };
    // A rebuild under way goes on over the kept copy of the log it reads, which must reach as
    // far for the rebuild to replace the held checkpoint.
    let continues = held.is_none_or(|held| {
        !held.has_signals()
            || kept.last().is_some_and(|last| {
                (String::from(last.ident.clone()) == held.cursor.ident || rebuilding(held))
                    && last.offset + last.len >= held.cursor.offset
            })
    });
    if kept.is_empty() || !continues {
        let gone = held.and_then(|held| held.extra.get("hostGone"));
        let cause = gone.and_then(serde_json::Value::as_str).unwrap_or(cause);
        return Next::Settle(reported.then(|| cause.to_owned()));
    }
    Next::FoldKept
}

/// Why a finished fold is not whole: how its host went, else the first gap in its coverage,
/// else the first failure it recorded.
fn shortfall(snapshot: &Snapshot) -> String {
    let recorded = |key: &str| snapshot.extra.get(key).and_then(serde_json::Value::as_str);
    if let Some(cause) = recorded("hostGone") {
        return cause.to_owned();
    }
    let reasons = &snapshot.coverage.reasons;
    let has = |reason: &str| reasons.iter().any(|r| r == reason);
    if has("missing_prefix") || has("missing_middle") {
        "The saved log is missing part of the run's output".into()
    } else if has("missing_suffix") {
        "The end of the run's output was not saved".into()
    } else if has("log_missing") {
        "The run's log was removed before it was read to the end".into()
    } else if has("log_replaced") {
        "The run's log changed before it was read to the end".into()
    } else if let Some(cause) = recorded("collectionError") {
        cause.to_owned()
    } else {
        "Part of the run's output could not be read".into()
    }
}

/// A run's collection status beside whether a checkpoint was `present`, or the error reading it.
pub(crate) fn cached_status(
    data: &Path,
    run: &str,
    present: bool,
    error: Option<String>,
) -> serde_json::Value {
    let status = read_availability(data, run);
    let status = match status {
        Ok(v) => v,
        Err(e) => Some(serde_json::json!({"state":"unavailable","reason":e.to_string()})),
    };
    let mut availability =
        status.unwrap_or_else(|| serde_json::json!({"state":"cached","reason":null}));
    if let Some(error) = error {
        availability["state"] = serde_json::json!("unavailable");
        availability["reason"] = serde_json::json!(error);
    } else if !present && availability["reason"].is_null() {
        availability["state"] = serde_json::json!("empty");
    }
    availability
}
