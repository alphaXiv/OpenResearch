use std::path::PathBuf;

use sha2::{Digest as _, Sha256};

use crate::targets::{
    safe_session_name, target_event_pointer, CHAT_TARGET_FILE_ENV, CHAT_TARGET_POINTER_ENV,
};
use store::Store;
use system::error::{anyhow, Result};
use system::shell_env::{
    CHAT_HARNESS_ENV, CHAT_SESSION_ENV, LOCAL_SESSION_ENV, UP_AUTH_TOKEN_ENV, UP_PORT_ENV,
    UP_VERSION_ENV,
};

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

pub(crate) fn shell_hook_dir(session_id: &str) -> PathBuf {
    system::paths::data_dir()
        .join("chat-shell")
        .join(safe_session_name(session_id))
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
        system::shell_env::list_synced_env()
            .into_iter()
            .find_map(|(candidate, value)| (candidate == key).then(|| value.into()))
    })
}

pub struct AgentEnv {
    up_port: u16,
    auth_token: String,
    agent_key: String,
    chats: &'static dyn store::ChatTables,
}

impl AgentEnv {
    pub fn new(
        up_port: u16,
        auth_token: String,
        agent_key: String,
        chats: &'static dyn store::ChatTables,
    ) -> Self {
        Self {
            up_port,
            auth_token,
            agent_key,
            chats,
        }
    }

    pub fn up_port(&self) -> u16 {
        self.up_port
    }

    pub fn auth_token(&self) -> &str {
        &self.auth_token
    }

    pub fn agent_token(&self, session_id: &str) -> String {
        Sha256::digest(format!("{}:{session_id}", self.agent_key).as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    pub(crate) fn mcp_server(&self, session_id: &str) -> Result<McpServer> {
        let command = system::paths::spawnable_exe()
            .map_err(|e| anyhow!("cannot resolve the orx binary for its MCP server: {e}"))?;
        Ok(McpServer {
            command: command.to_string_lossy().into_owned(),
            args: ["mcp"],
            env: [
                ("ORX_UP_PORT", self.up_port.to_string()),
                ("ORX_SESSION_ID", session_id.to_string()),
                ("ORX_AGENT_TOKEN", self.agent_token(session_id)),
            ],
        })
    }

    pub async fn prepare(
        &self,
        cmd: &mut tokio::process::Command,
        session_id: &str,
        harness: &agents::Harness,
        up_port: Option<u16>,
    ) -> Result<()> {
        set_chat_session_env(cmd, session_id, harness, up_port, self)?;
        system::shell_env::offer_desktop_ssh_agent(cmd.as_std_mut()).await;
        Ok(())
    }
}

fn set_chat_session_env(
    cmd: &mut tokio::process::Command,
    session_id: &str,
    harness: &agents::Harness,
    up_port: Option<u16>,
    env: &AgentEnv,
) -> system::error::Result<()> {
    let data_dir = system::paths::canonical_data_dir().map_err(|error| {
        anyhow!("The agent could not be given this dashboard's data directory: {error:#}")
    })?;
    let (project_vars, repo) = Store::open_read_only(data_dir.clone())
        .and_then(
            |store| match env.chats.get_chat_session(&store, session_id)? {
                Some(session) => Ok((
                    ::projects::project_env(&store, &session.project_id)?,
                    ::projects::get_local_project(&store, &session.project_id)?
                        .map(|project| PathBuf::from(project.repo_path)),
                )),
                None => Ok((Vec::new(), None)),
            },
        )
        .map_err(|error| {
            anyhow!("The agent could not be given this project's variables: {error:#}")
        })?;
    let mut saved_env: std::collections::BTreeMap<String, String> =
        system::shell_env::list_synced_env().into_iter().collect();
    for var in project_vars {
        saved_env.insert(var.key, var.value);
    }
    let prepared: std::collections::HashSet<std::ffi::OsString> = cmd
        .as_std()
        .get_envs()
        .map(|(key, _)| key.to_owned())
        .collect();
    for (key, value) in saved_env {
        if agents::skips_saved_env(harness, &key) || prepared.contains(std::ffi::OsStr::new(&key)) {
            continue;
        }
        if system::shell_env::var(&key).is_none() {
            cmd.env(key, value);
        }
    }
    if let Some(repo) = repo {
        crate::git_guard::install(cmd.as_std_mut(), &repo).map_err(|error| {
            anyhow!("This project's Git history could not be protected from the agent: {error:#}")
        })?;
    }
    cmd.env(CHAT_SESSION_ENV, session_id);
    cmd.env(CHAT_HARNESS_ENV, harness.to_string());
    cmd.env("ORX_DATA_DIR", data_dir);
    cmd.env(LOCAL_SESSION_ENV, "1");
    cmd.env("ORX_SESSION_ID", session_id);
    cmd.env("ORX_AGENT_TOKEN", env.agent_token(session_id));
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
    cmd.env(UP_AUTH_TOKEN_ENV, &env.auth_token);
    // PATH_GUARD joins on `:`, which a drive letter splits; on Windows only prepare_env's
    // fronting applies.
    #[cfg(windows)]
    cmd.env_remove(BIN_DIR_ENV);
    #[cfg(not(windows))]
    match system::shell_env::orx_bin_dir() {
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
        .or_else(system::paths::home_dir);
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

pub const WAIT_MAX_SECONDS: u64 = 1800;
pub(crate) const TOOL_TIMEOUT_SECONDS: u64 = WAIT_MAX_SECONDS + 60;

pub(crate) struct McpServer {
    pub(crate) command: String,
    pub(crate) args: [&'static str; 1],
    pub(crate) env: [(&'static str, String); 3],
}
