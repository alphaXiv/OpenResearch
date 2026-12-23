mod process;

pub use process::Process;

use anyhow::{bail, Result};
use std::ffi::CStr;
use std::fs;
use std::net::{Ipv4Addr, TcpListener};
use std::os::unix::fs::FileTypeExt;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};
use system::process::{command, write_executable};
use tempfile::TempDir;

/// An isolated real SSH server.
/// Clients must use `config_path()`; changing local HOME does not configure OpenSSH.
pub struct Sshd {
    _daemon: Process,
    directory: TempDir,
}

impl Sshd {
    pub fn start() -> Result<Self> {
        let sshd = find_sshd()?;
        // Short paths also leave room for Unix-domain ControlPath sockets on macOS.
        let directory = tempfile::Builder::new()
            .prefix("orx-ssh-")
            .tempdir_in("/tmp")?;
        let root = directory.path();
        let user = account()?;
        let home = root.join("home");
        fs::create_dir(&home)?;
        for name in ["host_key", "client_key"] {
            let output = Process::spawn(
                command("ssh-keygen")
                    .args(["-q", "-t", "ed25519", "-N", "", "-f"])
                    .arg(root.join(name)),
            )?
            .wait(Duration::from_secs(5))?;
            if !output.status.success() {
                bail!(
                    "ssh-keygen failed: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
            }
        }
        write_executable(&root.join("command"), 0o700, |file| {
            write!(
                file,
                r#"#!/bin/sh
HOME='{}'
export HOME
cd "$HOME" || exit 1
if [ -n "$SSH_ORIGINAL_COMMAND" ]; then
  exec /bin/sh -c "$SSH_ORIGINAL_COMMAND"
else
  exec /bin/sh
fi
"#,
                home.display()
            )
        })?;
        let config = root.join("sshd_config");
        let deadline = Instant::now() + Duration::from_secs(8);
        let mut attempts = 0;
        // sshd cannot inherit a bound listener. Retry only its bind race, never configuration errors.
        let (daemon, port) = 'bind: loop {
            attempts += 1;
            let reservation = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
            let port = reservation.local_addr()?.port();
            fs::write(
                &config,
                format!(
                    r#"ListenAddress 127.0.0.1
Port {port}
HostKey {root}/host_key
PidFile {root}/sshd.pid
AuthorizedKeysFile {root}/client_key.pub
StrictModes no
UsePAM no
PasswordAuthentication no
KbdInteractiveAuthentication no
AuthenticationMethods publickey
PermitRootLogin yes
AllowUsers {user}
PermitUserRC no
AllowAgentForwarding no
AllowTcpForwarding no
X11Forwarding no
PermitTTY no
SetEnv HOME={home}
ForceCommand {root}/command
LoginGraceTime 10
"#,
                    root = root.display(),
                    home = home.display(),
                ),
            )?;
            drop(reservation);
            let process = Process::spawn(command(&sshd).args(["-D", "-e", "-f"]).arg(&config))?;
            loop {
                let log = process.stderr()?;
                if log.contains("Server listening on") {
                    break 'bind (process, port);
                }
                if log.contains("Address already in use") {
                    if attempts == 8 {
                        bail!("sshd could not bind after eight attempts: {log}");
                    }
                    break;
                }
                if !log.trim().is_empty() || Instant::now() >= deadline {
                    bail!("sshd did not become ready: {log}");
                }
                thread::sleep(Duration::from_millis(10));
            }
        };
        fs::write(
            root.join("ssh_config"),
            format!(
                r#"Host orx-test
  HostName 127.0.0.1
  Port {port}
  User {user}
  IdentityFile {root}/client_key
  IdentitiesOnly yes
  IdentityAgent none
  BatchMode yes
  StrictHostKeyChecking yes
  UserKnownHostsFile {root}/known_hosts
  GlobalKnownHostsFile /dev/null
  ControlMaster no
  ControlPath {root}/control-%C
  ControlPersist no
  ConnectTimeout 3
  ConnectionAttempts 1
  LogLevel ERROR
"#,
                root = root.display()
            ),
        )?;
        let public_key = fs::read_to_string(root.join("host_key.pub"))?;
        fs::write(
            root.join("known_hosts"),
            format!("[127.0.0.1]:{port} {public_key}"),
        )?;
        Ok(Sshd {
            _daemon: daemon,
            directory,
        })
    }

    pub fn alias(&self) -> &str {
        "orx-test"
    }
    pub fn config_path(&self) -> PathBuf {
        self.directory.path().join("ssh_config")
    }
    pub fn home(&self) -> PathBuf {
        self.directory.path().join("home")
    }
    pub fn directory(&self) -> &Path {
        self.directory.path()
    }
}

impl Drop for Sshd {
    fn drop(&mut self) {
        // Ask masters to exit before destroying the transport; socket paths are private to this test.
        let mut directories = vec![self.directory.path().to_path_buf()];
        while let Some(directory) = directories.pop() {
            if let Ok(entries) = fs::read_dir(directory) {
                for entry in entries.flatten() {
                    if let Ok(kind) = entry.file_type() {
                        if kind.is_dir() {
                            directories.push(entry.path());
                        }
                        if kind.is_socket() {
                            let mut ssh = command("ssh");
                            ssh.arg("-F")
                                .arg(self.config_path())
                                .arg("-S")
                                .arg(entry.path())
                                .args(["-O", "exit", self.alias()]);
                            if let Ok(mut process) = Process::spawn(&mut ssh) {
                                let _ = process.wait(Duration::from_millis(500));
                            }
                        }
                    }
                }
            }
        }
    }
}

fn find_sshd() -> Result<PathBuf> {
    let mut paths = vec![
        PathBuf::from("/usr/sbin/sshd"),
        PathBuf::from("/usr/local/sbin/sshd"),
    ];
    if let Some(path) = std::env::var_os("PATH") {
        paths.extend(std::env::split_paths(&path).map(|directory| directory.join("sshd")));
    }
    for path in paths {
        if path.is_file() {
            return Ok(path);
        }
    }
    bail!("real-sshd tests require OpenSSH sshd. On Debian/Ubuntu install it with `sudo apt-get update && sudo apt-get install -y openssh-server`; on macOS use /usr/sbin/sshd (Remote Login need not be enabled).")
}

fn account() -> Result<String> {
    // SAFETY: passwd is plain C data; all-zero bytes (null pointers, zero ids) are a valid value.
    let mut record = unsafe { std::mem::zeroed::<libc::passwd>() };
    let mut buffer = vec![0; 16384];
    let mut result = std::ptr::null_mut();
    // SAFETY: `record`, `buffer` (with its true length) and `result` are writable and outlive the
    // call; getpwuid_r stores the record's strings in `buffer`.
    let error = unsafe {
        libc::getpwuid_r(
            libc::getuid(),
            &mut record,
            buffer.as_mut_ptr(),
            buffer.len(),
            &mut result,
        )
    };
    if error != 0 || result.is_null() {
        bail!("getpwuid_r failed for current user: {error}");
    }
    // SAFETY: on success pw_name points at a NUL-terminated string inside `buffer`,
    // which is still alive.
    let name = unsafe { CStr::from_ptr(record.pw_name) };
    Ok(name.to_str()?.to_owned())
}
