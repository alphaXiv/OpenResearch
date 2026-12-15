use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde_json::{json, Value};

use system::error::{anyhow, Result};

const STOP_HOOK_TIMEOUT_SECS: u64 = 3600;

pub fn stop_error_path(session_id: &str) -> PathBuf {
    system::data_dir::data_dir().join(format!("agent-antigravity-{session_id}.error.json"))
}

pub fn approvals_path(session_id: &str) -> PathBuf {
    system::data_dir::data_dir().join(format!("agent-antigravity-{session_id}.approvals"))
}

pub(super) fn read_stop_error(session_id: &str, conversation: &str) -> Option<String> {
    let path = stop_error_path(session_id);
    let saved: Value = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
    (saved["conversationId"] == conversation)
        .then(|| saved["error"].as_str().map(str::to_owned))
        .flatten()
}

pub(super) fn write_hooks(repo: &Path) -> Result<()> {
    std::fs::create_dir_all(repo)?;
    let tracked = system::git::command()
        .args(["ls-files", "--error-unmatch", ".agents/hooks.json"])
        .current_dir(repo)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if tracked.success() {
        return Err(anyhow!("This project tracks .agents/hooks.json. Antigravity needs OpenResearch's hooks in an untracked hook file and will not modify the tracked file."));
    }
    let path = repo.join(".agents/hooks.json");
    let mut hooks = match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str::<Value>(&text)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => json!({}),
        Err(error) => return Err(error.into()),
    };
    let object = hooks
        .as_object_mut()
        .ok_or_else(|| anyhow!("Antigravity hooks must be an object"))?;
    let exe = system::paths::spawnable_exe()?;
    #[cfg(not(windows))]
    let command = format!(
        "{} antigravity-gate",
        remote::ssh::sh_quote(&exe.to_string_lossy())
    );
    #[cfg(windows)]
    let command = {
        anyhow::ensure!(
            exe.file_name()
                .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case("orx.exe")),
            "Antigravity's OpenResearch hooks require the executable name orx.exe"
        );
        "orx antigravity-gate".to_string()
    };
    object.remove("openresearch-approval");
    object.insert(
        "openresearch-invocation".into(),
        json!({
            // The stamp is a POSIX shell export.
            "enabled": !cfg!(windows),
            "PreToolUse": [{"matcher": "run_command", "hooks": [{"type": "command", "command": command, "timeout": 60}]}]
        }),
    );
    object.insert(
        "openresearch-subagents".into(),
        json!({
            "enabled": true,
            "PreToolUse": [{"matcher": "invoke_subagent", "hooks": [{"type": "command", "command": command, "timeout": 60}]}]
        }),
    );
    object.insert(
        "openresearch-accounting".into(),
        json!({"enabled": true, "PostInvocation": [{"type": "command", "command": command}]}),
    );
    object.insert(
        "openresearch-background".into(),
        json!({
            "enabled": true,
            "Stop": [{"type": "command", "command": command, "timeout": STOP_HOOK_TIMEOUT_SECS}]
        }),
    );
    std::fs::create_dir_all(path.parent().unwrap())?;
    std::fs::write(path, serde_json::to_vec_pretty(&hooks)?)?;
    Ok(())
}
