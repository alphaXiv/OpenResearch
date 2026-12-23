use std::path::Path;
use std::process::{Command, Output, Stdio};

use crate::error::{anyhow, Result};

pub fn long_paths() -> &'static [&'static str] {
    if cfg!(windows) {
        &["-c", "core.longpaths=true"]
    } else {
        &[]
    }
}

#[cfg(not(windows))]
pub fn command() -> Command {
    let mut command = crate::process::command("git");
    command.stdin(Stdio::null()).env("ORX_GIT_GUARD", "off");
    command
}

#[cfg(windows)]
pub fn command() -> Command {
    use std::os::windows::process::CommandExt;
    let mut command = crate::process::command("git");
    command.stdin(Stdio::null()).env("ORX_GIT_GUARD", "off");
    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    command
}

/// Run git with `args`, returning trimmed stdout; failures carry git's stderr.
/// Headless: git must fail fast rather than prompt on /dev/tty (these calls
/// run under a server, where a prompt would hang a worker forever).
pub fn run(dir: Option<&Path>, args: &[&str]) -> Result<String> {
    let mut cmd = command();
    if let Some(dir) = dir {
        cmd.current_dir(dir);
    }
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    if std::env::var_os("GIT_SSH_COMMAND").is_none() && std::env::var_os("GIT_SSH").is_none() {
        cmd.env("GIT_SSH_COMMAND", ssh_command("ssh -oBatchMode=yes"));
    }
    let out = cmd
        .args(long_paths())
        .args(args)
        .output()
        .map_err(|e| anyhow!("Could not run git: {e}"))?;
    if !out.status.success() {
        return Err(anyhow!(
            "git {} failed: {}",
            args.join(" "),
            failure_detail(&out)
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

pub fn local_head_sha(path: &Path, branch: &str) -> Result<String> {
    run(
        Some(path),
        &[
            "rev-parse",
            "--verify",
            &format!("refs/heads/{branch}^{{commit}}"),
        ],
    )
}

pub fn failure_detail(output: &Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if stderr.is_empty() {
        output.status.to_string()
    } else {
        stderr
    }
}

#[cfg(unix)]
pub fn ssh_command(base: &str) -> String {
    base.to_string()
}

#[cfg(not(unix))]
pub fn ssh_command(base: &str) -> String {
    format!("{base} -oControlMaster=no -oControlPath=none")
}
