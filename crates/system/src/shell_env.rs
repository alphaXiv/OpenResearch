use std::ffi::OsString;
use std::path::PathBuf;

pub use user_env::shell_env::*;

pub fn child_path() -> Option<OsString> {
    let mut path = orx_bin_dir()?.into_os_string();
    if let Some(existing) = search_path().filter(|p| !p.is_empty()) {
        path.push(PATH_LIST_SEPARATOR);
        path.push(existing);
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
