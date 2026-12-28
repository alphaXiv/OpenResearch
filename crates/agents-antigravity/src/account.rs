use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use crate::process::{agy_candidates, find_agy, SPEC};
use agents_contract::options::REASONING_DEFAULT_ID;
use agents_contract::usage::{PlanWindow, Read, Snapshot};
use agents_contract::{HarnessAuthState, HarnessInfo, ModelInfo};
use agents_shared::accounts::usage::Unanswered;
use agents_shared::prepare_env;
use serde::Deserialize;
use serde_json::Value;
use system::error::{anyhow, Result};

const AGY_REINSTALL: &str =
    "Reinstall Antigravity CLI via curl -fsSL https://antigravity.google/cli/install.sh | bash";

const MODELS_TIMEOUT: Duration = Duration::from_secs(15);
const USAGE_TIMEOUT: Duration = Duration::from_secs(15);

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
    let out = agents_shared::detect::detect_spawn_output_timed(cmd, MODELS_TIMEOUT)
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

fn configured_model(models: &[ModelInfo]) -> Option<String> {
    let home = system::paths::home_dir()?;
    let settings =
        agents_shared::detect::read_json(home.join(".gemini/antigravity-cli/settings.json"))?;
    let configured = settings["model"].as_str()?;

    if let Some(id) = agents_shared::models::selection::listed_model_id(models, configured) {
        return Some(id);
    }

    let id = configured
        .to_ascii_lowercase()
        .split([' ', '(', ')'])
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    models.iter().any(|model| model.id == id).then_some(id)
}

pub(super) async fn read_plan(bin: &Path) -> Read {
    let mut cmd = system::process::tokio_command(bin);
    cmd.args(["usage", "--json"])
        .stdin(Stdio::null())
        .kill_on_drop(true);
    prepare_env(&mut cmd);
    cmd.env("NO_COLOR", "1");
    let out = match agents_shared::detect::detect_spawn_output_timed(cmd, USAGE_TIMEOUT).await {
        Some(Ok(out)) => out,
        Some(Err(error)) => return Read::Failed(Unanswered::Spawn(error).message(&SPEC.name, bin)),
        None => return Read::Failed(Unanswered::TimedOut.message(&SPEC.name, bin)),
    };
    if out.status.success() {
        return parse_plan(&out.stdout);
    }

    let stderr = String::from_utf8_lossy(&out.stderr);
    let error = stderr.trim().trim_start_matches("Error: ");
    if error.contains("unexpected argument \"usage\"") {
        Read::Unsupported
    } else if error.contains("Please sign in to view account usage") {
        Read::NoPlan
    } else if error.is_empty() {
        Read::Failed(Unanswered::Closed.message(&SPEC.name, bin))
    } else {
        Read::Failed(format!(
            "{} couldn't read this plan's limits: {error}",
            SPEC.name
        ))
    }
}

#[derive(Deserialize)]
struct QuotaGroup {
    name: String,
    #[serde(default)]
    buckets: Vec<QuotaBucket>,
}

#[derive(Deserialize)]
struct QuotaBucket {
    window: Option<String>,
    remaining_fraction: Option<f64>,
    reset_time: Option<String>,
    #[serde(default)]
    disabled: bool,
}

fn parse_plan(stdout: &[u8]) -> Read {
    let groups = serde_json::from_slice::<Value>(stdout)
        .and_then(|report| Vec::<QuotaGroup>::deserialize(&report["command"]["data"]["groups"]));
    let Ok(groups) = groups else {
        return Read::Failed(format!(
            "{} reported usage in a form OpenResearch can't read yet.",
            SPEC.name
        ));
    };

    let mut windows: Vec<PlanWindow> = Vec::new();
    for group in groups {
        let model = group
            .name
            .strip_suffix(" Models")
            .or_else(|| group.name.strip_suffix(" models"))
            .unwrap_or(&group.name);
        let first = windows.len();
        let buckets = group.buckets.into_iter().filter(|bucket| !bucket.disabled);
        windows.extend(buckets.filter_map(|bucket| {
            Some(PlanWindow {
                minutes: match bucket.window.as_deref() {
                    Some("5h") => Some(300),
                    Some("weekly") => Some(10080),
                    _ => None,
                },
                model: Some(model.to_string()),
                remaining_percent: ((bucket.remaining_fraction? * 10_000.0).round() / 100.0)
                    .clamp(0.0, 100.0),
                resets_at: bucket
                    .reset_time
                    .filter(|at| system::parse_iso_ms(at).is_some_and(|ms| ms > 0)),
            })
        }));
        windows[first..].sort_by_key(|window| window.minutes);
    }
    if windows.is_empty() {
        return Read::Failed(format!("{} reported no usage limits.", SPEC.name));
    }

    Read::Plan(Snapshot {
        windows,
        ..Snapshot::default()
    })
}

pub(super) async fn detect_at(mut info: HarnessInfo, snapshot: bool) -> Option<HarnessInfo> {
    agents_shared::detect::record_selected(
        &mut info,
        snapshot,
        &crate::process::COPY,
        find_agy,
        async {
            agents_shared::detect::select_working(&crate::process::COPY, agy_candidates(), None)
                .await
        },
    )
    .await;
    if snapshot && info.installed {
        return Some(info);
    }
    if info.installed && !info.install_broken {
        if let Some(bin) = info.bin_path.as_deref().map(Path::new) {
            match agents_shared::detect::timed_probe("antigravity", "models", agy_model_list(bin))
                .await
            {
                Ok(models) => {
                    info.authenticated = true;
                    info.auth_state = HarnessAuthState::Ready;
                    info.auth_method = Some("oauth");
                    info.configured_model = configured_model(&models);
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
