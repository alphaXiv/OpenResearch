use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use super::spec::{agy_candidates, find_agy};
use crate::contract::{HarnessAuthState, HarnessInfo, ModelInfo};
use crate::options::REASONING_DEFAULT_ID;
use crate::shared::prepare_env;
use system::error::{anyhow, Result};

const AGY_REINSTALL: &str =
    "Reinstall Antigravity CLI via curl -fsSL https://antigravity.google/cli/install.sh | bash";

const MODELS_TIMEOUT: Duration = Duration::from_secs(15);

pub(super) fn is_signed_out_message(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    let transient = [
        "timed out",
        "timeout",
        "connection ",
        "unreachable",
        "network",
        "dns",
        "temporary",
        "service unavailable",
        "could not sign in",
        "failed to sign in",
        "unable to sign in",
    ]
    .iter()
    .any(|needle| lower.contains(needle));
    !transient
        && [
            "not signed in",
            "not logged in",
            "please sign in",
            "sign in first",
            "sign in by",
            "must sign in",
            "need to sign in",
            "login required",
            "authentication required",
            "unauthenticated",
        ]
        .iter()
        .any(|needle| lower.contains(needle))
}

pub(super) async fn agy_model_list(bin: &Path) -> Result<Vec<ModelInfo>> {
    let mut cmd = system::process::tokio_command(bin);
    cmd.arg("models")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    prepare_env(&mut cmd);
    cmd.env("NO_COLOR", "1");
    let out = crate::shared::detect::detect_spawn_output_timed(cmd, MODELS_TIMEOUT)
        .await
        .ok_or_else(|| {
            anyhow!("Antigravity model discovery timed out. Re-check when connected.")
        })??;
    if !out.status.success() {
        let error = String::from_utf8_lossy(&out.stderr);
        return Err(anyhow!(
            "Antigravity model discovery failed: {}",
            error.trim()
        ));
    }
    let models = parse_agy_model_list(&String::from_utf8_lossy(&out.stdout));
    if models.is_empty() {
        return Err(anyhow!(
            "Antigravity returned no available models. Re-check your account."
        ));
    }
    Ok(models)
}

fn parse_agy_model_list(text: &str) -> Vec<ModelInfo> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.starts_with("Fetching")
                || line.starts_with("Available")
                || line.starts_with("Listing")
            {
                return None;
            }
            let (id, label) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
            let label = label.trim();
            if id.is_empty()
                || id == REASONING_DEFAULT_ID
                || !id.chars().all(|c| {
                    c.is_ascii_alphanumeric()
                        || matches!(c, '-' | '_' | '.' | '[' | ']' | '=' | ',')
                })
            {
                return None;
            }
            Some(ModelInfo::new(id).with_label((!label.is_empty()).then_some(label), None))
        })
        .collect()
}

pub(super) async fn detect_at(mut info: HarnessInfo, snapshot: bool) -> Option<HarnessInfo> {
    crate::shared::detect::record_selected(
        &mut info,
        snapshot,
        &crate::antigravity::spec::COPY,
        find_agy,
        async {
            crate::shared::detect::select_working(
                &crate::antigravity::spec::COPY,
                agy_candidates(),
                None,
            )
            .await
        },
    )
    .await;
    if snapshot && info.installed {
        return Some(info);
    }
    if info.installed && !info.install_broken {
        if let Some(bin) = info.bin_path.as_deref().map(Path::new) {
            match crate::shared::detect::timed_probe("antigravity", "models", agy_model_list(bin))
                .await
            {
                Ok(models) => {
                    info.authenticated = true;
                    info.auth_state = HarnessAuthState::Ready;
                    info.auth_method = Some("oauth");
                    info.configured_model = system::config::home_dir()
                        .and_then(|home| {
                            crate::shared::detect::read_json(
                                home.join(".gemini/antigravity-cli/settings.json"),
                            )
                        })
                        .and_then(|settings| settings["model"].as_str().map(str::to_owned));
                    info = info.with_models(models);
                }
                Err(error) => {
                    let message = error.to_string();
                    info.auth_state = if is_signed_out_message(&message) {
                        HarnessAuthState::NeedsLogin
                    } else {
                        HarnessAuthState::Unknown
                    };
                    info.models_failed = true;
                    info.agent_note = Some(message);
                }
            }
        }
    }
    info.agent_ready = info.ready();
    if info.agent_ready {
        info.supports_steering = true;
        return Some(info);
    } else if info.install_broken {
        info.agent_note = Some(info.broken_note(AGY_REINSTALL));
    } else if info.installed && info.agent_note.is_none() {
        info.agent_note = Some(
            "Sign in by running `agy` in your terminal, then re-check this agent.".to_string(),
        );
    } else if !info.installed {
        info.agent_note = Some(
            "Install Antigravity CLI with `curl -fsSL https://antigravity.google/cli/install.sh | bash`, then sign in with `agy`."
                .to_string(),
        );
    }
    Some(info)
}
