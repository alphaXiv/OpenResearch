#[cfg(unix)]
use std::path::Path;

pub use user_env::process::{command, tokio_command};

#[cfg(unix)]
pub fn write_executable(
    path: &Path,
    mode: u32,
    write: impl FnOnce(&mut dyn std::io::Write) -> std::io::Result<()>,
) -> std::io::Result<()> {
    use std::fs::{self, Permissions};
    use std::io;
    use std::net::Shutdown;
    use std::os::fd::OwnedFd;
    use std::os::unix::{fs::PermissionsExt, net::UnixStream};
    use std::process::Stdio;

    let (mut input, reader) = UnixStream::pair()?;
    let writer = command("/bin/sh")
        .args(["-c", "umask 077; set -C; exec cat > \"$1\"", "orx-write"])
        .arg(path)
        .env("PATH", "/usr/bin:/bin:/run/current-system/sw/bin")
        .stdin(Stdio::from(OwnedFd::from(reader)))
        .stderr(Stdio::piped())
        .spawn()?;
    let written = write(&mut input);
    // Half-close also sends EOF when a sibling fork inherited the socket.
    let closed = input.shutdown(Shutdown::Write);
    drop(input);
    let output = writer.wait_with_output()?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr);
        return Err(io::Error::other(format!(
            "Could not write {} ({}): {}",
            path.display(),
            output.status,
            detail.trim()
        )));
    }
    written?;
    closed?;
    fs::set_permissions(path, Permissions::from_mode(mode))
}

pub const AGENT_EXIT_GRACE: std::time::Duration = std::time::Duration::from_secs(3);

/// Waits for an agent CLI whose input the caller closed to exit on its own, then
/// [`ask_agent_to_stop`]s it. The caller kills what is left.
///
/// Killed outright, an agent can die between rotating its sign-in token and saving the
/// new one, and the token left on disk no longer works: the user is signed out.
pub(crate) async fn let_agent_exit(child: &mut tokio::process::Child, group: Option<u32>) {
    if !exits_within_grace(child).await {
        ask_agent_to_stop(child, group).await;
    }
}

pub async fn ask_agent_to_stop(child: &mut tokio::process::Child, group: Option<u32>) {
    #[cfg(unix)]
    {
        let target = match group {
            Some(group) => i32::try_from(group).ok().map(|group| -group),
            None => child.id().and_then(|pid| i32::try_from(pid).ok()),
        };
        if let Some(target) = target {
            // SAFETY: a negative target names a process group the child leads; a positive one, the child itself.
            unsafe {
                libc::kill(target, libc::SIGTERM);
            }
        }
        exits_within_grace(child).await;
    }
    #[cfg(not(unix))]
    let _ = (child, group);
}

pub async fn let_probe_exit(
    mut child: tokio::process::Child,
    mut output: impl tokio::io::AsyncRead + Unpin + Send + 'static,
) {
    let drain = tokio::spawn(async move {
        let _ = tokio::io::copy(&mut output, &mut tokio::io::sink()).await;
    });
    let_agent_exit(&mut child, None).await;
    drain.abort();
}

pub async fn agent_output_by(
    child: tokio::process::Child,
    deadline: tokio::time::Instant,
) -> Option<std::io::Result<std::process::Output>> {
    tokio::spawn(output_by(child, deadline))
        .await
        .unwrap_or_else(|error| Some(Err(std::io::Error::other(error))))
}

async fn output_by(
    mut child: tokio::process::Child,
    deadline: tokio::time::Instant,
) -> Option<std::io::Result<std::process::Output>> {
    async fn read_all(pipe: Option<impl tokio::io::AsyncRead + Unpin>) -> std::io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        if let Some(mut pipe) = pipe {
            tokio::io::AsyncReadExt::read_to_end(&mut pipe, &mut bytes).await?;
        }
        Ok(bytes)
    }

    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let finished = tokio::time::timeout_at(deadline, async {
        let (status, out, err) = tokio::join!(
            child.wait(),
            read_all(stdout.as_mut()),
            read_all(stderr.as_mut())
        );
        Ok(std::process::Output {
            status: status?,
            stdout: out?,
            stderr: err?,
        })
    })
    .await;
    if finished.is_err() {
        ask_agent_to_stop(&mut child, None).await;
    }
    finished.ok()
}

async fn exits_within_grace(child: &mut tokio::process::Child) -> bool {
    let grace = crate::config::paced(AGENT_EXIT_GRACE);
    tokio::time::timeout(grace, child.wait())
        .await
        .is_ok_and(|status| status.is_ok())
}

#[cfg(not(unix))]
pub(crate) fn wait_with_timeout(
    child: &mut std::process::Child,
    timeout: std::time::Duration,
) -> std::io::Result<std::process::ExitStatus> {
    let started = std::time::Instant::now();
    let error = loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Err(error) => break error,
            Ok(None) => {}
        }

        let remaining = timeout.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            break std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                format!("Process {} did not exit within {timeout:?}", child.id()),
            );
        }
        std::thread::sleep(remaining.min(std::time::Duration::from_millis(10)));
    };

    if let Err(kill_error) = child.kill() {
        if child.try_wait()?.is_none() {
            return Err(kill_error);
        }
    }
    child.wait()?;
    Err(error)
}

#[cfg(unix)]
pub fn kill_shell_group(pid: Option<u32>) {
    if let Some(pid) = pid.and_then(|pid| libc::pid_t::try_from(pid).ok()) {
        // SAFETY: killpg is a plain syscall on a group this process spawned.
        unsafe {
            libc::killpg(pid, libc::SIGKILL);
        }
    }
}

#[cfg(not(unix))]
pub fn kill_shell_group(pid: Option<u32>) {
    let Some(pid) = pid else {
        return;
    };
    let result = command("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .and_then(|mut child| wait_with_timeout(&mut child, std::time::Duration::from_secs(5)));
    if let Err(error) = result {
        eprintln!("orx up: could not stop command group {pid}: {error}");
    }
}

pub async fn kill_agent_tree(pid: Option<u32>) {
    let Some(pid) = pid else {
        return;
    };
    stop_process_tree(pid);
    #[cfg(unix)]
    kill_shell_group(Some(pid));
}

#[cfg(unix)]
fn stop_process_tree(pid: u32) {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return;
    };
    // Freeze each parent before discovering children so none escapes by forking.
    // SAFETY: the owned child or a descendant observed while its parent was stopped.
    if unsafe { libc::kill(pid, libc::SIGSTOP) } != 0 {
        return;
    }
    let snapshot = command("ps").args(["-axo", "pid=,ppid="]).output();
    match snapshot {
        Ok(output) if output.status.success() => {
            for line in String::from_utf8_lossy(&output.stdout).lines() {
                if let Some(child) = tree_child(line, pid) {
                    stop_process_tree(child);
                }
            }
        }
        _ => eprintln!("orx up: could not inspect agent descendants of {pid} while stopping it"),
    }
    // SAFETY: as above.
    unsafe {
        libc::kill(pid, libc::SIGKILL);
    }
}

pub fn runs_a_detached_command(pid: u32) -> bool {
    CommandScan::default().runs_a_detached_command(pid)
}

#[derive(Default)]
pub struct CommandScan {
    #[cfg(unix)]
    snapshot: std::cell::OnceCell<Option<Vec<u8>>>,
}

impl CommandScan {
    #[cfg(unix)]
    pub fn runs_a_detached_command(&self, pid: u32) -> bool {
        let Ok(pid) = libc::pid_t::try_from(pid) else {
            return false;
        };
        // SAFETY: getsid only reads the session of a process; one that has exited reads as -1.
        let session = unsafe { libc::getsid(pid) };
        if session < 0 {
            return false;
        }
        let Some(snapshot) = self.snapshot.get_or_init(|| {
            match command("ps").args(["-axo", "pid=,ppid="]).output() {
                Ok(output) if output.status.success() => Some(output.stdout),
                _ => {
                    eprintln!("orx up: could not inspect agent descendants, keeping agents busy");
                    None
                }
            }
        }) else {
            return true;
        };
        let snapshot = String::from_utf8_lossy(snapshot);
        let mut parents = vec![pid];
        while let Some(parent) = parents.pop() {
            for child in snapshot.lines().filter_map(|line| tree_child(line, parent)) {
                let Ok(child) = libc::pid_t::try_from(child) else {
                    continue;
                };
                // SAFETY: as above.
                match unsafe { libc::getsid(child) } {
                    -1 => {}
                    own if own != session => return true,
                    _ => parents.push(child),
                }
            }
        }
        false
    }

    #[cfg(not(unix))]
    pub fn runs_a_detached_command(&self, _pid: u32) -> bool {
        false
    }
}

#[cfg(unix)]
pub(crate) fn tree_child(line: &str, parent: libc::pid_t) -> Option<u32> {
    let mut fields = line.split_whitespace();
    let pid = fields.next()?.parse().ok()?;
    (fields.next()?.parse::<libc::pid_t>().ok()? == parent).then_some(pid)
}

/// Kills `pid` and its descendants from one process snapshot. A process counts
/// as a child only if it started after its parent: Windows keeps a dead
/// parent's PID on its orphans and may give that PID to a new process.
#[cfg(windows)]
fn stop_process_tree(pid: u32) {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::Foundation::{
        ERROR_INVALID_PARAMETER, ERROR_NO_MORE_FILES, FILETIME, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
    };
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, TerminateProcess, WaitForSingleObject,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    };

    fn open(pid: u32) -> Option<(OwnedHandle, u64)> {
        // SAFETY: a plain open; the handle is owned below.
        let handle = unsafe {
            OpenProcess(
                PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                0,
                pid,
            )
        };
        if handle.is_null() {
            let error = std::io::Error::last_os_error();
            // Invalid parameter is how Windows reports a process that already exited.
            if error.raw_os_error() != Some(ERROR_INVALID_PARAMETER as i32) {
                eprintln!("orx up: could not open process {pid} to stop it: {error}");
            }
            return None;
        }
        // SAFETY: the valid process handle is transferred exactly once.
        let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
        let mut times = [FILETIME::default(); 4];
        let [created, exited, kernel, user] = &mut times;
        // SAFETY: the handle has query access and each FILETIME is writable.
        if unsafe { GetProcessTimes(handle.as_raw_handle(), created, exited, kernel, user) } == 0 {
            eprintln!(
                "orx up: could not read when process {pid} started, so not stopping it: {}",
                std::io::Error::last_os_error()
            );
            return None;
        }
        let created = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
        Some((handle, created))
    }

    let mut processes = Vec::new();
    // SAFETY: the snapshot is read-only and its new handle is owned below.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE || snapshot.is_null() {
        eprintln!(
            "orx up: could not inspect agent descendants of {pid} while stopping it: {}",
            std::io::Error::last_os_error()
        );
    } else {
        // SAFETY: the valid snapshot handle is transferred exactly once.
        let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        // SAFETY: entry has the required size and stays writable during enumeration.
        let mut found = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) };
        while found != 0 {
            processes.push((entry.th32ProcessID, entry.th32ParentProcessID));
            // SAFETY: the same initialized entry and live snapshot are reused.
            found = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) };
        }
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_NO_MORE_FILES as i32) {
            eprintln!(
                "orx up: could not list every agent descendant of {pid} while stopping it: {error}"
            );
        }
    }

    let Some(root) = open(pid) else {
        return;
    };
    let mut pending = vec![(pid, root)];
    while let Some((pid, (handle, created))) = pending.pop() {
        let children = processes
            .iter()
            .filter(|&&(child, parent)| parent == pid && child != pid)
            .filter_map(|&(child, _)| open(child).map(|opened| (child, opened)))
            .filter(|(_, (_, child_created))| *child_created >= created);
        pending.extend(children);

        // SAFETY: the handle has terminate access.
        if unsafe { TerminateProcess(handle.as_raw_handle(), 1) } == 0 {
            let error = std::io::Error::last_os_error();
            // SAFETY: the handle has synchronize access; a zero wait only polls.
            let exited = unsafe { WaitForSingleObject(handle.as_raw_handle(), 0) } == WAIT_OBJECT_0;
            if !exited {
                eprintln!("orx up: could not stop process {pid}: {error}");
            }
        }
    }
}

pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

pub use crate::bash::{
    bash_path, local_run_command, missing_toolchain, path_with_toolchain, program as bash_program,
};
pub use crate::editors::{file_manager_name, open_in_default_app, reveal_in_file_manager};
