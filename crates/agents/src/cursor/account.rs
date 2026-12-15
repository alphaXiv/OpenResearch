use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::Value;

use super::config::cursor_command;
use crate::detect::{api_key, ModelInfo};
use crate::options::REASONING_DEFAULT_ID;
use crate::prepare_env;
use system::error::Result;

const AUTH_STATUS_TIMEOUT: Duration = Duration::from_secs(10);
const MODELS_TIMEOUT: Duration = Duration::from_secs(15);

async fn cursor_status(bin: &Path) -> Result<bool, CursorStatusError> {
    let value = cursor_command_json(bin, &["status", "--format", "json"]).await?;
    value
        .get("isAuthenticated")
        .and_then(Value::as_bool)
        .or_else(|| {
            let status = value.get("status").and_then(Value::as_str)?;
            match status.trim().to_ascii_lowercase().as_str() {
                "authenticated" => Some(true),
                "unauthenticated" | "not_authenticated" | "not authenticated" | "logged_out"
                | "logged out" | "signed_out" | "signed out" => Some(false),
                _ => None,
            }
        })
        .ok_or(CursorStatusError::MissingVerdict)
}

async fn account_details(bin: &Path) -> Option<Value> {
    cursor_command_json(bin, &["about", "--format", "json"])
        .await
        .ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorStatusError {
    Timeout,
    Process,
    UnsuccessfulExit,
    InvalidJson,
    MissingVerdict,
}

impl CursorStatusError {
    pub const ALL: [Self; 5] = [
        Self::Timeout,
        Self::Process,
        Self::UnsuccessfulExit,
        Self::InvalidJson,
        Self::MissingVerdict,
    ];

    pub fn excerpt(self) -> &'static str {
        match self {
            Self::Timeout => "Cursor status probe timed out",
            Self::Process => "Cursor status process could not run",
            Self::UnsuccessfulExit => "Cursor status exited without a usable response",
            Self::InvalidJson => "Cursor status did not return JSON",
            Self::MissingVerdict => "Cursor status response had no login verdict",
        }
    }
}

async fn cursor_command_json(bin: &Path, args: &[&str]) -> Result<Value, CursorStatusError> {
    let mut cmd = cursor_command(bin);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    prepare_env(&mut cmd);
    cmd.env("NO_COLOR", "1");
    let out = crate::detect::detect_spawn_output_timed(cmd, AUTH_STATUS_TIMEOUT)
        .await
        .ok_or(CursorStatusError::Timeout)?
        .map_err(|_| CursorStatusError::Process)?;
    serde_json::from_slice(&out.stdout).map_err(|_| {
        if out.status.success() {
            CursorStatusError::InvalidJson
        } else {
            CursorStatusError::UnsuccessfulExit
        }
    })
}

pub(super) async fn cursor_spec_probes(
    bin: PathBuf,
) -> (
    Result<bool, CursorStatusError>,
    Option<(Vec<ModelInfo>, Option<String>)>,
    Option<Value>,
) {
    let status_probe = || crate::detect::timed_probe("cursor", "status", cursor_status(&bin));
    if api_key("CURSOR_API_KEY").is_some() {
        let (status, models, details) = tokio::join!(
            status_probe(),
            crate::detect::timed_probe("cursor", "models", cursor_model_list(bin.clone())),
            crate::detect::timed_probe("cursor", "about", account_details(&bin)),
        );
        return (status, models, details);
    }
    let status = status_probe().await;
    let (models, details) = if status == Ok(true) {
        tokio::join!(
            crate::detect::timed_probe("cursor", "models", cursor_model_list(bin.clone())),
            crate::detect::timed_probe("cursor", "about", account_details(&bin)),
        )
    } else {
        (None, None)
    };
    (status, models, details)
}

async fn cursor_model_list(bin: PathBuf) -> Option<(Vec<ModelInfo>, Option<String>)> {
    let mut cmd = cursor_command(&bin);
    cmd.args(["models"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    prepare_env(&mut cmd);
    cmd.env("NO_COLOR", "1");
    let out = crate::detect::detect_spawn_output_timed(cmd, MODELS_TIMEOUT)
        .await?
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let parsed = parse_cursor_model_list(&text);
    let default = text.lines().find_map(|line| {
        let (id, label) = line.trim().split_once(" - ")?;
        (label.ends_with(" (current, default)")
            || label.ends_with(" (current)")
            || label.ends_with(" (default)"))
        .then(|| id.to_string())
    });
    (!parsed.is_empty()).then_some((parsed, default))
}

fn parse_cursor_model_list(text: &str) -> Vec<ModelInfo> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            let (id, label) = line.split_once(" - ").unwrap_or((line, ""));
            if id.is_empty()
                || id == REASONING_DEFAULT_ID
                || !id.chars().all(|c| {
                    c.is_ascii_alphanumeric()
                        || matches!(c, '-' | '_' | '.' | '[' | ']' | '=' | ',')
                })
            {
                return None;
            }
            let label = [" (current, default)", " (current)", " (default)"]
                .iter()
                .find_map(|suffix| label.strip_suffix(suffix))
                .unwrap_or(label);
            Some(ModelInfo::new(id).with_label((!label.is_empty()).then_some(label), None))
        })
        .collect()
}
