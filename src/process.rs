//! The only place child processes are built; `clippy.toml` bans building them elsewhere.
//!
//! A Finder-launched app inherits launchd's PATH and none of the user's exports,
//! so a child left to the process environment misses Homebrew tools and agents
//! a terminal finds, and reads a different store than the app.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use crate::local::shell_env;

#[allow(clippy::disallowed_methods)]
pub fn command(program: impl AsRef<OsStr>) -> std::process::Command {
    let mut command = std::process::Command::new(resolve(program.as_ref()));
    if let Some(path) = shell_env::search_path() {
        command.env("PATH", path);
    }
    shell_env::export_to(|key, value| {
        command.env(key, value);
    });
    if let Some((var, value)) = shell_env::host_gui_env()
        .into_iter()
        .find(|(var, _)| *var == "LD_LIBRARY_PATH")
    {
        match value {
            Some(value) => command.env(var, value),
            None => command.env_remove(var),
        };
    }
    command
}

pub fn tokio_command(program: impl AsRef<OsStr>) -> tokio::process::Command {
    command(program).into()
}

#[cfg(unix)]
pub(crate) fn write_executable(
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

pub(crate) const AGENT_EXIT_GRACE: std::time::Duration = std::time::Duration::from_secs(3);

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

pub(crate) async fn ask_agent_to_stop(child: &mut tokio::process::Child, group: Option<u32>) {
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

pub(crate) async fn let_probe_exit(
    mut child: tokio::process::Child,
    mut output: impl tokio::io::AsyncRead + Unpin + Send + 'static,
) {
    let drain = tokio::spawn(async move {
        let _ = tokio::io::copy(&mut output, &mut tokio::io::sink()).await;
    });
    let_agent_exit(&mut child, None).await;
    drain.abort();
}

pub(crate) async fn agent_output_by(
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

/// A bare name found on the search PATH stays bare on Unix, so a caller that
/// gives the child its own PATH still decides what runs. Windows spawning
/// tries only `.exe`, so there every hit is spelled out to reach `.cmd` shims.
fn resolve(program: &OsStr) -> OsString {
    let bare = Path::new(program)
        .parent()
        .is_some_and(|dir| dir.as_os_str().is_empty());
    let Some(name) = program.to_str().filter(|_| bare) else {
        return program.to_owned();
    };
    if cfg!(unix) && shell_env::find_on_path(name).is_some() {
        return program.to_owned();
    }
    shell_env::find(name).map_or_else(|| program.to_owned(), PathBuf::into_os_string)
}

#[cfg(unix)]
pub(crate) fn runs_a_detached_command(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    // SAFETY: getsid only reads the session of a process; one that has exited reads as -1.
    let session = unsafe { libc::getsid(pid) };
    if session < 0 {
        return false;
    }
    let snapshot = match crate::process::command("ps")
        .args(["-axo", "pid=,ppid="])
        .output()
    {
        Ok(output) if output.status.success() => output.stdout,
        _ => {
            eprintln!("orx up: could not inspect agent descendants of {pid}; keeping it as busy");
            return true;
        }
    };
    let snapshot = String::from_utf8_lossy(&snapshot);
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
pub(crate) fn runs_a_detached_command(_pid: u32) -> bool {
    false
}

#[cfg(unix)]
pub(crate) fn tree_child(line: &str, parent: libc::pid_t) -> Option<u32> {
    let mut fields = line.split_whitespace();
    let pid = fields.next()?.parse().ok()?;
    (fields.next()?.parse::<libc::pid_t>().ok()? == parent).then_some(pid)
}
