use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::process::native::{find_codex, SPEC};
use agents_contract::{OneShot, OneShotQuality, OneShotReply, OneShotUsage};
use agents_shared::native_store::NativeStore;
use system::error::{anyhow, Result};

pub(crate) async fn one_shot(request: OneShot<'_>, tools: bool) -> Result<OneShotReply> {
    let bin = find_codex().ok_or_else(|| anyhow!("{} is not installed", SPEC.name))?;
    if tools {
        let text = codex_one_shot(&bin, request).await?;
        Ok(OneShotReply { text, usage: None })
    } else {
        codex_exec_one_shot(&bin, request, true).await
    }
}

async fn codex_one_shot(bin: &Path, request: OneShot<'_>) -> Result<String> {
    codex_exec_one_shot(bin, request, false)
        .await
        .map(|reply| reply.text)
}

const NO_TOOLS: &[&str] = &[
    "features.shell_tool=false",
    "features.unified_exec=false",
    "features.apply_patch_freeform=false",
    "features.image_generation=false",
    "features.multi_agent=false",
    "features.apps=false",
    "features.browser_use=false",
    "features.computer_use=false",
    "features.in_app_browser=false",
    "features.sleep_tool=false",
    "features.goals=false",
    "features.hooks=false",
    "features.tool_suggest=false",
    "features.skill_search=false",
    "features.code_mode_host=false",
    "web_search=\"disabled\"",
];

const WORDS_ONLY: &[&str] = &["agent_message", "reasoning", "error"];

async fn codex_exec_one_shot(
    bin: &Path,
    request: OneShot<'_>,
    tool_free: bool,
) -> Result<OneShotReply> {
    let effort = match request.quality {
        OneShotQuality::Cheap => "low",
        OneShotQuality::Standard => "medium",
    };
    let message = format!("{}\n\n{}", request.system, request.prompt);
    let mut cmd = system::process::tokio_command(bin);
    cmd.args(["exec", "--ephemeral", "--json", "--skip-git-repo-check"])
        .args(["-c", "sandbox_mode=\"read-only\""])
        .args(["-c", "approval_policy=\"never\""])
        .args(["-c", &format!("model_reasoning_effort=\"{effort}\"")])
        .args(request.model.iter().flat_map(|model| ["-m", model]))
        .args(["-c", "mcp_servers={}"])
        .args(["-c", "features.plugins=false"])
        .args(["-c", "features.hooks=false"]);
    if tool_free {
        cmd.args(NO_TOOLS.iter().flat_map(|switch| ["-c", switch]));
    }
    cmd.arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .current_dir(std::env::temp_dir());
    agents_shared::prepare_env(&mut cmd);
    let (home, name) = match request.profile {
        Some(id) => (super::home::prepare_profile(id)?, id),
        None => (super::home::prepare_codex(NativeStore::Isolated)?, "codex"),
    };
    let sqlite = crate::process::native::codex_home(NativeStore::Isolated);
    cmd.env(
        "CODEX_HOME",
        super::home::prepare_codex_one_shot(&home, name)?,
    );
    cmd.args([
        "-c",
        &format!("sqlite_home={}", super::home::toml_string(&sqlite)),
    ]);
    cmd.env("NO_COLOR", "1");
    run_codex_exec_cmd(cmd, message, request.timeout, tool_free).await
}

async fn run_codex_exec_cmd(
    mut cmd: tokio::process::Command,
    message: String,
    timeout: Duration,
    tool_free: bool,
) -> Result<OneShotReply> {
    let deadline = tokio::time::Instant::now() + timeout;
    let timeout_secs = timeout.as_secs();
    let mut child = cmd.spawn()?;
    let mut stdin = child.stdin.take().ok_or_else(|| anyhow!("no stdin"))?;
    let stdout = child.stdout.take().ok_or_else(|| anyhow!("no stdout"))?;
    let stdin_writer = tokio::spawn(async move {
        let _ = stdin.write_all(message.as_bytes()).await;
        let _ = stdin.shutdown().await;
    });
    let (status, last, error, usage) = tokio::spawn(async move {
        let mut lines = BufReader::new(stdout).lines();
        let mut last = None;
        let mut error = None;
        let mut usage = None;
        let finished = tokio::time::timeout_at(deadline, async {
            while let Ok(Some(line)) = lines.next_line().await {
                if tool_free {
                    if let Some(refusal) = exec_line_tool(&line) {
                        let _ = child.kill().await;
                        return Err(anyhow!("{refusal}"));
                    }
                }
                if let Some(text) = exec_line_agent_message(&line) {
                    last = Some(text);
                } else if let Some(message) = exec_line_error(&line) {
                    error = Some(message);
                } else if let Some(used) = exec_line_usage(&line) {
                    usage = Some(used);
                }
            }
            Ok(child.wait().await?)
        })
        .await;
        stdin_writer.abort();
        let Ok(status) = finished else {
            system::process::ask_agent_to_stop(&mut child, None).await;
            return Err(anyhow!("timed out after {timeout_secs}s"));
        };
        Ok((status?, last, error, usage))
    })
    .await??;
    match (status.success(), last, error) {
        (_, _, Some(error)) if error.is::<agents_contract::OneShotAuthError>() => Err(error),
        (true, Some(text), _) => Ok(OneShotReply { text, usage }),
        (_, _, Some(error)) => Err(error),
        (true, None, None) => Err(anyhow!("returned no reply")),
        (false, _, None) => Err(anyhow!("{status}")),
    }
}

fn exec_line_tool(line: &str) -> Option<String> {
    let event = serde_json::from_str::<Value>(line).ok()?;
    let item = event.get("item")?;
    let kind = item
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    if !WORDS_ONLY.contains(&kind) {
        return Some(format!(
            "Codex started a {kind} in a request that allows no tools, so it was stopped"
        ));
    }
    let message = item.get("message").and_then(Value::as_str)?;
    let ignored = NO_TOOLS
        .iter()
        .map(|switch| switch.split('=').next().unwrap_or(switch))
        .find(|key| message.contains(&format!("`{key}` is ignored")))?;
    Some(format!(
        "This Codex does not know `{ignored}`, so it cannot run a request without tools; update Codex"
    ))
}

fn exec_line_usage(line: &str) -> Option<OneShotUsage> {
    let event = serde_json::from_str::<Value>(line).ok()?;
    if event.get("type").and_then(Value::as_str) != Some("turn.completed") {
        return None;
    }
    let usage = event.get("usage")?;
    Some(OneShotUsage {
        input_tokens: usage
            .get("input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or_default(),
        output_tokens: usage
            .get("output_tokens")
            .and_then(Value::as_u64)
            .unwrap_or_default(),
        cost_usd: None,
    })
}

fn exec_line_error(line: &str) -> Option<system::error::Error> {
    let event = serde_json::from_str::<Value>(line).ok()?;
    let message = match event.get("type").and_then(Value::as_str)? {
        "error" => event.get("message"),
        "turn.failed" => event.get("error").and_then(|error| error.get("message")),
        _ => None,
    }?
    .as_str()?;
    let nested = serde_json::from_str::<Value>(message).ok();
    if nested.as_ref().is_some_and(|body| {
        body["status"] == 401 || body["error"]["type"] == "authentication_error"
    }) {
        return Some(agents_contract::OneShotAuthError.into());
    }
    let inner = nested
        .as_ref()
        .and_then(|body| body["error"]["message"].as_str());
    Some(agents_shared::one_shot_request_error(
        inner.unwrap_or(message),
    ))
}

fn exec_line_agent_message(line: &str) -> Option<String> {
    let event = serde_json::from_str::<Value>(line).ok()?;
    let msg = event.get("msg").unwrap_or(&event);
    match msg.get("type").and_then(Value::as_str)? {
        "agent_message" => msg
            .get("message")
            .and_then(Value::as_str)
            .map(str::to_string),
        "item.completed" => {
            let item = msg.get("item")?;
            if item.get("type").and_then(Value::as_str) != Some("agent_message") {
                return None;
            }
            item.get("text").and_then(Value::as_str).map(str::to_string)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn one_shot_sends_multiline_and_long_prompt_over_stdin() {
        let dir =
            std::env::temp_dir().join(format!("orx-codex-oneshot-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let captured = dir.join("stdin.txt");

        #[cfg(windows)]
        let script = {
            let path = dir.join("fake-codex.cmd");
            // Read stdin verbatim into the capture file via PowerShell, then emit a Codex JSON reply.
            let body = format!(
                "@echo off\r\npowershell -NoProfile -Command \"[Console]::OpenStandardInput().CopyTo([IO.File]::Create('{}'))\"\r\necho {{\"type\":\"item.completed\",\"item\":{{\"type\":\"agent_message\",\"text\":\"ok\"}}}}\r\n",
                captured.display()
            );
            std::fs::write(&path, body).unwrap();
            path
        };

        #[cfg(not(windows))]
        let script = {
            use std::os::unix::fs::PermissionsExt;
            let path = dir.join("fake-codex.sh");
            let body = format!(
                "#!/bin/sh\ncat > '{}'\nprintf '{{\"type\":\"item.completed\",\"item\":{{\"type\":\"agent_message\",\"text\":\"ok\"}}}}\\n'\n",
                captured.display()
            );
            std::fs::write(&path, body).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };

        let mut cmd = system::process::tokio_command(&script);
        cmd.args(["exec", "--ephemeral", "--json", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);

        let prompt = format!(
            "line1\n\"quoted\" 'single' café 日本語\n{}",
            "x".repeat(40_000)
        );
        let reply = run_codex_exec_cmd(cmd, prompt.clone(), Duration::from_secs(15), true)
            .await
            .unwrap();
        assert_eq!(reply.text, "ok");

        let received = std::fs::read_to_string(&captured).unwrap();
        assert_eq!(received, prompt);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn one_shot_handles_early_child_exit_without_hanging() {
        let dir = std::env::temp_dir().join(format!(
            "orx-codex-oneshot-early-exit-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        #[cfg(windows)]
        let script = {
            let path = dir.join("exit-early.cmd");
            std::fs::write(&path, "@echo off\r\nexit /b 1\r\n").unwrap();
            path
        };

        #[cfg(not(windows))]
        let script = {
            use std::os::unix::fs::PermissionsExt;
            let path = dir.join("exit-early.sh");
            std::fs::write(&path, "#!/bin/sh\nexit 1\n").unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };

        let mut cmd = system::process::tokio_command(&script);
        cmd.arg("-")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);

        let result =
            run_codex_exec_cmd(cmd, "x".repeat(100_000), Duration::from_secs(10), true).await;
        assert!(result.is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
