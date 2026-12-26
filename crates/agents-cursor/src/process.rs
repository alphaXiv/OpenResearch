pub(crate) mod native;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::process::native::{bundled_launch, cursor_home, cursor_skills_dir, find_cursor, SPEC};

use agents_contract::{Adoption, OneShot, OneShotQuality, OneShotReply};
use agents_shared::agent_home::{
    add_session_file, child_dirs, child_paths, file_name, prepare_links, same_home, AgentHome,
    NativeSessionLocation, SessionFiles,
};
use agents_shared::prepare_env;
use agents_shared::TURN_WATCHDOG;
use system::error::{anyhow, Result};

pub(super) fn cursor_command(bin: &Path) -> Command {
    if let Some(launch) = bundled_launch(bin) {
        let mut cmd = system::process::tokio_command(launch.node);
        cmd.arg(launch.index);
        if let Some(name) = bin.file_name() {
            cmd.env("CURSOR_INVOKED_AS", name);
        }
        if let Some(local) = system::paths::data_local_dir() {
            cmd.env("NODE_COMPILE_CACHE", local.join("cursor-compile-cache"));
        }
        return cmd;
    }
    system::process::tokio_command(bin)
}

pub(super) async fn one_shot(request: OneShot<'_>, tools: bool) -> Result<OneShotReply> {
    if !tools {
        return Err(anyhow!("{} cannot run a request without tools", SPEC.name));
    }
    let bin = find_cursor().ok_or_else(|| anyhow!("{} is not installed", SPEC.name))?;
    let text = cursor_one_shot(&bin, request).await?;
    Ok(OneShotReply { text, usage: None })
}

pub(super) fn adopt(adoption: &Adoption) -> Result<()> {
    if adoption.resume_at.is_none() || adoption.state["per_turn"] != true {
        return Err(anyhow!("Cursor child has no turn checkpoint"));
    }
    Ok(())
}

async fn cursor_one_shot(bin: &Path, request: OneShot<'_>) -> Result<String> {
    let message = format!("{}\n\n{}", request.system, request.prompt);
    let mut cmd = system::process::tokio_command(bin);
    cmd.args([
        "--print",
        "--output-format",
        "text",
        "--mode",
        "ask",
        "--trust",
    ]);
    if let Some(model) = request.model.filter(|model| !model.is_empty()) {
        cmd.args(["--model", model]);
    } else if matches!(request.quality, OneShotQuality::Cheap) {
        cmd.args(["--model", "auto"]);
    }
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .current_dir(std::env::temp_dir());
    prepare_env(&mut cmd);
    let cursor_home = tokio::task::spawn_blocking(|| prepare_cursor(AgentHome::Isolated)).await??;
    cmd.env("CURSOR_CONFIG_DIR", &cursor_home);
    cmd.env("CURSOR_DATA_DIR", &cursor_home);
    cmd.env("NO_COLOR", "1");
    let deadline = tokio::time::Instant::now() + request.timeout;
    let mut child = cmd.spawn()?;
    tokio::time::timeout_at(deadline, send_prompt(&mut child, &message))
        .await
        .map_err(|_| anyhow!("timed out after {}s", request.timeout.as_secs()))??;
    let out = system::process::agent_output_by(child, deadline)
        .await
        .ok_or_else(|| anyhow!("timed out after {}s", request.timeout.as_secs()))??;
    if !out.status.success() {
        let detail = cursor_cli_error(&String::from_utf8_lossy(&out.stderr));
        return Err(match detail {
            Some(detail) => anyhow!("{}", agents_shared::one_line(&detail, 300)),
            None => agents_shared::one_shot_exit_error(out.status, &[&out.stdout]),
        });
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if text.is_empty() {
        return Err(anyhow!("returned no reply"));
    }
    Ok(text)
}

async fn send_prompt(child: &mut tokio::process::Child, prompt: &str) -> Result<()> {
    // Windows batch launchers reject multiline argv; Cursor accepts the prompt on stdin.
    let mut stdin = child.stdin.take().ok_or_else(|| anyhow!("no stdin"))?;
    let result = tokio::time::timeout(TURN_WATCHDOG, stdin.write_all(prompt.as_bytes()))
        .await
        .map_err(|_| anyhow!("Cursor timed out reading its prompt"))?;
    match result {
        Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        result => result.map_err(Into::into),
    }
}

pub(super) fn cursor_cli_error(stderr: &str) -> Option<String> {
    let line = stderr
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    let detail = line
        .strip_prefix("ActionRequiredError:")
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .unwrap_or(line);
    Some(detail.to_string())
}

pub fn cursor_session(native_id: &str) -> Result<Option<NativeSessionLocation>> {
    let isolated = cursor_home(AgentHome::Isolated);
    for (agent_home, root) in [
        (AgentHome::Isolated, isolated.clone()),
        (AgentHome::Personal, cursor_home(AgentHome::Personal)),
    ] {
        if agent_home == AgentHome::Personal && root == isolated {
            continue;
        }
        let path = match cursor_session_path(&root, native_id) {
            Ok(path) => path,
            Err(_) if agent_home == AgentHome::Personal => continue,
            Err(error) => return Err(error),
        };
        if let Some(path) = path {
            return Ok(Some(NativeSessionLocation { agent_home, path }));
        }
    }
    Ok(None)
}

fn cursor_session_path(root: &Path, native_id: &str) -> Result<Option<PathBuf>> {
    for tree in ["chats", "acp-sessions"] {
        if let Some(path) = named_dir_session(&root.join(tree), native_id, 3)? {
            return Ok(Some(path));
        }
    }
    Ok(None)
}

fn named_dir_session(root: &Path, native_id: &str, depth: usize) -> Result<Option<PathBuf>> {
    if depth == 0 {
        return Ok(None);
    }
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if !entry.file_type()?.is_dir() {
            continue;
        }
        if path.file_name().and_then(|name| name.to_str()) == Some(native_id) {
            return Ok(Some(path));
        }
        if let Some(path) = named_dir_session(&path, native_id, depth - 1)? {
            return Ok(Some(path));
        }
    }
    Ok(None)
}

pub fn prepare_cursor(agent_home: AgentHome) -> Result<PathBuf> {
    let root = cursor_home(agent_home);
    let personal = cursor_home(AgentHome::Personal);
    if agent_home == AgentHome::Personal || root == personal {
        std::fs::create_dir_all(&root)?;
        return Ok(root);
    }
    prepare_links(
        &root,
        &personal,
        &[
            personal.join("cli-config.json"),
            cursor_skills_dir(),
            personal.join("skills-cursor"),
            personal.join("plugins"),
        ],
    )?;
    Ok(root)
}

pub fn isolated_session_files(agents: &Path) -> Result<SessionFiles> {
    let mut sessions = SessionFiles::new();
    let cursor = agents.join("cursor");
    if same_home(&cursor, &cursor_home(AgentHome::Personal)) {
        return Ok(sessions);
    }
    for workspace in child_dirs(&cursor.join("chats"))? {
        for path in child_paths(&workspace)? {
            add_session_file(&mut sessions, file_name(&path).as_deref(), path);
        }
    }
    for path in child_paths(&cursor.join("acp-sessions"))? {
        add_session_file(&mut sessions, file_name(&path).as_deref(), path);
    }
    Ok(sessions)
}
