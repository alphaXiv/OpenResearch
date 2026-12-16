use std::path::Path;
use std::process::Stdio;

use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use super::spec::{bundled_launch, find_cursor, SPEC};

use crate::kit::prepare_env;
use crate::kit::{Adoption, OneShot, OneShotQuality, OneShotReply, TURN_WATCHDOG};
use crate::native_store::{self, NativeStore};
use system::error::{anyhow, Result};

pub(super) fn cursor_command(bin: &Path) -> Command {
    if let Some(launch) = bundled_launch(bin) {
        let mut cmd = system::process::tokio_command(launch.node);
        cmd.arg(launch.index);
        if let Some(name) = bin.file_name() {
            cmd.env("CURSOR_INVOKED_AS", name);
        }
        if let Some(local) = system::config::data_local_dir() {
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
    let cursor_home =
        tokio::task::spawn_blocking(|| native_store::prepare_cursor(NativeStore::Isolated))
            .await??;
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
            Some(detail) => anyhow!("{}", crate::kit::one_line(&detail, 300)),
            None => crate::kit::one_shot_exit_error(out.status, &[&out.stdout]),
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
