use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::AsyncWriteExt;

use crate::process::native::{find_claude, launch_settings, CLAUDE_ENTRYPOINT, SPEC};
use agents_contract::{OneShot, OneShotQuality, OneShotReply, OneShotUsage};
use agents_shared::native_store::NativeStore;
use agents_shared::prepare_env;
use system::error::{anyhow, Result};

pub(crate) async fn one_shot(request: OneShot<'_>, tools: bool) -> Result<OneShotReply> {
    let bin = find_claude().ok_or_else(|| anyhow!("{} is not installed", SPEC.name))?;
    if tools {
        let out = claude_one_shot_output(&bin, request, &[]).await?;
        Ok(OneShotReply {
            text: String::from_utf8_lossy(&out).into_owned(),
            usage: None,
        })
    } else {
        let out = claude_one_shot_output(&bin, request, &["--output-format", "json"]).await?;
        claude_result_reply(&out)
    }
}

fn claude_result_reply(out: &[u8]) -> Result<OneShotReply> {
    let result: Value = serde_json::from_slice(out).map_err(|error| {
        anyhow!(
            "Claude Code answered something other than its JSON result ({error}): {}",
            agents_shared::one_line(&String::from_utf8_lossy(out), 200)
        )
    })?;
    let text = result["result"].as_str().unwrap_or_default().to_owned();
    if result["error"] == "authentication_failed" {
        return Err(agents_contract::OneShotAuthError.into());
    }
    if result["is_error"] == true {
        return Err(agents_shared::one_shot_request_error(
            &agents_shared::one_line(&text, 300),
        ));
    }
    let usage = &result["usage"];
    let input = [
        "input_tokens",
        "cache_creation_input_tokens",
        "cache_read_input_tokens",
    ]
    .iter()
    .filter_map(|key| usage[key].as_u64())
    .sum();
    let usage = usage.is_object().then(|| OneShotUsage {
        input_tokens: input,
        output_tokens: usage["output_tokens"].as_u64().unwrap_or_default(),
        cost_usd: result["total_cost_usd"].as_f64(),
    });
    Ok(OneShotReply { text, usage })
}

async fn claude_one_shot_output(
    bin: &Path,
    request: OneShot<'_>,
    extra: &[&str],
) -> Result<Vec<u8>> {
    let model = match request.quality {
        OneShotQuality::Cheap => "haiku",
        OneShotQuality::Standard => "sonnet",
    };
    let mut settings = launch_settings(request.profile.is_some());
    settings["disableAllHooks"] = json!(true);

    let mut cmd = system::process::tokio_command(bin);
    cmd.args([
        "-p",
        "--model",
        model,
        "--max-turns",
        "1",
        "--no-session-persistence",
        "--strict-mcp-config",
        "--tools",
        "",
        "--setting-sources",
        "user",
        "--settings",
        &settings.to_string(),
        "--system-prompt",
        request.system,
    ])
    .args(extra)
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .kill_on_drop(true)
    .current_dir(std::env::temp_dir());
    prepare_env(&mut cmd);
    cmd.env("CLAUDE_CODE_ENTRYPOINT", CLAUDE_ENTRYPOINT);
    let (home, name) = if let Some(profile) = request.profile {
        super::home::profile_home(profile)?;
        let env = super::home::profile_login_env(profile)?;
        let home = env
            .iter()
            .find(|(key, _)| *key == "CLAUDE_CONFIG_DIR")
            .map(|(_, home)| PathBuf::from(home))
            .ok_or_else(|| anyhow!("agent account {profile} has no Claude Code home"))?;
        cmd.envs(env);
        (home, profile)
    } else {
        cmd.env(
            "CLAUDE_SECURESTORAGE_CONFIG_DIR",
            crate::process::native::claude_secure_storage_config_dir(),
        );
        (
            super::home::prepare_claude(NativeStore::Isolated)?,
            "claude",
        )
    };
    cmd.env(
        "CLAUDE_CONFIG_DIR",
        super::home::prepare_claude_one_shot(&home, name)?,
    );
    cmd.env("NO_COLOR", "1");
    let out = run_claude_one_shot_cmd(cmd, request.prompt.to_owned(), request.timeout).await?;
    if !out.status.success() {
        let said = serde_json::from_slice::<Value>(&out.stdout).ok();
        if said
            .as_ref()
            .is_some_and(|said| said["error"] == "authentication_failed")
        {
            return Err(agents_contract::OneShotAuthError.into());
        }
        if let Some(why) = said
            .as_ref()
            .and_then(|said| said["result"].as_str())
            .filter(|why| !why.trim().is_empty())
        {
            return Err(agents_shared::one_shot_request_error(
                &agents_shared::one_line(why, 300),
            ));
        }
        // `-p` prints request failures (bad model, signed out) on stdout; stderr is diagnostics.
        let error = agents_shared::one_shot_exit_error(out.status, &[&out.stdout, &out.stderr]);
        return Err(agents_shared::one_shot_request_error(&error.to_string()));
    }
    Ok(out.stdout)
}

async fn run_claude_one_shot_cmd(
    mut cmd: tokio::process::Command,
    prompt: String,
    timeout: Duration,
) -> Result<Output> {
    let deadline = tokio::time::Instant::now() + timeout;
    let mut child = cmd.spawn()?;
    let mut stdin = child.stdin.take().ok_or_else(|| anyhow!("no stdin"))?;
    let stdin_writer = tokio::spawn(async move {
        let _ = stdin.write_all(prompt.as_bytes()).await;
        let _ = stdin.shutdown().await;
    });
    let result = system::process::agent_output_by(child, deadline).await;
    stdin_writer.abort();
    Ok(result.ok_or_else(|| anyhow!("timed out after {}s", timeout.as_secs()))??)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn one_shot_sends_long_prompt_over_stdin() {
        let dir =
            std::env::temp_dir().join(format!("orx-claude-oneshot-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let captured = dir.join("stdin.txt");

        #[cfg(windows)]
        let script = {
            let path = dir.join("fake-claude.cmd");
            let body = format!(
                "@echo off\r\npowershell -NoProfile -Command \"[Console]::OpenStandardInput().CopyTo([IO.File]::Create('{}'))\"\r\necho {{\"result\":\"ok\"}}\r\n",
                captured.display()
            );
            std::fs::write(&path, body).unwrap();
            path
        };

        #[cfg(not(windows))]
        let script = {
            use std::os::unix::fs::PermissionsExt;
            let path = dir.join("fake-claude.sh");
            let body = format!(
                "#!/bin/sh\ncat > '{}'\nprintf '{{\"result\":\"ok\"}}\\n'\n",
                captured.display()
            );
            std::fs::write(&path, body).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };

        let mut cmd = system::process::tokio_command(&script);
        cmd.args(["-p", "--output-format", "json"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let prompt = format!("line1\n\"quoted\" café 日本語\n{}", "x".repeat(40_000));
        let out = run_claude_one_shot_cmd(cmd, prompt.clone(), Duration::from_secs(15))
            .await
            .unwrap();
        assert!(out.status.success());
        let reply = claude_result_reply(&out.stdout).unwrap();
        assert_eq!(reply.text, "ok");

        let received = std::fs::read_to_string(&captured).unwrap();
        assert_eq!(received, prompt);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn one_shot_handles_early_child_exit_without_hanging() {
        let dir = std::env::temp_dir().join(format!(
            "orx-claude-oneshot-early-exit-{}",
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
        cmd.arg("-p")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let out = run_claude_one_shot_cmd(cmd, "x".repeat(100_000), Duration::from_secs(10))
            .await
            .unwrap();
        assert!(!out.status.success());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
