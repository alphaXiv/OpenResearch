mod awake;
mod rental;

use crate::{delivery, exec, kernel};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use supervisor_shared::files::{lock, nonce, publish, read_json};
use supervisor_shared::folder::{
    cancelled_before_start, exit_receipt, latest_proof, missing_process, start_gate, TERM_GRACE,
};
use supervisor_shared::messages::{
    CancelOutcome, ExitReason, ExitReceipt, LaunchIntent, ProcessIdentity, ProcessOutcome, Survivor,
};
use supervisor_shared::processes::{self, QUICK_RETRY, THOROUGH_RETRY};

const HOOK_TIMEOUT: Duration = Duration::from_secs(30);

pub fn wrap(dir: &Path, keep_awake: bool) -> io::Result<()> {
    let Some(_ownership) = lock(&dir.join("wrapper.lock"))? else {
        return Ok(());
    };
    if dir.join("exit.json").try_exists()? || dir.join("started").try_exists()? {
        return Ok(());
    }
    let spawn_failed = |error: io::Error| -> io::Result<()> {
        publish(
            &dir.join("exit.json"),
            &ExitReceipt {
                detail: Some(error.to_string()),
                ..exit_receipt(
                    None,
                    ExitReason::SpawnFailed,
                    vec![],
                    CancelOutcome::Verified,
                )
            },
        )?;
        Err(error)
    };
    let cancelled = || -> io::Result<bool> {
        let requested = dir.join("cancel.req").try_exists()?;
        if requested {
            publish(&dir.join("exit.json"), &cancelled_before_start())?;
        }
        Ok(requested)
    };
    let prepared = (|| -> io::Result<Option<_>> {
        // SAFETY: SIG_IGN and `wake`, an `extern "C"` handler with an empty body, are valid
        // dispositions, and an empty handler is trivially async-signal-safe.
        unsafe {
            libc::signal(libc::SIGHUP, libc::SIG_IGN);
            libc::signal(libc::SIGCHLD, wake as *const () as libc::sighandler_t);
            libc::signal(libc::SIGUSR1, wake as *const () as libc::sighandler_t);
        }
        // SAFETY: `getsid(0)` takes no pointers and only queries this process.
        if unsafe { libc::getsid(0) } != std::process::id() as i32
            // SAFETY: `setsid` takes no arguments; failure is reported through `errno`.
            && unsafe { libc::setsid() } == -1
        {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(libc::EPERM) {
                return Err(step("setsid")(error));
            }
        }
        let identity = processes::identity(std::process::id()).map_err(step("wrapper identity"))?;
        publish(&dir.join("wrapper.json"), &identity).map_err(step("publish wrapper.json"))?;
        let intent: LaunchIntent =
            read_json(&dir.join("launch.json")).map_err(step("read launch.json"))?;
        if cancelled()? {
            return Ok(None);
        }
        // Orphan the sleep inhibitor before subreaping so it never joins the payload's descendants.
        let awake = keep_awake.then(|| awake::hold(&intent.run)).flatten();
        let subreaper = kernel::subreaper().map_err(step("subreaper"))?;
        if intent.source.is_some() && !dir.join("repo").try_exists()? {
            let unpacked = unpack(dir);
            if cancelled()? {
                return Ok(None);
            }
            unpacked.map_err(step("unpack the run's source"))?;
        }
        let log = OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o600)
            .open(dir.join("log"))
            .map_err(step("open log"))?;
        let tag = format!("{}:{}", intent.run, nonce()?);
        Ok(Some((identity, subreaper, intent, log, tag, awake)))
    })();
    let (identity, subreaper, intent, log, tag, mut awake) = match prepared {
        Ok(Some(prepared)) => prepared,
        Ok(None) => return Ok(()),
        Err(error) => return spawn_failed(error),
    };
    let _rental = loop {
        match rental::Duty::start(dir) {
            Ok(rental) => break rental,
            Err(error) if error.kind() == io::ErrorKind::Other => {
                eprintln!("orx-host: rental: {error}; retrying");
                match cancelled() {
                    Ok(true) => return Ok(()),
                    Ok(false) => {}
                    Err(error) => return spawn_failed(error),
                }
                std::thread::sleep(Duration::from_secs(5));
            }
            Err(error) => return spawn_failed(step("rental")(error)),
        }
    };
    let gated = (|| -> io::Result<bool> {
        let _gate = start_gate(dir)?;
        if cancelled()? {
            return Ok(false);
        }
        let mut started = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(dir.join("started"))?;
        writeln!(started, "{tag}")?;
        started.sync_all()?;
        File::open(dir)?.sync_all()?;
        Ok(true)
    })();
    match gated {
        Ok(true) => {}
        Ok(false) => return Ok(()),
        Err(error) => return spawn_failed(step("publish started")(error)),
    }

    let error_log = match log.try_clone() {
        Ok(error_log) => error_log,
        Err(error) => return spawn_failed(step("open log")(error)),
    };
    let mut command = Command::new("bash");
    command
        .arg("run.sh")
        .current_dir(dir)
        .envs(&intent.env)
        .env("ORX_RUN_TAG", &tag)
        .env("ORX_NOTIFY_FILE", dir.join("notify"))
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(error_log);
    let child = match command.spawn() {
        Ok(child) => child,
        Err(error) => return spawn_failed(step("start bash run.sh")(error)),
    };
    let child_pid = child.id();
    drop(command);
    drop(child);
    let mut direct_status = None;
    let mut lingering: Option<(Vec<Survivor>, bool)> = None;
    let mut stopping = false;
    let mut renewal_delay = Duration::from_secs(1);
    loop {
        let no_children = retry(dir, child_pid, &mut direct_status, |empty, _| Ok(empty))?;
        let cancel = lingering.is_none()
            && retry(dir, child_pid, &mut direct_status, |_, _| {
                dir.join("cancel.req").try_exists()
            })?;
        let cleanup = lingering.is_some()
            && retry(dir, child_pid, &mut direct_status, |_, _| {
                dir.join("cleanup.req").try_exists()
            })?;
        if cancel || cleanup || stopping {
            let (scan, no_children) = stop(
                dir,
                &identity,
                &tag,
                subreaper,
                child_pid,
                &mut direct_status,
                !stopping,
            )?;
            let outcome = scan.outcome(no_children);
            let processes: Vec<_> = scan
                .processes
                .iter()
                .map(processes::Process::survivor)
                .collect();
            if cancel {
                retry(dir, child_pid, &mut direct_status, |_, status| {
                    publish(
                        &dir.join("exit.json"),
                        &exit_receipt(
                            status,
                            ExitReason::Cancelled,
                            processes.clone(),
                            outcome.clone(),
                        ),
                    )
                })?;
                drop(awake.take());
                if std::env::var_os("SLURM_JOB_ID").is_some()
                    || (processes.is_empty() && no_children)
                {
                    return Ok(());
                }
            } else {
                retry(dir, child_pid, &mut direct_status, |_, _| {
                    publish(
                        &dir.join("cleanup.json"),
                        &ProcessOutcome {
                            processes: processes.clone(),
                            outcome: outcome.clone(),
                        },
                    )
                })?;
                retry(
                    dir,
                    child_pid,
                    &mut direct_status,
                    |_, _| match fs::remove_file(dir.join("cleanup.req")) {
                        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                        result => result,
                    },
                )?;
            }
            lingering = Some((processes, scan.complete));
            stopping = true;
            if scan.processes.is_empty() && no_children {
                return Ok(());
            }
            // SAFETY: with zero descriptors `poll` never dereferences the null array; it only
            // sleeps until the timeout or a signal such as SIGCHLD.
            unsafe {
                libc::poll(
                    std::ptr::null_mut(),
                    0,
                    renewal_delay.as_millis() as libc::c_int,
                );
            }
            renewal_delay = (renewal_delay * 2).min(Duration::from_secs(30));
            continue;
        } else if let Some((processes, complete)) = &mut lingering {
            retry(dir, child_pid, &mut direct_status, |_, _| {
                let mut alive = Vec::new();
                for identity in processes.iter() {
                    match processes::process(identity.pid) {
                        Ok(process)
                            if process.starttime == identity.starttime && process.live() =>
                        {
                            alive.push(identity.clone())
                        }
                        Ok(_) => {}
                        Err(error) if missing_process(&error) => {}
                        Err(error) => return Err(error),
                    }
                }
                *processes = alive;
                Ok(())
            })?;
            if processes.is_empty() && no_children {
                let result = ProcessOutcome {
                    processes: vec![],
                    outcome: if *complete {
                        CancelOutcome::Verified
                    } else {
                        CancelOutcome::Unverifiable { unreadable: vec![] }
                    },
                };
                retry(dir, child_pid, &mut direct_status, |_, _| {
                    publish(&dir.join("cleanup.json"), &result)
                })?;
                return Ok(());
            }
        } else if direct_status.is_some() {
            let (scan, no_children) = retry(dir, child_pid, &mut direct_status, |empty, _| {
                let mut scan = processes::scan(Some(&identity), &tag, subreaper, THOROUGH_RETRY)?;
                scan.complete &= !dir.join("cancel.sh").try_exists()?;
                Ok((scan, empty))
            })?;
            let processes: Vec<_> = scan
                .processes
                .iter()
                .map(processes::Process::survivor)
                .collect();
            let outcome = scan.outcome(no_children);
            retry(dir, child_pid, &mut direct_status, |_, status| {
                publish(
                    &dir.join("exit.json"),
                    &exit_receipt(
                        status,
                        ExitReason::Exited,
                        processes.clone(),
                        outcome.clone(),
                    ),
                )
            })?;
            drop(awake.take());
            if std::env::var_os("SLURM_JOB_ID").is_some() || (processes.is_empty() && no_children) {
                return Ok(());
            }
            lingering = Some((processes, scan.complete));
        }
        // SAFETY: with zero descriptors `poll` never dereferences the null array; it only sleeps
        // until the timeout or a signal such as SIGCHLD.
        unsafe {
            libc::poll(std::ptr::null_mut(), 0, 1000);
        }
    }
}

fn step(what: &'static str) -> impl Fn(io::Error) -> io::Error {
    move |error| io::Error::new(error.kind(), format!("{what}: {error}"))
}

/// Extracts the `source.tar` an older orx staged into `repo/`, stopping early at a cancel.
fn unpack(dir: &Path) -> io::Result<()> {
    let part = delivery::fresh_part(dir)?;
    let cancel = dir.join("cancel.req");
    let result = exec::run(
        Command::new("tar")
            .args(["-xf", "source.tar", "-C"])
            .arg(&part)
            .current_dir(dir),
        &[],
        Duration::MAX,
        &|| cancel.exists(),
    )?;
    if result.timed_out {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "stopped by a cancel",
        ));
    }
    if result.code != Some(0) {
        return Err(crate::delivery::tar_failure(
            &result.stderr,
            &result
                .code
                .or(result.signal)
                .unwrap_or_default()
                .to_string(),
        ));
    }
    fs::rename(part, dir.join("repo"))?;
    File::open(dir)?.sync_all()
}

fn retry<T>(
    dir: &Path,
    child: u32,
    status: &mut Option<i32>,
    mut operation: impl FnMut(bool, Option<i32>) -> io::Result<T>,
) -> io::Result<T> {
    let mut delay = Duration::from_millis(100);
    loop {
        let result = match fs::metadata(dir) {
            Ok(_) => reap(child, status).and_then(|empty| operation(empty, *status)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Err(error),
            Err(error) => Err(error),
        };
        match result {
            Ok(value) => return Ok(value),
            Err(error) => {
                let _ = writeln!(io::stderr(), "orx-host: supervision retry: {error}");
            }
        }
        std::thread::sleep(delay);
        delay = (delay * 2).min(Duration::from_secs(5));
    }
}

fn stop(
    dir: &Path,
    identity: &ProcessIdentity,
    tag: &str,
    subreaper: bool,
    child: u32,
    direct_status: &mut Option<i32>,
    initial: bool,
) -> io::Result<(processes::Scan, bool)> {
    let mut known = retry(dir, child, direct_status, |_, _| {
        Ok(latest_proof(dir)?.map_or_else(Vec::new, |proof| proof.processes))
    })?;
    let has_hook = retry(dir, child, direct_status, |_, _| {
        dir.join("cancel.sh").try_exists()
    })?;
    if initial && has_hook {
        retry(dir, child, direct_status, |_, _| {
            let result = exec::run(
                Command::new("bash").arg("cancel.sh").current_dir(dir),
                &[],
                HOOK_TIMEOUT,
                &|| false,
            )?;
            if result.code == Some(0) && !result.timed_out {
                Ok(())
            } else {
                Err(io::Error::other("cancel hook did not complete"))
            }
        })?;
    }
    let kill_at = Instant::now() + if initial { TERM_GRACE } else { Duration::ZERO };
    let kill_window = Duration::from_secs(30);
    let mut killed_at = None;
    let mut termed = std::collections::BTreeSet::new();
    let mut delay = Duration::from_millis(250);
    loop {
        let (mut scan, no_children) = retry(dir, child, direct_status, |empty, _| {
            let mut scan = processes::scan(Some(identity), tag, subreaper, QUICK_RETRY)?;
            scan.include(&known)?;
            Ok((scan, empty))
        })?;
        scan.complete &= !has_hook;
        if scan.processes.is_empty() && no_children {
            let (mut proof, reaped) = retry(dir, child, direct_status, |empty, _| {
                let mut proof = processes::scan(Some(identity), tag, subreaper, THOROUGH_RETRY)?;
                proof.include(&known)?;
                Ok((proof, empty))
            })?;
            proof.complete &= !has_hook;
            if proof.processes.is_empty() && reaped {
                return Ok((proof, reaped));
            }
            scan = proof;
        }
        known = scan
            .processes
            .iter()
            .map(processes::Process::survivor)
            .collect();
        let killing = Instant::now() >= kill_at;
        if killed_at.is_some_and(|since: Instant| since.elapsed() >= kill_window) {
            return Ok((scan, no_children));
        }
        for process in &scan.processes {
            let key = (process.pid, process.starttime);
            if killing || !termed.contains(&key) {
                let signal = if killing {
                    libc::SIGKILL
                } else {
                    libc::SIGTERM
                };
                match processes::signal(process, signal) {
                    Ok(()) => {
                        termed.insert(key);
                    }
                    Err(error) if missing_process(&error) => {}
                    Err(error) => {
                        let _ = writeln!(io::stderr(), "orx-host: signal {}: {error}", process.pid);
                    }
                }
            }
        }
        if killing {
            killed_at.get_or_insert_with(Instant::now);
            if !initial {
                return retry(dir, child, direct_status, |empty, _| {
                    let mut scan = processes::scan(Some(identity), tag, subreaper, THOROUGH_RETRY)?;
                    scan.include(&known)?;
                    scan.complete &= !has_hook;
                    Ok((scan, empty))
                });
            }
            std::thread::sleep(delay);
            delay = (delay * 2).min(Duration::from_secs(2));
        } else {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

extern "C" fn wake(_: libc::c_int) {}

fn reap(direct: u32, status: &mut Option<i32>) -> io::Result<bool> {
    loop {
        let mut value = 0;
        // SAFETY: `value` is a live `c_int` owned by this frame; `waitpid` only writes into it.
        let pid = unsafe { libc::waitpid(-1, &mut value, libc::WNOHANG) };
        if pid > 0 {
            if pid as u32 == direct {
                *status = Some(value);
            }
            continue;
        }
        if pid == 0 {
            return Ok(false);
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::ECHILD) {
            return Ok(true);
        }
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}
