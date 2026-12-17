use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::Value;

use super::process::cursor_command;
use crate::process::native::{
    bundled_launch, cursor_candidates, cursor_configured_model, find_cursor,
};
use agents_contract::options::REASONING_DEFAULT_ID;
use agents_contract::{HarnessAuthState, HarnessInfo, ModelInfo};
use agents_shared::detect::{api_key, nonempty_str, read_json};
use agents_shared::native_store::NativeStore;
use agents_shared::prepare_env;
use system::error::Result;

const CURSOR_REINSTALL: &str = "Reinstall it from cursor.com/install";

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

async fn cursor_command_json(bin: &Path, args: &[&str]) -> Result<Value, CursorStatusError> {
    let mut cmd = cursor_command(bin);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    prepare_env(&mut cmd);
    cmd.env("NO_COLOR", "1");
    let out = agents_shared::detect::detect_spawn_output_timed(cmd, AUTH_STATUS_TIMEOUT)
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
    let status_probe =
        || agents_shared::detect::timed_probe("cursor", "status", cursor_status(&bin));
    if api_key("CURSOR_API_KEY").is_some() {
        let (status, models, details) = tokio::join!(
            status_probe(),
            agents_shared::detect::timed_probe("cursor", "models", cursor_model_list(bin.clone())),
            agents_shared::detect::timed_probe("cursor", "about", account_details(&bin)),
        );
        return (status, models, details);
    }
    let status = status_probe().await;
    let (models, details) = if status == Ok(true) {
        tokio::join!(
            agents_shared::detect::timed_probe("cursor", "models", cursor_model_list(bin.clone())),
            agents_shared::detect::timed_probe("cursor", "about", account_details(&bin)),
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
    let out = agents_shared::detect::detect_spawn_output_timed(cmd, MODELS_TIMEOUT)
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

pub(super) async fn detect_at(mut info: HarnessInfo, snapshot: bool) -> Option<HarnessInfo> {
    let mut spec = None;
    if snapshot {
        agents_shared::detect::record_selected(
            &mut info,
            true,
            &crate::process::native::COPY,
            find_cursor,
            async {
                agents_shared::detect::select_working(
                    &crate::process::native::COPY,
                    cursor_candidates(),
                    None,
                )
                .await
            },
        )
        .await;
    } else {
        let mut candidates: Option<Vec<PathBuf>> = None;
        let shim_pick = if agents_shared::accounts::installs::installed(
            &crate::process::native::COPY,
        )
        .is_some()
        {
            None
        } else {
            agents_shared::detect::remembered_bin("cursor")
                .and_then(|b| bundled_launch(&b).map(|l| (b, l)))
                .or_else(|| {
                    let discovered = cursor_candidates();
                    let pick = agents_shared::detect::selected_bin(
                        "cursor",
                        Some(&crate::process::native::COPY),
                        discovered.clone(),
                    )
                    .and_then(|b| bundled_launch(&b).map(|l| (b, l)))
                    .or_else(|| {
                        discovered
                            .iter()
                            .find_map(|c| bundled_launch(c).map(|l| (c.clone(), l)))
                    });
                    candidates = Some(discovered);
                    pick
                })
        };
        let (selected, probes) = match shim_pick {
            Some((bin, launch)) => {
                agents_shared::detect::remember_selected("cursor", &bin);
                let probes = cursor_spec_probes(bin.clone()).await;
                (
                    Some((
                        bin,
                        agents_shared::detect::BinProbe::Answered(launch.version),
                    )),
                    Some(probes),
                )
            }
            None => {
                agents_shared::detect::select_and_speculate(
                    &crate::process::native::COPY,
                    candidates.unwrap_or_else(cursor_candidates),
                    None,
                    cursor_spec_probes,
                )
                .await
            }
        };
        if let Some((bin, probe)) = selected {
            agents_shared::detect::record_bin(
                &mut info,
                &crate::process::native::COPY,
                &bin,
                probe,
            );
        }
        spec = probes;
    }
    let (status, models, details) = match spec {
        Some((status, models, details)) => (Some(status), models, details),
        None => (None, None, None),
    };
    if info.installed && !info.install_broken {
        apply_auth(&mut info, status.and_then(Result::ok));
        if info.auth_state == HarnessAuthState::Unknown {
            info.auth_unknown_cause = status.and_then(Result::err).map(CursorStatusError::excerpt);
        }
    }

    info.agent_ready = info.ready();
    if info.agent_ready {
        if let Some(details) = details {
            info.account = nonempty_str(&details, "userEmail").or(info.account);
            info.plan = nonempty_str(&details, "subscriptionTier").or(info.plan);
        }
        if models.is_none() && !snapshot {
            info.models_failed = true;
            info.agent_note = Some(
                "Could not load Cursor models. Re-check this agent or update Cursor.".to_string(),
            );
        }
        let (models, default) = models.unwrap_or_default();
        info.configured_model = read_json(
            crate::process::native::cursor_home(NativeStore::Legacy).join("cli-config.json"),
        )
        .as_ref()
        .and_then(cursor_configured_model)
        .or(default);
        info = info.with_models(models);
        info.catalog_empty = !snapshot && !info.models_failed && info.models.is_empty();
    } else if info.install_broken {
        info.agent_note = Some(info.broken_note(CURSOR_REINSTALL));
    } else if info.installed {
        info.agent_note = Some(if info.auth_state == HarnessAuthState::Unknown {
            "Could not check Cursor sign-in status. Re-check when connected.".to_string()
        } else {
            "Sign in with `agent login`, then re-check this agent.".to_string()
        });
    } else {
        info.agent_note = Some(
            "Install Cursor CLI with `curl https://cursor.com/install -fsS | bash`, then sign in with `agent login`."
                .to_string(),
        );
    }
    Some(info)
}

pub(super) fn apply_auth(info: &mut HarnessInfo, logged_in: Option<bool>) {
    let api = api_key("CURSOR_API_KEY");
    if api.is_some() {
        info.authenticated = true;
        info.auth_state = HarnessAuthState::Ready;
        info.auth_method = Some("apiKey");
    } else if logged_in == Some(true) {
        info.authenticated = true;
        info.auth_state = HarnessAuthState::Ready;
        info.auth_method = Some("oauth");
    } else if logged_in == Some(false) && info.installed && !info.install_broken {
        info.auth_state = HarnessAuthState::NeedsLogin;
    }

    let cfg =
        read_json(crate::process::native::cursor_home(NativeStore::Legacy).join("cli-config.json"));
    info.account = cfg
        .as_ref()
        .and_then(|cfg| cfg.get("authInfo"))
        .and_then(|auth| nonempty_str(auth, "email"));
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
