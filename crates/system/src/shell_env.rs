use std::ffi::OsString;
use std::path::PathBuf;
#[cfg(unix)]
use std::time::Duration;

#[cfg(unix)]
use anyhow::Context;

pub use user_env::shell_env::*;

pub fn child_path() -> Option<OsString> {
    let mut path = orx_bin_dir()?.into_os_string();
    if let Some(existing) = search_path().filter(|p| !p.is_empty()) {
        path.push(PATH_LIST_SEPARATOR);
        path.push(existing);
    }
    if let Some(home) = crate::paths::home_dir() {
        path.push(PATH_LIST_SEPARATOR);
        path.push(home.join(".local/bin"));
    }
    Some(path)
}

pub fn orx_bin_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    // A rebuild under a live `orx up` leaves current_exe unresolvable on Linux;
    // the un-canonicalized path still names the right directory.
    let exe = crate::paths::canonicalize(&exe).unwrap_or(exe);
    exe.parent()
        .filter(|dir| dir.is_absolute() && !dir.to_string_lossy().contains(PATH_LIST_SEPARATOR))
        .map(std::path::Path::to_path_buf)
}

pub fn prepare_sharing_env(cmd: &mut tokio::process::Command) {
    cmd.env_remove("ORX_SSH_PROBE");
    #[cfg(unix)]
    cmd.env("ORX_SSH_CONTROL_DIR", crate::paths::ssh_control_dir());
    #[cfg(not(unix))]
    cmd.env_remove("ORX_SSH_CONTROL_DIR");
}

#[cfg(target_os = "macos")]
const DESKTOP_SSH_AGENT: &str = r#"exec launchctl print "gui/$(id -u)""#;
#[cfg(all(unix, not(target_os = "macos")))]
const DESKTOP_SSH_AGENT: &str = "exec systemctl --user show-environment";

#[cfg(unix)]
pub async fn offer_desktop_ssh_agent(command: &mut std::process::Command) {
    const KEY: &str = "SSH_AUTH_SOCK";
    let chosen = command.get_envs().any(|(key, _)| key == KEY);
    let inherited = var(KEY).is_some_and(|socket| std::path::Path::new(&socket).exists());
    if chosen || inherited {
        return;
    }

    let lookup = async {
        let answer = crate::process::tokio_command("/bin/sh")
            .args(["-c", DESKTOP_SSH_AGENT])
            .kill_on_drop(true)
            .output();
        let answer = tokio::time::timeout(Duration::from_secs(5), answer)
            .await
            .context("no answer after 5 seconds")??;
        let stderr = String::from_utf8_lossy(&answer.stderr);
        anyhow::ensure!(
            answer.status.success(),
            "{}: {}",
            answer.status,
            stderr.trim()
        );
        anyhow::Ok(String::from_utf8_lossy(&answer.stdout).into_owned())
    };
    let answer = match lookup.await {
        Ok(answer) => answer,
        Err(error) => {
            eprintln!(
                "orx: `{DESKTOP_SSH_AGENT}` could not find the desktop's SSH agent: {error:#}"
            );
            return;
        }
    };

    let socket = answer.lines().find_map(|line| {
        let value = line.trim().strip_prefix(KEY)?;
        value.strip_prefix(" => ").or(value.strip_prefix('='))
    });
    if let Some(socket) = socket {
        command.env(KEY, socket);
    }
}

#[cfg(windows)]
pub async fn offer_desktop_ssh_agent(_: &mut std::process::Command) {}

pub use crate::invocation::{follow_up, no_run_command, orx};
pub use crate::session::{
    in_local_session, launching_chat_harness, launching_chat_session, trusted_up_port,
    CHAT_HARNESS_ENV, CHAT_SESSION_ENV, LOCAL_SESSION_ENV, UP_AUTH_TOKEN_ENV, UP_PORT_ENV,
    UP_VERSION_ENV,
};
pub use crate::ssh_session::{detect_ssh_session, SshSession};
pub use crate::synced_env::{
    list_synced_env, remove_synced_env_var, synced_env_var, write_synced_env_var,
    write_synced_env_vars,
};
