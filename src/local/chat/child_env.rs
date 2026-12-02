use std::path::PathBuf;

use super::delegation;
use super::targets::{
    safe_session_name, target_event_pointer, CHAT_TARGET_FILE_ENV, CHAT_TARGET_POINTER_ENV,
};
use crate::error::{anyhow, Result};
use crate::store::Store;

const CHAT_SHELL_ENV: &str = "env";

pub fn export_to_chat_shell(session_id: &str, vars: &[(&str, &str)]) -> Result<bool> {
    use std::io::Write;

    let dir = shell_hook_dir(session_id);
    if !dir.join("bash_env").is_file() {
        return Ok(false);
    }
    let lines: String = vars
        .iter()
        .map(|(key, value)| format!("export {key}='{}'\n", value.replace('\'', "'\\''")))
        .collect();
    let path = dir.join(CHAT_SHELL_ENV);
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .and_then(|mut file| file.write_all(lines.as_bytes()))
        .map_err(|error| anyhow!("could not write {}: {error}", path.display()))?;
    Ok(true)
}

pub(super) fn shell_hook_dir(session_id: &str) -> PathBuf {
    crate::store::data_dir()
        .join("chat-shell")
        .join(safe_session_name(session_id))
}

pub(super) fn child_path() -> Option<std::ffi::OsString> {
    let mut path = orx_bin_dir()?.into_os_string();
    if let Some(existing) = crate::local::shell_env::search_path().filter(|p| !p.is_empty()) {
        path.push(crate::local::shell_env::PATH_LIST_SEPARATOR);
        path.push(existing);
    }
    Some(path)
}

pub fn prepare_env(cmd: &mut tokio::process::Command) {
    if let Some(path) = child_path() {
        cmd.env("PATH", path);
    }
    crate::local::shell_env::restore_host_gui_env(cmd.as_std_mut());
    for (key, value) in crate::config::list_synced_env() {
        if crate::local::shell_env::var(&key).is_none() {
            cmd.env(key, value);
        }
    }
    crate::jobs::ssh::prepare_sharing_env(cmd);
    cmd.env("DISABLE_AUTOUPDATER", "1");
    cmd.env_remove("ORX_INVOCATION_CONTEXT");
}

pub const CHAT_SESSION_ENV: &str = "ORX_CHAT_SESSION_ID";

pub const CHAT_HARNESS_ENV: &str = "ORX_CHAT_HARNESS";

pub const LOCAL_SESSION_ENV: &str = "ORX_LOCAL_SESSION";

pub const UP_PORT_ENV: &str = "ORX_UP_PORT";

pub const UP_VERSION_ENV: &str = "ORX_UP_VERSION";

pub const UP_AUTH_TOKEN_ENV: &str = "ORX_UP_AUTH_TOKEN";

static UP_AUTH_TOKEN: std::sync::OnceLock<String> = std::sync::OnceLock::new();

pub(crate) fn set_up_auth_token(token: String) {
    let _ = UP_AUTH_TOKEN.set(token);
}

pub(crate) fn up_auth_token() -> Option<&'static str> {
    UP_AUTH_TOKEN.get().map(String::as_str)
}

const BIN_DIR_ENV: &str = "ORX_BIN_DIR";

/// Re-front [`BIN_DIR_ENV`] on `PATH` once the user's own startup file has run:
/// a profile prepending its bin dir, or macOS `path_helper`, would otherwise
/// pick which `orx` an agent's `orx …` reaches. Every zsh mode and every
/// non-interactive bash sources a file this rides on; an interactive bash
/// ignores `BASH_ENV`. A harness that snapshots the user's shell inherits the
/// guarded order, because capturing the snapshot runs these same files.
const PATH_GUARD: &str =
    "if [ -n \"${ORX_BIN_DIR-}\" ] && [ \"${PATH%%:*}\" != \"$ORX_BIN_DIR\" ]; then\n\
     export PATH=\"$ORX_BIN_DIR${PATH:+:$PATH}\"\n\
     fi\n";

fn orx_bin_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    // A rebuild under a live `orx up` leaves current_exe unresolvable on Linux;
    // the un-canonicalized path still names the right directory.
    let exe = crate::paths::canonicalize(&exe).unwrap_or(exe);
    exe.parent()
        .filter(|dir| {
            dir.is_absolute()
                && !dir
                    .to_string_lossy()
                    .contains(crate::local::shell_env::PATH_LIST_SEPARATOR)
        })
        .map(std::path::Path::to_path_buf)
}

fn shell_single_quote(path: &std::path::Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"))
}

fn zsh_startup_wrapper(name: &str) -> String {
    format!(
        "_ORX_CHAT_SHIM_ZDOTDIR=$ZDOTDIR\n\
         ZDOTDIR=$_ORX_CHAT_USER_ZDOTDIR\n\
         [[ -r \"$ZDOTDIR/{name}\" ]] && source \"$ZDOTDIR/{name}\"\n\
         _ORX_CHAT_USER_ZDOTDIR=$ZDOTDIR\n\
         ZDOTDIR=$_ORX_CHAT_SHIM_ZDOTDIR\n"
    ) + PATH_GUARD
}

fn zshenv_hook(original_zdotdir: &std::path::Path) -> String {
    format!(
        "_ORX_CHAT_SHIM_ZDOTDIR=$ZDOTDIR\n\
         _ORX_CHAT_USER_ZDOTDIR={}\n\
         ZDOTDIR=$_ORX_CHAT_USER_ZDOTDIR\n\
         [[ -r \"$ZDOTDIR/.zshenv\" ]] && source \"$ZDOTDIR/.zshenv\"\n\
         _ORX_CHAT_USER_ZDOTDIR=$ZDOTDIR\n\
         ZDOTDIR=$_ORX_CHAT_SHIM_ZDOTDIR\n\
         [[ -r \"$ZDOTDIR/{CHAT_SHELL_ENV}\" ]] && source \"$ZDOTDIR/{CHAT_SHELL_ENV}\"\n\
         export ORX_CHAT_TOOL_SCOPE=\"zsh-$$\"\n\
         export ORX_CHAT_TOOL_COMMAND=\"${{ZSH_EXECUTION_STRING-}}\"\n\
         if [[ -z \"${{ORX_CHAT_TARGET_FILE-}}\" && -r \"${{ORX_CHAT_TARGET_POINTER-}}\" ]]; then\n\
           export ORX_CHAT_TARGET_FILE=$(<\"$ORX_CHAT_TARGET_POINTER\")\n\
         elif [[ -z \"${{ORX_CHAT_TARGET_FILE-}}\" ]]; then\n\
           unset ORX_CHAT_TARGET_FILE\n\
         fi\n",
        shell_single_quote(original_zdotdir)
    ) + PATH_GUARD
}

fn bash_env_hook(original: Option<String>) -> String {
    let source = original
        .map(|value| {
            format!(
                "_ORX_CHAT_USER_BASH_ENV={}\n\
                 eval \"_ORX_CHAT_USER_BASH_ENV=\\\"$_ORX_CHAT_USER_BASH_ENV\\\"\"\n\
                 [[ -r \"$_ORX_CHAT_USER_BASH_ENV\" ]] && source \"$_ORX_CHAT_USER_BASH_ENV\"\n",
                shell_single_quote(std::path::Path::new(&value))
            )
        })
        .unwrap_or_default();
    format!(
        "{source}\
         [[ -r \"${{BASH_ENV%/*}}/{CHAT_SHELL_ENV}\" ]] && source \"${{BASH_ENV%/*}}/{CHAT_SHELL_ENV}\"\n\
         export ORX_CHAT_TOOL_SCOPE=\"bash-$$\"\n\
         export ORX_CHAT_TOOL_COMMAND=\"${{BASH_EXECUTION_STRING-}}\"\n\
         if [[ -z \"${{ORX_CHAT_TARGET_FILE-}}\" && -r \"${{ORX_CHAT_TARGET_POINTER-}}\" ]]; then\n\
           export ORX_CHAT_TARGET_FILE=$(<\"$ORX_CHAT_TARGET_POINTER\")\n\
         elif [[ -z \"${{ORX_CHAT_TARGET_FILE-}}\" ]]; then\n\
           unset ORX_CHAT_TARGET_FILE\n\
         fi\n"
    ) + PATH_GUARD
}

fn child_env_value(key: &str) -> Option<std::ffi::OsString> {
    std::env::var_os(key).or_else(|| {
        crate::config::list_synced_env()
            .into_iter()
            .find_map(|(candidate, value)| (candidate == key).then(|| value.into()))
    })
}

pub fn set_chat_session_env(
    cmd: &mut tokio::process::Command,
    session_id: &str,
    harness: &str,
    up_port: Option<u16>,
) -> crate::error::Result<()> {
    let data_dir = crate::commands::remote_host::canonical_data_dir().map_err(|error| {
        anyhow!("The agent could not be given this dashboard's data directory: {error:#}")
    })?;
    let project_vars = Store::open_read_only(data_dir.clone())
        .and_then(|store| match store.get_chat_session(session_id)? {
            Some(session) => store.project_env(&session.project_id),
            None => Ok(Vec::new()),
        })
        .map_err(|error| {
            anyhow!("The agent could not be given this project's variables: {error:#}")
        })?;
    for var in project_vars {
        if crate::local::shell_env::var(&var.key).is_none() {
            cmd.env(var.key, var.value);
        }
    }
    cmd.env(CHAT_SESSION_ENV, session_id);
    cmd.env(CHAT_HARNESS_ENV, harness);
    cmd.env("ORX_DATA_DIR", data_dir);
    cmd.env(LOCAL_SESSION_ENV, "1");
    cmd.env("ORX_SESSION_ID", session_id);
    cmd.env("ORX_AGENT_TOKEN", delegation::agent_token(session_id));
    match up_port {
        Some(port) => {
            cmd.env(UP_PORT_ENV, port.to_string());
            cmd.env(UP_VERSION_ENV, env!("CARGO_PKG_VERSION"));
        }
        None => {
            cmd.env_remove(UP_PORT_ENV);
            cmd.env_remove(UP_VERSION_ENV);
        }
    }
    match up_auth_token() {
        Some(token) => {
            cmd.env(UP_AUTH_TOKEN_ENV, token);
        }
        None => {
            cmd.env_remove(UP_AUTH_TOKEN_ENV);
        }
    }
    // PATH_GUARD joins on `:`, which a drive letter splits; on Windows only prepare_env's
    // fronting applies.
    #[cfg(windows)]
    cmd.env_remove(BIN_DIR_ENV);
    #[cfg(not(windows))]
    match orx_bin_dir() {
        Some(dir) => {
            cmd.env(BIN_DIR_ENV, dir);
        }
        None => {
            cmd.env_remove(BIN_DIR_ENV);
        }
    }
    cmd.env_remove(CHAT_TARGET_FILE_ENV);
    cmd.env_remove(CHAT_TARGET_POINTER_ENV);

    let shell_dir = shell_hook_dir(session_id);
    if std::fs::create_dir_all(&shell_dir).is_err() {
        return Ok(());
    }
    match std::fs::remove_file(shell_dir.join(CHAT_SHELL_ENV)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            return Err(anyhow!(
                "could not clear {}: {error}",
                shell_dir.join(CHAT_SHELL_ENV).display()
            ))
        }
        _ => {}
    }
    let original_zdotdir = child_env_value("ZDOTDIR")
        .map(PathBuf::from)
        .or_else(crate::config::home_dir);
    let Some(original_zdotdir) = original_zdotdir else {
        return Ok(());
    };
    let pointer = target_event_pointer(session_id);
    let zshenv = zshenv_hook(&original_zdotdir);
    let mut hooks = vec![(".zshenv", zshenv)];
    hooks.extend(
        [".zprofile", ".zshrc", ".zlogin", ".zlogout"]
            .into_iter()
            .map(|name| (name, zsh_startup_wrapper(name))),
    );
    if hooks
        .iter()
        .any(|(name, contents)| std::fs::write(shell_dir.join(name), contents).is_err())
    {
        return Ok(());
    }

    let bash_env = shell_dir.join("bash_env");
    let original_bash_env =
        child_env_value("BASH_ENV").map(|value| value.to_string_lossy().into_owned());
    let bash_hook = bash_env_hook(original_bash_env);
    if std::fs::write(&bash_env, bash_hook).is_err() {
        return Ok(());
    }

    cmd.env(CHAT_TARGET_POINTER_ENV, pointer);
    cmd.env("ZDOTDIR", shell_dir);
    cmd.env("BASH_ENV", bash_env);
    Ok(())
}

pub fn launching_chat_session() -> Option<String> {
    std::env::var(CHAT_SESSION_ENV)
        .ok()
        .filter(|s| !s.is_empty())
}

pub fn launching_chat_harness() -> Option<String> {
    std::env::var(CHAT_HARNESS_ENV)
        .ok()
        .filter(|harness| !harness.is_empty())
}

pub fn in_local_session() -> bool {
    std::env::var(LOCAL_SESSION_ENV).is_ok_and(|v| !v.is_empty())
}

pub fn trusted_up_port() -> Result<Option<u16>> {
    if !in_local_session() {
        return Ok(None);
    }
    let raw = std::env::var(UP_PORT_ENV).map_err(|_| {
        anyhow!("This agent session lost its link to the orx up server; restart `orx up`.")
    })?;
    let port = raw
        .parse::<u16>()
        .ok()
        .filter(|port| *port != 0)
        .ok_or_else(|| {
            anyhow!("This agent session has an invalid orx up link; restart `orx up`.")
        })?;
    Ok(Some(port))
}

pub fn harness_log(name: &str) -> Result<std::fs::File> {
    let path = harness_log_path(name);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| anyhow!("Could not create {}: {}", parent.display(), e))?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(&path)
        .map_err(|e| anyhow!("Could not open {}: {}", path.display(), e))
}

pub(crate) fn harness_log_path(name: &str) -> PathBuf {
    crate::store::data_dir().join(format!("agent-{name}.log"))
}
