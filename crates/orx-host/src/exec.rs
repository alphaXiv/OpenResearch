use orx_host_proto::ExecResult;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// A `timeout` too long for an `Instant`, such as `Duration::MAX`, never expires.
pub fn run(
    command: &mut Command,
    input: &[u8],
    timeout: Duration,
    stop: &dyn Fn() -> bool,
) -> io::Result<ExecResult> {
    // SAFETY: the hook runs in the forked child before exec and only calls `setsid`, which is
    // async-signal-safe, and reads `errno`; it touches no allocator or lock.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        });
    }
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let pid = child.id();
    let result = (|| {
        let mut stdin = child.stdin.take();
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("missing stdout"))?;
        let mut stderr = child
            .stderr
            .take()
            .ok_or_else(|| io::Error::other("missing stderr"))?;
        for fd in [
            stdin.as_ref().map(AsRawFd::as_raw_fd),
            Some(stdout.as_raw_fd()),
            Some(stderr.as_raw_fd()),
        ]
        .into_iter()
        .flatten()
        {
            // SAFETY: `fd` belongs to a pipe the child handles still own; F_GETFL only reads flags.
            let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
            if flags == -1
                // SAFETY: the same live `fd`; F_SETFL with an int argument only changes its flags.
                || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } == -1
            {
                return Err(io::Error::last_os_error());
            }
        }
        let mut result = ExecResult {
            code: None,
            signal: None,
            timed_out: false,
            stdout: vec![],
            stderr: vec![],
            stdout_truncated: false,
            stderr_truncated: false,
        };
        let mut sent = 0;
        let mut out_closed = false;
        let mut err_closed = false;
        let deadline = Instant::now().checked_add(timeout);
        loop {
            if let Some(pipe) = &mut stdin {
                if sent == input.len() {
                    stdin = None;
                } else {
                    match pipe.write(&input[sent..]) {
                        Ok(len) => sent += len,
                        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => {
                            stdin = None;
                        }
                        Err(error)
                            if matches!(
                                error.kind(),
                                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                            ) => {}
                        Err(error) => return Err(error),
                    }
                }
            }
            out_closed |= drain(
                &mut stdout,
                &mut result.stdout,
                256 * 1024,
                &mut result.stdout_truncated,
            )?;
            err_closed |= drain(
                &mut stderr,
                &mut result.stderr,
                16 * 1024,
                &mut result.stderr_truncated,
            )?;
            // SAFETY: `siginfo_t` is a plain C struct for which all-zero bytes are valid.
            let mut info = unsafe { std::mem::zeroed::<libc::siginfo_t>() };
            // SAFETY: `info` is owned by this frame and outlives the call; `waitid` only writes
            // into it, and WNOWAIT leaves the child for `Child::try_wait` to reap.
            if unsafe {
                libc::waitid(
                    libc::P_PID,
                    pid,
                    &mut info,
                    libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
                )
            } != 0
            {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: `info` was zeroed and then filled by a successful `waitid`, so `si_pid`
            // reads an initialized field (0 when no child has exited).
            if unsafe { info.si_pid() } != 0 && out_closed && err_closed {
                break;
            }
            if stop() || deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                result.timed_out = true;
                break;
            }
            let mut fds = Vec::new();
            if let Some(pipe) = &stdin {
                fds.push(libc::pollfd {
                    fd: pipe.as_raw_fd(),
                    events: libc::POLLOUT,
                    revents: 0,
                });
            }
            if !out_closed {
                fds.push(libc::pollfd {
                    fd: stdout.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                });
            }
            if !err_closed {
                fds.push(libc::pollfd {
                    fd: stderr.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                });
            }
            let wait_ms = deadline.map_or(100, |deadline| {
                deadline
                    .saturating_duration_since(Instant::now())
                    .as_millis()
                    .min(100) as i32
            });
            // SAFETY: `fds` is a live, initialized `pollfd` array of exactly `fds.len()` entries
            // whose descriptors stay open across the call; `poll` only writes `revents`.
            if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, wait_ms) } == -1 {
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::Interrupted {
                    return Err(error);
                }
            }
        }
        Ok(result)
    })();
    // WNOWAIT keeps the session leader reserved until the final group signal.
    // SAFETY: `kill` takes no pointers; the unreaped leader pins `pid` as this child's group id.
    unsafe {
        libc::kill(-(pid as i32), libc::SIGKILL);
    }
    let reap_deadline = Instant::now() + Duration::from_millis(100);
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= reap_deadline {
            // A driver can leave SIGKILL pending in uninterruptible sleep.
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            return result;
        }
        std::thread::sleep(Duration::from_millis(1));
    };
    result.map(|mut result| {
        result.code = status.code();
        result.signal = status.signal();
        result
    })
}

fn drain(
    reader: &mut impl Read,
    output: &mut Vec<u8>,
    limit: usize,
    truncated: &mut bool,
) -> io::Result<bool> {
    let mut bytes = [0; 8192];
    for _ in 0..32 {
        match reader.read(&mut bytes) {
            Ok(0) => return Ok(true),
            Ok(len) => {
                let kept = len.min(limit - output.len());
                output.extend_from_slice(&bytes[..kept]);
                *truncated |= kept < len;
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(false),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(false)
}
