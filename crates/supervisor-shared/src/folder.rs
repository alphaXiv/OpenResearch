use crate::files::{lock, publish, read_json};
use crate::messages::{
    CancelAck, CancelOutcome, CleanupAck, ExitReason, ExitReceipt, ProcessIdentity, ProcessOutcome,
    RunState, Survivor,
};
use crate::processes::{self, QUICK_RETRY, THOROUGH_RETRY};
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

pub const TERM_GRACE: Duration = Duration::from_secs(10);

pub fn run_mutex(dir: &Path) -> io::Result<Arc<Mutex<()>>> {
    static RUNS: OnceLock<Mutex<HashMap<PathBuf, Weak<Mutex<()>>>>> = OnceLock::new();
    let dir = fs::canonicalize(dir)?;
    let mut runs = RUNS
        .get_or_init(Mutex::default)
        .lock()
        .map_err(|_| io::Error::other("run lock registry poisoned"))?;
    runs.retain(|_, mutex| mutex.strong_count() > 0);
    let entry = runs.entry(dir).or_default();
    if let Some(mutex) = entry.upgrade() {
        return Ok(mutex);
    }
    let mutex = Arc::new(Mutex::new(()));
    *entry = Arc::downgrade(&mutex);
    Ok(mutex)
}

/// Whether a tag scan can miss a run's processes. macOS shows other processes an empty
/// environment for Apple's own binaries, so without a live wrapper to walk its descendants an
/// empty scan there proves nothing.
fn tags_hidden() -> bool {
    cfg!(target_os = "macos")
}

pub fn missing_process(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::NotFound || error.raw_os_error() == Some(libc::ESRCH)
}

pub fn exit_receipt(
    status: Option<i32>,
    reason: ExitReason,
    processes: Vec<Survivor>,
    outcome: CancelOutcome,
) -> ExitReceipt {
    ExitReceipt {
        finished_at: Some(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as i64,
        ),
        code: status
            .filter(|&status| libc::WIFEXITED(status))
            .map(|status| libc::WEXITSTATUS(status)),
        signal: status
            .filter(|&status| libc::WIFSIGNALED(status))
            .map(|status| libc::WTERMSIG(status)),
        reason,
        processes,
        outcome,
        detail: None,
    }
}

pub fn cancelled_before_start() -> ExitReceipt {
    exit_receipt(None, ExitReason::Cancelled, vec![], CancelOutcome::Verified)
}

pub fn start_gate(dir: &Path) -> io::Result<File> {
    loop {
        if let Some(file) = lock(&dir.join("start.lock"))? {
            return Ok(file);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

pub fn receipt(dir: &Path) -> io::Result<Option<ExitReceipt>> {
    match read_json(&dir.join("exit.json")) {
        Ok(receipt) => Ok(Some(receipt)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub fn cleanup_result(dir: &Path) -> io::Result<Option<ProcessOutcome>> {
    match read_json(&dir.join("cleanup.json")) {
        Ok(outcome) => Ok(Some(outcome)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub fn latest_proof(dir: &Path) -> io::Result<Option<ProcessOutcome>> {
    match cleanup_result(dir)? {
        Some(proof) => Ok(Some(proof)),
        None => Ok(receipt(dir)?.map(|receipt| ProcessOutcome {
            processes: receipt.processes,
            outcome: receipt.outcome,
        })),
    }
}

pub fn cleanup(dir: &Path) -> io::Result<CleanupAck> {
    let mutex = run_mutex(dir)?;
    let _local = mutex
        .lock()
        .map_err(|_| io::Error::other("run lock poisoned"))?;
    let receipt = receipt(dir)?
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "run has not finished"))?;
    let proof = cleanup_result(dir)?.unwrap_or(ProcessOutcome {
        processes: receipt.processes,
        outcome: receipt.outcome,
    });
    if proof.processes.is_empty() && proof.outcome == CancelOutcome::Verified {
        return Ok(CleanupAck::NothingLingering);
    }
    let identity: ProcessIdentity = read_json(&dir.join("wrapper.json"))?;
    if identity.node == processes::node()? && !processes::alive(&identity)? {
        if let Some(_ownership) = lock(&dir.join("wrapper.lock"))? {
            let proof = if identity.boot_id != processes::boot_id()? {
                ProcessOutcome {
                    processes: Vec::new(),
                    outcome: CancelOutcome::Verified,
                }
            } else {
                let tag = fs::read_to_string(dir.join("started"))?;
                if tag.trim().is_empty() {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "empty run tag"));
                }
                let scan = |known: &[Survivor]| -> io::Result<processes::Scan> {
                    let mut scan =
                        processes::scan(Some(&identity), tag.trim(), false, THOROUGH_RETRY)?;
                    scan.include(known)?;
                    scan.complete = scan.unreadable.is_empty()
                        && !dir.join("cancel.sh").try_exists()?
                        && !tags_hidden();
                    Ok(scan)
                };
                let before = scan(&proof.processes)?;
                let known: Vec<_> = before
                    .processes
                    .iter()
                    .map(processes::Process::survivor)
                    .collect();
                for process in &before.processes {
                    if let Err(error) = processes::signal(process, libc::SIGKILL) {
                        if !missing_process(&error) {
                            return Err(error);
                        }
                    }
                }
                let after = scan(&known)?;
                ProcessOutcome {
                    outcome: after.outcome(true),
                    processes: after
                        .processes
                        .iter()
                        .map(processes::Process::survivor)
                        .collect(),
                }
            };
            publish(&dir.join("cleanup.json"), &proof)?;
            return Ok(CleanupAck::Accepted);
        }
    }
    request(dir, "cleanup.req")?;
    Ok(CleanupAck::Accepted)
}

pub fn request(dir: &Path, name: &str) -> io::Result<bool> {
    let _gate = start_gate(dir)?;
    let marker = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(dir.join(name));
    match marker {
        Ok(file) => {
            file.sync_all()?;
            File::open(dir)?.sync_all()?;
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    if let Ok(identity) = read_json::<ProcessIdentity>(&dir.join("wrapper.json")) {
        if identity.node == processes::node()? && processes::alive(&identity)? {
            match processes::process(identity.pid) {
                Ok(process) if process.starttime == identity.starttime => {
                    match processes::signal(&process, libc::SIGUSR1) {
                        Ok(()) => return Ok(true),
                        Err(error)
                            if error.raw_os_error() == Some(libc::ESRCH)
                                || error.kind() == io::ErrorKind::NotFound => {}
                        Err(error) => return Err(error),
                    }
                }
                Ok(_) => {}
                Err(error)
                    if error.raw_os_error() == Some(libc::ESRCH)
                        || error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
    }
    Ok(false)
}

pub fn read_error(error: io::Error) -> RunState {
    if error.kind() == io::ErrorKind::InvalidData {
        RunState::InvalidData {
            detail: error.to_string(),
        }
    } else {
        RunState::Unreachable {
            cause: error.to_string(),
        }
    }
}

pub fn started_at(dir: &Path) -> Option<i64> {
    fs::metadata(dir.join("started"))
        .ok()?
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_millis()
        .try_into()
        .ok()
}

pub fn state(dir: &Path) -> io::Result<RunState> {
    let first = receipt(dir);
    let identity = read_json::<ProcessIdentity>(&dir.join("wrapper.json"));
    let alive = match &identity {
        Ok(identity) => processes::alive(identity),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(_) => Ok(false),
    };
    let second = receipt(dir);
    let receipt = match second {
        Ok(None) => first,
        other => other,
    };
    match receipt {
        Ok(Some(receipt)) => {
            if receipt.reason == ExitReason::Cancelled && matches!(alive, Ok(false)) {
                if let Ok(identity) = &identity {
                    if identity.node == processes::node()? {
                        cleanup(dir)?;
                    }
                }
            }
            return Ok(RunState::Exited { receipt });
        }
        Err(error) => return Ok(read_error(error)),
        Ok(None) => {}
    }
    if alive? {
        return Ok(if dir.join("started").try_exists()? {
            RunState::Running
        } else {
            RunState::Starting { reason: None }
        });
    }
    if dir.join("started").try_exists()? {
        let untagged = tags_hidden();
        if let Ok(identity) = identity {
            if identity.node == processes::node()? {
                if identity.boot_id != processes::boot_id()? {
                    return Ok(RunState::Lost {
                        reason: "host rebooted".into(),
                    });
                }
                if !dir.join("cancel.sh").try_exists()? {
                    let tag = fs::read_to_string(dir.join("started"))?;
                    if !tag.trim().is_empty() {
                        let mut scan =
                            processes::scan(Some(&identity), tag.trim(), false, QUICK_RETRY)?;
                        let grace_over = match fs::metadata(dir.join("cancel.req")) {
                            Ok(request) => {
                                request.modified()?.elapsed().unwrap_or_default() >= TERM_GRACE
                            }
                            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
                            Err(error) => return Err(error),
                        };
                        if grace_over && !scan.processes.is_empty() {
                            for process in &scan.processes {
                                match processes::signal(process, libc::SIGKILL) {
                                    Err(error) if !missing_process(&error) => return Err(error),
                                    _ => {}
                                }
                            }
                            scan =
                                processes::scan(Some(&identity), tag.trim(), false, QUICK_RETRY)?;
                        }
                        if scan.processes.is_empty() && scan.unreadable.is_empty() && !untagged {
                            return Ok(RunState::Lost {
                                reason:
                                    "its supervisor died; no run process remains that orx can see"
                                        .into(),
                            });
                        }
                    }
                }
            }
        }
        return Ok(RunState::Unreconciled {
            detail: if untagged {
                "The run's supervisor died, and orx-host can't see this run's processes on this \
                 host, so it can't confirm they're gone."
            } else {
                "wrapper gone after started; containment unverifiable"
            }
            .into(),
        });
    }
    if dir.join("launch.json").try_exists()? {
        return Ok(RunState::Starting { reason: None });
    }
    Ok(RunState::Missing)
}

pub fn cancel(dir: &Path) -> io::Result<CancelAck> {
    let mutex = run_mutex(dir)?;
    let _local = mutex
        .lock()
        .map_err(|_| io::Error::other("run lock poisoned"))?;
    if receipt(dir)?.is_some_and(|receipt| {
        receipt.reason != ExitReason::Cancelled || receipt.outcome == CancelOutcome::Verified
    }) {
        return Ok(CancelAck::NotRunning);
    }
    let identity = read_json::<ProcessIdentity>(&dir.join("wrapper.json")).ok();
    if request(dir, "cancel.req")? {
        return Ok(CancelAck::Accepted);
    }
    if receipt(dir)?.is_some_and(|receipt| {
        receipt.reason != ExitReason::Cancelled || receipt.outcome == CancelOutcome::Verified
    }) {
        return Ok(CancelAck::NotRunning);
    }
    if !dir.join("started").try_exists()? {
        let _gate = start_gate(dir)?;
        if let Some(_ownership) = lock(&dir.join("wrapper.lock"))? {
            if !dir.join("started").try_exists()? && receipt(dir)?.is_none() {
                publish(&dir.join("exit.json"), &cancelled_before_start())?;
            }
        }
        return Ok(CancelAck::Accepted);
    }
    let identity = identity.ok_or_else(|| io::Error::other("wrapper identity missing"))?;
    if identity.node != processes::node()? || identity.boot_id != processes::boot_id()? {
        return Ok(CancelAck::Accepted);
    }
    if let Ok(tag) = fs::read_to_string(dir.join("started")) {
        if !tag.trim().is_empty() {
            let mut scan = processes::scan(Some(&identity), tag.trim(), false, QUICK_RETRY)?;
            let known = latest_proof(dir)?.map_or_else(Vec::new, |proof| proof.processes);
            scan.include(&known)?;
            for process in &scan.processes {
                let _ = processes::signal(process, libc::SIGTERM);
            }
        }
    }
    Ok(CancelAck::WrapperGone)
}

pub fn has_live_processes(dir: &Path) -> io::Result<bool> {
    let identity = match read_json::<ProcessIdentity>(&dir.join("wrapper.json")) {
        Ok(identity) => identity,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            if dir.join("started").try_exists()? {
                return Err(io::Error::other("started run has no wrapper identity"));
            }
            return Ok(receipt(dir)?.is_none() && dir.join("launch.json").try_exists()?);
        }
        Err(error) => return Err(error),
    };
    if processes::alive(&identity)? {
        return Ok(true);
    }
    if identity.boot_id != processes::boot_id()? {
        return Ok(false);
    }
    let proof = latest_proof(dir)?;
    if proof
        .as_ref()
        .is_some_and(|proof| proof.processes.is_empty() && proof.outcome == CancelOutcome::Verified)
    {
        return Ok(false);
    }
    let tag = match fs::read_to_string(dir.join("started")) {
        Ok(tag) if !tag.trim().is_empty() => tag,
        Ok(_) => return Err(io::Error::new(io::ErrorKind::InvalidData, "empty run tag")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(receipt(dir)?.is_none()),
        Err(error) => return Err(error),
    };
    let mut scan = processes::scan(Some(&identity), tag.trim(), false, QUICK_RETRY)?;
    let known = proof.map_or_else(Vec::new, |proof| proof.processes);
    scan.include(&known)?;
    Ok(!scan.processes.is_empty() || !scan.unreadable.is_empty())
}
