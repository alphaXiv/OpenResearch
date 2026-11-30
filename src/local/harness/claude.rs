//! Claude Code harness.
//!
//! Chat: one *resident* `claude --print --input-format stream-json` child per
//! chat session (`local::claude::ClaudeHost`), reused across turns — each turn
//! sends one user message and folds the child's stream-json output, from the
//! `--replay-user-messages` echo of that message (the turn's start boundary —
//! see `belongs_to_current_turn`) until a `result` event. The child persists
//! (stable `session_id`, stdin held open), collapsing the old spawn-per-turn
//! overhead; a config change (permission mode
//! / effort / bridge), interrupt, or crash respawns it with `--resume`. The
//! playbook rides `--append-system-prompt-file`; the permission mode is
//! `--permission-mode` from the session's setting (`auto`/`bypassPermissions` — see
//! `options`). AskUserQuestion / ExitPlanMode surface as interactive cards: the
//! turn ends on them and the user's answer resumes the session — except in plan
//! mode, where the `orx mcp` bridge holds both open mid-turn and the answer
//! continues the same turn.
//!
//! Detection: `claude auth status --json` is the readiness source of truth.
//! `~/.claude.json` contributes display metadata only after that live check;
//! `ANTHROPIC_API_KEY` / `ANTHROPIC_AUTH_TOKEN` remain credential fallbacks.

#![expect(
    clippy::let_underscore_must_use,
    clippy::map_err_ignore,
    reason = "ORX-871: existing discards not yet triaged; remove when this module is cleaned up"
)]

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

use super::detect::{
    bin_version, nonempty_str, parse_version, read_json, HarnessAuthState, HarnessInfo, ModelInfo,
};
use super::options::{
    HarnessOptions, OptionChoice, PermissionMode, PlanActivation, REASONING_DEFAULT_ID,
};
use super::{
    CompactCtx, CompactOutcome, Harness, OneShot, OneShotQuality, OneShotReply, OneShotUsage,
    ResumeAction, TurnFailure, TurnOutcome, TurnResult, Waited, ORX_MAX_ATTEMPTS,
};
use crate::error::{anyhow, Result};
use crate::local::chat::{
    find_part_mut, prepare_env, ContextUsage, DeliveryState, PromptAnswer, ResumeCtx, TurnCtx,
    WirePart, WirePrompt, WireQuestionOption, WireToolState,
};
use crate::local::claude::{starts_segment, SpawnConfig, SpawnSpec, TurnEvent};
use crate::local::native_store::{self, NativeStore};
use crate::local::opencode::ensure_playbook;
use crate::local::shell_env::installs;
use crate::local::usage::{
    remaining_percent, PlanExtraUsage, PlanWindow, Read, Snapshot, Unanswered,
};

/// Harness-wide effort choices when no model-specific catalog is available.
const CLAUDE_EFFORT_LEVELS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// `ultracode` — the session mode that selects `xhigh` effort plus standing
/// dynamic-workflow orchestration. NOT the same as `ultrathink` (a prompt
/// keyword) or Codex's `ultra`. The CLI models it as a *mode*, not an effort
/// level: `list_models` never includes it in `supportedEffortLevels`, even on
/// versions whose `--effort` accepts it — which is why support is detected by
/// [`probe_auth_and_ultracode`] rather than read from the catalog.
const CLAUDE_ULTRACODE: &str = "ultracode";

/// Includes Anthropic's multi-process refresh-token and sleep/wake fixes.
const MIN_CLAUDE_VERSION: (u64, u64, u64) = (2, 1, 211);

const AUTH_STATUS_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AuthProbe {
    pub state: HarnessAuthState,
    pub method: Option<&'static str>,
    pub provider: Option<String>,
    subscription_type: Option<String>,
    pub sequence: u64,
    pub failed_check: bool,
    reported_method_present: bool,
    /// Signed in with a token from the environment, which may bill a plan or the API.
    token: bool,
    /// The CLI answered with a saved login that an environment credential
    /// overrides — proven, not inferred from an `Unknown` a timeout also
    /// produces. No login or update command can repair it.
    pub credential_conflict: bool,
}

fn next_auth_sequence() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
}

pub(crate) fn auth_barrier_sequence() -> u64 {
    next_auth_sequence()
}

impl AuthProbe {
    fn unknown(sequence: u64) -> Self {
        Self {
            state: HarnessAuthState::Unknown,
            method: None,
            provider: None,
            subscription_type: None,
            sequence,
            failed_check: true,
            reported_method_present: false,
            token: false,
            credential_conflict: false,
        }
    }
}

pub(crate) fn login_eligible(probe: &AuthProbe) -> bool {
    login_eligible_state(
        probe.state,
        probe.method,
        probe.provider.as_deref(),
        probe.credential_conflict,
    )
}

pub(crate) fn login_eligible_state(
    state: HarnessAuthState,
    method: Option<&str>,
    provider: Option<&str>,
    conflict: bool,
) -> bool {
    state == HarnessAuthState::NeedsLogin
        && !conflict
        && method != Some("thirdParty")
        && (provider == Some("firstParty") || (provider.is_none() && method == Some("oauth")))
}

pub(crate) fn parse_auth_status(exit_code: Option<i32>, stdout: &[u8], sequence: u64) -> AuthProbe {
    let value = serde_json::from_slice::<Value>(stdout).ok();
    let logged_in = value
        .as_ref()
        .and_then(|value| value.get("loggedIn"))
        .and_then(Value::as_bool);
    let reported_method = value
        .as_ref()
        .and_then(|value| value.get("authMethod"))
        .and_then(Value::as_str);
    let method = reported_method.and_then(|method| match method.to_ascii_lowercase().as_str() {
        "oauth" | "claude.ai" => Some("oauth"),
        "api-key" | "api_key" | "apikey" | "api_key_helper" => Some("apiKey"),
        "third_party" | "third-party" => Some("thirdParty"),
        _ => None,
    });
    let state = match (exit_code, logged_in) {
        (Some(0), Some(true)) => HarnessAuthState::Ready,
        (Some(0 | 1), Some(false)) => HarnessAuthState::NeedsLogin,
        _ => HarnessAuthState::Unknown,
    };
    AuthProbe {
        state,
        method,
        provider: value
            .as_ref()
            .and_then(|value| value.get("apiProvider"))
            .and_then(Value::as_str)
            .filter(|provider| {
                !provider.is_empty()
                    && provider.len() <= 64
                    && provider
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
            })
            .map(str::to_string),
        subscription_type: value
            .as_ref()
            .and_then(|value| nonempty_str(value, "subscriptionType")),
        sequence,
        failed_check: state == HarnessAuthState::Unknown,
        reported_method_present: reported_method.is_some(),
        token: reported_method == Some("oauth_token"),
        credential_conflict: false,
    }
}

async fn probe_auth(bin: &Path, sequence: u64) -> AuthProbe {
    probe_auth_at(bin, sequence, None).await
}

async fn probe_auth_at(bin: &Path, sequence: u64, home: Option<&Path>) -> AuthProbe {
    let mut cmd = crate::process::tokio_command(bin);
    cmd.args(["auth", "status", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    prepare_env(&mut cmd);
    profile_env(&mut cmd, home);
    match super::detect::detect_spawn_output_timed(cmd, AUTH_STATUS_TIMEOUT).await {
        Some(Ok(out)) => parse_auth_status(out.status.code(), &out.stdout, sequence),
        // A timeout or a spawn failure: no evidence of anything, least of all a
        // credential conflict.
        _ => AuthProbe::unknown(sequence),
    }
}

/// The profile's sign-in and model catalog.
pub(crate) async fn profile_auth(bin: Option<&Path>, home: &Path, version: Option<&str>) -> Value {
    let (probe, ultracode) = match bin {
        Some(bin) => {
            let (probe, ultracode) =
                probe_auth_and_ultracode(bin, next_auth_sequence(), Some(home)).await;
            (gate_oauth_version(probe, version), ultracode)
        }
        None => (AuthProbe::unknown(0), false),
    };
    let catalog = match bin {
        Some(bin) if probe.state == HarnessAuthState::Ready => {
            claude_models_response(bin.to_path_buf(), Some(home.to_path_buf())).await
        }
        _ => None,
    };
    let account = read_json(home.join(".claude.json"))
        .and_then(|v| v.get("oauthAccount").cloned())
        .filter(|_| !probe.token);
    let credentials = read_json(home.join(".credentials.json")).filter(|_| !probe.token);
    let tier = credentials
        .as_ref()
        .and_then(|v| v.get("claudeAiOauth"))
        .and_then(|v| v.get("rateLimitTier"))
        .and_then(Value::as_str)
        .or_else(|| {
            account
                .as_ref()
                .and_then(|v| v.get("organizationRateLimitTier"))
                .and_then(Value::as_str)
        });
    let authenticated = probe.state == HarnessAuthState::Ready;
    let mut entry = json!({
        "authenticated": authenticated,
        "supportsSteering": authenticated,
        "authState": probe.state,
        "authMethod": probe.method,
        "authProvider": probe.provider,
        "loginEligible": true,
        "authCheckFailed": probe.failed_check,
        "account": account.as_ref().filter(|_| authenticated).and_then(|v| nonempty_str(v, "emailAddress")),
        "accountName": account.as_ref().filter(|_| authenticated).and_then(|v| nonempty_str(v, "displayName").or_else(|| nonempty_str(v, "fullName"))),
        "plan": authenticated.then(|| billing_label(probe.subscription_type.as_deref(), tier,
            account.as_ref().and_then(|v| v.get("billingType")).and_then(Value::as_str))).flatten(),
    });
    entry["defaultModel"] =
        json!(configured_model(home).or_else(|| catalog.as_ref().and_then(claude_default_model)));
    if let Some(catalog) = catalog {
        entry["models"] = json!(parse_claude_model_list(&catalog, ultracode));
    }
    entry
}

/// The environment-credential overlay both auth paths share. Headless Claude
/// gives ANTHROPIC_* credentials precedence over a saved subscription login.
/// If status still reports OAuth in that environment, it has only verified
/// leftover OAuth metadata, not the credential the worker will actually send.
fn apply_env_credential_override(mut probe: AuthProbe, home: Option<&Path>) -> AuthProbe {
    if probe.token {
        probe.method = token_method(home);
        return probe;
    }
    if has_api_credential()
        && probe.state == HarnessAuthState::Ready
        && probe.method == Some("oauth")
        && probe
            .provider
            .as_deref()
            .is_none_or(|provider| provider == "firstParty")
    {
        probe.credential_conflict = true;
        probe.state = HarnessAuthState::Unknown;
        probe.failed_check = false;
    }
    probe
}

/// Claude reports a `claude setup-token` and an ANTHROPIC_AUTH_TOKEN alike, so the variables
/// it reads, its user settings' `env` included, tell a plan from the API; neither found is unknown.
fn token_method(home: Option<&Path>) -> Option<&'static str> {
    let home = home.map_or_else(
        || native_store::claude_home(NativeStore::Legacy),
        Path::to_path_buf,
    );
    let settings = read_json(home.join("settings.json"));
    let set = |key: &str| {
        super::detect::api_key(key).is_some()
            || settings
                .as_ref()
                .and_then(|settings| settings["env"][key].as_str())
                .is_some_and(|value| !value.trim().is_empty())
    };
    if CLAUDE_CREDENTIAL_VARS.iter().any(|key| set(key)) {
        Some("apiKey")
    } else if set("CLAUDE_CODE_OAUTH_TOKEN") {
        Some("oauth")
    } else {
        None
    }
}

async fn effective_auth_probe(bin: &Path, sequence: u64) -> AuthProbe {
    apply_env_credential_override(probe_auth(bin, sequence).await, None)
}

fn has_oauth_credentials() -> bool {
    let path = native_store::claude_home(NativeStore::Legacy).join(".credentials.json");
    read_json(path).is_some_and(|creds| creds.get("claudeAiOauth").is_some())
}

fn gate_oauth_version(mut probe: AuthProbe, version: Option<&str>) -> AuthProbe {
    let direct_route = probe
        .provider
        .as_deref()
        .is_none_or(|provider| provider == "firstParty");
    if probe.state == HarnessAuthState::Ready
        && direct_route
        && (probe.method == Some("oauth")
            || (!probe.reported_method_present && probe.method.is_none()))
    {
        probe.state = match version.and_then(parse_version) {
            Some(version) if version >= MIN_CLAUDE_VERSION => HarnessAuthState::Ready,
            Some(_) => HarnessAuthState::Unsupported,
            None => HarnessAuthState::Unknown,
        };
        probe.failed_check = probe.state == HarnessAuthState::Unknown;
    }
    probe
}

/// Polled on a timer by the auth monitor, so it must not re-probe every
/// candidate: `find_claude` already returns the executable detection selected.
pub(crate) async fn current_auth_state() -> AuthProbe {
    let sequence = next_auth_sequence();
    match find_claude() {
        Some(bin) => {
            let version = bin_version(&bin).await;
            gate_oauth_version(
                effective_auth_probe(&bin, sequence).await,
                version.as_deref(),
            )
        }
        None => AuthProbe::unknown(sequence),
    }
}

pub(crate) fn auth_recovery_note(method: Option<&str>, provider: Option<&str>) -> &'static str {
    if external_provider(method, provider) {
        "Check the configured Claude Code provider and run `claude auth status`, then re-check this agent."
    } else if has_api_credential() {
        "Claude Code rejected the configured `ANTHROPIC_API_KEY` or `ANTHROPIC_AUTH_TOKEN`. Replace or unset it, then re-check this agent."
    } else if method == Some("oauth") || provider == Some("firstParty") {
        "Sign in with `claude auth login`, then re-check this agent."
    } else {
        "Check Claude Code authentication with `claude auth status`, then re-check this agent."
    }
}

pub(crate) fn external_provider(method: Option<&str>, provider: Option<&str>) -> bool {
    method == Some("thirdParty") || provider.is_some_and(|provider| provider != "firstParty")
}

/// One child answering both detection questions: `--effort ultracode`
/// exercises the argument parser while `auth status` answers readiness — on
/// Windows each spawn of the ~200MB binary costs seconds, so folding them
/// halves the probe count. A CLI too old for `ultracode` prints the warning
/// and exits before the subcommand runs; that case is detected by the
/// missing JSON and the auth probe is retried without the flag.
///
/// The parser is the only truthful surface for `ultracode` support. Every
/// enumeration the CLI offers lies about this value: `--help` lists five
/// tiers on versions that accept six; the warning's own "Valid values:"
/// list omits `ultracode` on versions that accept it; and `list_models`
/// never advertises it (see [`CLAUDE_ULTRACODE`]). Probing the parser
/// replaces a hard-coded version gate — the boundary (2.1.202 rejects /
/// 2.1.203 accepts, bisected across every published version in between) is
/// now discovered per install instead of pinned.
///
/// Any failure reports unsupported: a missing choice is a smaller harm than a
/// choice that silently runs at the default effort.
async fn probe_auth_and_ultracode(
    bin: &Path,
    sequence: u64,
    home: Option<&Path>,
) -> (AuthProbe, bool) {
    let mut cmd = crate::process::tokio_command(bin);
    cmd.args(["--effort", CLAUDE_ULTRACODE, "auth", "status", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    prepare_env(&mut cmd);
    profile_env(&mut cmd, home);
    let out = match super::detect::detect_spawn_output_timed(cmd, AUTH_STATUS_TIMEOUT).await {
        Some(Ok(out)) => out,
        _ => return (AuthProbe::unknown(sequence), false),
    };
    let warned = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
    .contains("Unknown --effort value");
    let ultracode = out.status.success() && !warned;
    let mut probe = parse_auth_status(out.status.code(), &out.stdout, sequence);
    if warned && probe.state == HarnessAuthState::Unknown {
        // The parser rejected `--effort` and never reached `auth status`.
        probe = probe_auth_at(bin, sequence, home).await;
    }
    (apply_env_credential_override(probe, home), ultracode)
}

/// Points a probe at a profile's home and its own Keychain entry.
fn profile_env(cmd: &mut Command, home: Option<&Path>) {
    if let Some(home) = home {
        cmd.env("CLAUDE_CONFIG_DIR", home)
            .env("CLAUDE_SECURESTORAGE_CONFIG_DIR", home);
    }
}

/// The `list_models` catalog, the same data Claude's `/model` menu renders.
/// This is the Claude analogue of codex's `model/list` and opencode's
/// `models --verbose`; a curated table here shipped effort tiers on Haiku,
/// which the catalog says supports none.
///
/// Any failure, a CLI too old for the subtype included, returns `None` and the
/// caller reports an unavailable catalog. The raw payload comes back unparsed:
/// the ultracode probe decides the parse, and detection runs both children
/// concurrently.
async fn claude_models_response(bin: PathBuf, home: Option<PathBuf>) -> Option<Value> {
    claude_control(bin, home, json!({ "subtype": "list_models" }))
        .await
        .ok()?
        .ok()
}

/// One control request on a throwaway `--print` stream-json child: spawn,
/// write the request, read until its `control_response` (skipping stream
/// noise), then close its input and let it exit, since it may be saving a
/// sign-in it refreshed. The inner `Err` is the response the CLI sent instead
/// of an answer.
async fn claude_control(
    bin: PathBuf,
    home: Option<PathBuf>,
    request: Value,
) -> std::result::Result<std::result::Result<Value, Value>, Unanswered> {
    // Detached: a caller that gives up must not drop, and so kill, a child saving a sign-in.
    let (answered, answer) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        // Acquire the spawn lane before the deadline — queue time must not spend
        // the child's execution budget.
        let permit = super::detect::detect_spawn_permit().await;
        if answered.is_closed() {
            return;
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        let mut cmd = crate::process::tokio_command(&bin);
        cmd.args([
            "--print",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
        ]);
        prepare_env(&mut cmd);
        profile_env(&mut cmd, home.as_deref());
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let spawned =
            tokio::time::timeout_at(deadline, super::detect::spawn_with_permit(cmd, permit)).await;
        let (mut child, permit) = match spawned {
            Ok(Ok(spawned)) => spawned,
            Ok(Err(error)) => {
                let _ = answered.send(Err(Unanswered::Spawn(error)));
                return;
            }
            Err(_) => {
                let _ = answered.send(Err(Unanswered::TimedOut));
                return;
            }
        };
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = answered.send(Err(Unanswered::Closed));
            return;
        };
        let mut lines = BufReader::new(stdout).lines();

        // The block owns `stdin`, so the child's input closes as soon as it answers.
        let reply = tokio::time::timeout_at(deadline, async {
            let mut stdin = stdin;
            use tokio::io::AsyncWriteExt;
            let req = serde_json::json!({
                "type": "control_request",
                "request_id": "orx_control",
                "request": request,
            });
            let mut line = req.to_string();
            line.push('\n');
            stdin
                .write_all(line.as_bytes())
                .await
                .map_err(|_| Unanswered::Closed)?;

            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(v) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                if v.get("type").and_then(Value::as_str) != Some("control_response") {
                    continue;
                }
                let Some(resp) = v.get("response") else {
                    continue;
                };
                if resp.get("request_id").and_then(Value::as_str) != Some("orx_control") {
                    continue;
                }
                return Ok(match resp.get("subtype").and_then(Value::as_str) {
                    Some("success") => Ok(resp.get("response").cloned().unwrap_or(Value::Null)),
                    _ => Err(resp.clone()),
                });
            }
            Err(Unanswered::Closed)
        })
        .await
        .unwrap_or(Err(Unanswered::TimedOut));
        let _ = answered.send(reply);
        crate::process::let_probe_exit(child, lines.into_inner()).await;
        // The lane stays taken until the child is gone.
        drop(permit);
    });
    answer.await.unwrap_or(Err(Unanswered::Closed))
}

/// The account's plan limits from `get_usage`, which Claude Code marks
/// experimental: a shape this can't read is a failed read, never a guess.
pub(crate) async fn read_plan(bin: PathBuf, home: Option<PathBuf>, subscription: bool) -> Read {
    let request = json!({ "subtype": "get_usage", "skip_behaviors": true });
    match claude_control(bin.clone(), home, request).await {
        Err(unanswered) => Read::Failed(unanswered.message("Claude Code", &bin)),
        Ok(Ok(usage)) => parse_plan(&usage, subscription),
        Ok(Err(error)) => {
            let message = error.get("error").and_then(Value::as_str).unwrap_or("");
            if error.get("error_code").and_then(Value::as_str) == Some("unsupported_request")
                || message.starts_with("Unsupported control request subtype")
            {
                Read::Unsupported
            } else if message.is_empty() {
                Read::Failed("Claude Code couldn't read this plan's limits.".into())
            } else {
                Read::Failed(format!(
                    "Claude Code couldn't read this plan's limits: {message}"
                ))
            }
        }
    }
}

/// `get_usage`'s answer, as far as the plan needs it.
#[derive(Deserialize)]
struct GetUsage {
    rate_limits_available: bool,
    subscription_type: Option<String>,
    rate_limits: Option<RateLimits>,
}

#[derive(Deserialize)]
struct RateLimits {
    five_hour: Option<UsageWindow>,
    seven_day: Option<UsageWindow>,
    seven_day_opus: Option<UsageWindow>,
    seven_day_sonnet: Option<UsageWindow>,
    model_scoped: Option<Vec<ModelWindow>>,
    extra_usage: Option<ExtraUsage>,
}

#[derive(Deserialize)]
struct UsageWindow {
    utilization: Option<f64>,
    resets_at: Option<String>,
}

impl UsageWindow {
    /// None without a utilization: the window is unknown, so it is left out rather than drawn
    /// full.
    fn left(self, minutes: u64, model: Option<&str>) -> Option<PlanWindow> {
        Some(PlanWindow {
            minutes: Some(minutes),
            model: model.map(str::to_string),
            remaining_percent: remaining_percent(self.utilization?),
            resets_at: self.resets_at,
        })
    }
}

#[derive(Deserialize)]
struct ModelWindow {
    display_name: String,
    #[serde(flatten)]
    window: UsageWindow,
}

/// Amounts in minor units: cents for the dollar.
#[derive(Deserialize)]
struct ExtraUsage {
    is_enabled: Option<bool>,
    monthly_limit: Option<f64>,
    used_credits: Option<f64>,
    currency: Option<String>,
}

fn parse_plan(usage: &Value, subscription: bool) -> Read {
    let Ok(usage) = GetUsage::deserialize(usage) else {
        return Read::Failed("Claude Code reported usage in a form orx can't read yet.".into());
    };
    if !usage.rate_limits_available {
        // A subscription whose limits can't be read, such as a `claude setup-token`'s, is still a plan.
        return if subscription {
            Read::Plan(Snapshot {
                plan: billing_label(usage.subscription_type.as_deref(), None, None),
                ..Snapshot::default()
            })
        } else {
            Read::NoPlan
        };
    }
    let Some(limits) = usage.rate_limits else {
        return Read::Failed("Claude Code couldn't reach claude.ai for this plan's limits.".into());
    };

    let mut windows: Vec<PlanWindow> = [
        (limits.five_hour, 300, None),
        (limits.seven_day, 10080, None),
        (limits.seven_day_opus, 10080, Some("Opus")),
        (limits.seven_day_sonnet, 10080, Some("Sonnet")),
    ]
    .into_iter()
    .filter_map(|(window, minutes, model)| window?.left(minutes, model))
    .collect();
    for row in limits.model_scoped.into_iter().flatten() {
        let label = row.display_name;
        windows.retain(|window| {
            window
                .model
                .as_deref()
                .is_none_or(|model| !model.eq_ignore_ascii_case(&label))
        });
        windows.extend(row.window.left(10080, Some(&label)));
    }
    if windows.is_empty() {
        return Read::Failed(
            "Claude Code said this plan has limits but reported none of them.".into(),
        );
    }

    let micros = |cents: f64| (cents * 10_000.0) as u64;
    let extra_usage = limits
        .extra_usage
        .filter(|extra| extra.is_enabled == Some(true));
    Read::Plan(Snapshot {
        plan: billing_label(usage.subscription_type.as_deref(), None, None),
        windows,
        credits: None,
        extra_usage: extra_usage.map(|extra| PlanExtraUsage {
            used_micros: extra.used_credits.map_or(0, micros),
            limit_micros: extra.monthly_limit.map(micros),
            currency: extra
                .currency
                .map_or("USD".into(), |currency| currency.to_ascii_uppercase()),
        }),
        resets: None,
    })
}

#[cfg(test)]
mod plan_tests {
    use super::*;

    fn window(minutes: u64, model: Option<&str>, remaining: f64, resets: &str) -> PlanWindow {
        PlanWindow {
            minutes: Some(minutes),
            model: model.map(str::to_string),
            remaining_percent: remaining,
            resets_at: Some(resets.into()),
        }
    }

    /// `get_usage` for a Max subscription, in the shape Claude Code 2.1.323's
    /// own schema declares.
    #[test]
    fn a_subscription_reads_as_what_is_left_of_each_window() {
        let usage = json!({
            "session": {"total_cost_usd": 0, "model_usage": {}},
            "subscription_type": "max",
            "rate_limits_available": true,
            "rate_limits": {
                "five_hour": {"utilization": 38.4, "resets_at": "2026-11-13T23:00:00.000Z"},
                "seven_day": {"utilization": 104, "resets_at": "2026-11-17T08:00:00.000Z"},
                "seven_day_oauth_apps": null,
                "seven_day_opus": {"utilization": 12, "resets_at": "2026-11-17T08:00:00.000Z"},
                "seven_day_sonnet": null,
                "model_scoped": [
                    {"display_name": "Fable", "utilization": 84, "resets_at": "2026-11-17T08:00:00.000Z"},
                    {"display_name": "opus", "utilization": 20, "resets_at": "2026-11-17T08:00:00.000Z"},
                    {"display_name": "Haiku", "utilization": null, "resets_at": null}
                ],
                "extra_usage": {"is_enabled": true, "monthly_limit": 5000, "used_credits": 1234,
                    "utilization": 25, "currency": "usd"},
                "a_window_from_a_later_release": {"utilization": "?"}
            },
            "behaviors": null
        });
        let Read::Plan(snapshot) = parse_plan(&usage, true) else {
            panic!("{:?}", parse_plan(&usage, true));
        };
        let week = "2026-11-17T08:00:00.000Z";
        assert_eq!(
            snapshot.windows,
            [
                window(300, None, 61.6, "2026-11-13T23:00:00.000Z"),
                window(10080, None, 0.0, week),
                window(10080, Some("Fable"), 16.0, week),
                window(10080, Some("opus"), 80.0, week),
            ]
        );
        assert_eq!(snapshot.plan.as_deref(), Some("Max"));
        assert_eq!(
            snapshot.extra_usage,
            Some(PlanExtraUsage {
                used_micros: 12_340_000,
                limit_micros: Some(50_000_000),
                currency: "USD".into()
            })
        );

        let mut off = usage.clone();
        off["rate_limits"]["extra_usage"]["is_enabled"] = json!(false);
        let Read::Plan(snapshot) = parse_plan(&off, true) else {
            panic!()
        };
        assert_eq!(snapshot.extra_usage, None);
    }

    /// Live from Claude Code 2.1.323 signed in with an API key.
    #[test]
    fn an_api_key_has_no_plan() {
        let usage = json!({"session": {"total_cost_usd": 0, "total_api_duration_ms": 0,
            "total_duration_ms": 312, "total_lines_added": 0, "total_lines_removed": 0,
            "model_usage": {}}, "subscription_type": null, "rate_limits_available": false,
            "rate_limits": null, "behaviors": null});
        assert_eq!(parse_plan(&usage, false), Read::NoPlan);
    }

    /// A `claude setup-token` answers as an API key does, but it bills a plan.
    #[test]
    fn a_setup_token_is_a_plan_without_limits() {
        let usage = json!({"subscription_type": "max", "rate_limits_available": false,
            "rate_limits": null});
        let Read::Plan(snapshot) = parse_plan(&usage, true) else {
            panic!("{:?}", parse_plan(&usage, true));
        };
        assert_eq!(snapshot.plan.as_deref(), Some("Max"));
        assert!(snapshot.windows.is_empty());
        assert_eq!(parse_plan(&usage, false), Read::NoPlan);
    }

    #[test]
    fn a_shape_it_cannot_read_fails_rather_than_guessing() {
        for usage in [
            json!({}),
            json!({"rate_limits_available": "yes"}),
            json!({"rate_limits_available": true, "rate_limits": []}),
            json!({"rate_limits_available": true, "rate_limits": {"five_hour": {"utilization": "38%"}}}),
            json!({"rate_limits_available": true, "rate_limits": {"seven_day": 12}}),
            json!({"rate_limits_available": true, "rate_limits": {"model_scoped": [{"utilization": 3}]}}),
            json!({"rate_limits_available": true, "rate_limits": {"five_hour": {"utilization": 1, "resets_at": 5}}}),
        ] {
            assert!(
                matches!(parse_plan(&usage, true), Read::Failed(_)),
                "{usage}"
            );
        }
        // Rate limits apply, but claude.ai didn't answer this time.
        let unreachable = json!({"rate_limits_available": true, "rate_limits": null});
        assert!(matches!(parse_plan(&unreachable, true), Read::Failed(_)));
        // A plan with limits is never shown with none.
        for limits in [
            json!({}),
            json!({"five_hour": null, "seven_day": {"utilization": null, "resets_at": null}}),
        ] {
            let usage = json!({"rate_limits_available": true, "rate_limits": limits});
            assert!(
                matches!(parse_plan(&usage, true), Read::Failed(_)),
                "{usage}"
            );
        }
    }

    #[test]
    fn the_compact_point_is_reported_only_while_auto_compact_is_on_and_cleared_when_off() {
        // Live from 2.1.323 on a 1M-token model.
        let on = json!({"autoCompactThreshold": 967000, "isAutoCompactEnabled": true,
            "maxTokens": 1000000, "totalTokens": 27631});
        assert_eq!(compact_at(&on), Some(Some(967000)));
        let off = json!({"autoCompactThreshold": 967000, "isAutoCompactEnabled": false});
        assert_eq!(compact_at(&off), Some(None));
        assert_eq!(
            compact_at(&json!({"isAutoCompactEnabled": true})),
            Some(None)
        );
        assert_eq!(compact_at(&json!({"maxTokens": 1000000})), None);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_claude_too_old_for_get_usage_is_unsupported() {
        let dir = crate::local::git::TemporaryDirectory::new("orx-claude-usage").unwrap();
        let fake = |name: &str, answer: &str| {
            let path = dir.path().join(name);
            let script = format!(
                "#!/bin/sh\nread request\necho '{{\"type\":\"system\",\"subtype\":\"init\"}}'\necho '{answer}'\n"
            );
            orx_test_support::write_executable(&path, script, 0o755).unwrap();
            path
        };
        let old = fake(
            "old",
            r#"{"type":"control_response","response":{"subtype":"error","request_id":"orx_control","error":"Unsupported control request subtype: get_usage"}}"#,
        );
        assert_eq!(read_plan(old, None, true).await, Read::Unsupported);

        let refused = fake(
            "refused",
            r#"{"type":"control_response","response":{"subtype":"error","request_id":"orx_control","error":"get_usage is not supported in this context"}}"#,
        );
        assert!(
            matches!(read_plan(refused, None, true).await, Read::Failed(message) if message.contains("not supported in this context"))
        );

        let api_key = fake(
            "api-key",
            r#"{"type":"control_response","response":{"subtype":"success","request_id":"orx_control","response":{"rate_limits_available":false,"rate_limits":null}}}"#,
        );
        assert_eq!(read_plan(api_key, None, false).await, Read::NoPlan);
    }

    /// A named pipe the test and a fake agent hand signals through, so neither waits on the clock.
    #[cfg(unix)]
    fn fifo(dir: &std::path::Path, name: &str) -> PathBuf {
        let path = dir.join(name);
        let status = crate::process::command("mkfifo")
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success());
        path
    }

    /// What the fake agent writes into `fifo`; a writer that never comes fails the test.
    #[cfg(unix)]
    async fn read_fifo(fifo: &std::path::Path) -> String {
        let fifo = fifo.to_path_buf();
        tokio::time::timeout(
            Duration::from_secs(60),
            tokio::task::spawn_blocking(move || std::fs::read_to_string(fifo).unwrap()),
        )
        .await
        .expect("the fake agent never wrote")
        .unwrap()
    }

    #[cfg(unix)]
    async fn write_fifo(fifo: &std::path::Path) {
        let fifo = fifo.to_path_buf();
        tokio::task::spawn_blocking(move || std::fs::write(fifo, "go\n").unwrap())
            .await
            .unwrap();
    }

    const NO_PLAN: &str = r#"{"type":"control_response","response":{"subtype":"success","request_id":"orx_control","response":{"rate_limits_available":false,"rate_limits":null}}}"#;

    #[cfg(unix)]
    #[tokio::test]
    async fn a_plan_read_lets_claude_finish_saving_its_sign_in() {
        let dir = crate::local::git::TemporaryDirectory::new("orx-claude-probe").unwrap();
        let saved = fifo(dir.path(), "credentials");
        let fake = dir.path().join("claude");
        // Answers, then saves only once its input closes, as Claude Code finishes a refresh.
        let script = format!(
            "#!/bin/sh\nread request\necho '{NO_PLAN}'\ncat >/dev/null\necho refreshed > '{}'\n",
            saved.display()
        );
        orx_test_support::write_executable(&fake, script, 0o755).unwrap();

        assert_eq!(read_plan(fake, None, false).await, Read::NoPlan);

        // The answer comes back first; the child goes on to exit on its own.
        assert_eq!(read_fifo(&saved).await, "refreshed\n");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_plan_read_given_up_on_still_lets_claude_finish_saving() {
        let dir = crate::local::git::TemporaryDirectory::new("orx-claude-cancel").unwrap();
        let started = fifo(dir.path(), "started");
        let go = fifo(dir.path(), "go");
        let saved = fifo(dir.path(), "credentials");
        let fake = dir.path().join("claude");
        // Answers only after the caller has stopped waiting, then saves once its input closes.
        let script = format!(
            "#!/bin/sh\nread request\necho started > '{}'\nread go < '{}'\necho '{NO_PLAN}'\ncat >/dev/null\necho refreshed > '{}'\n",
            started.display(),
            go.display(),
            saved.display()
        );
        orx_test_support::write_executable(&fake, script, 0o755).unwrap();

        let read = tokio::spawn(read_plan(fake, None, true));
        assert_eq!(read_fifo(&started).await, "started\n");
        read.abort();
        write_fifo(&go).await;

        assert_eq!(read_fifo(&saved).await, "refreshed\n");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_claude_that_is_gone_or_silent_says_which() {
        let dir = crate::local::git::TemporaryDirectory::new("orx-claude-silent").unwrap();
        let missing = dir.path().join("claude");
        let Read::Failed(message) = read_plan(missing.clone(), None, true).await else {
            panic!("a missing binary is a failed read");
        };
        assert!(
            message.contains(&missing.display().to_string()),
            "{message}"
        );
        assert!(!message.contains("15 seconds"), "{message}");

        let exits = dir.path().join("exits");
        orx_test_support::write_executable(&exits, "#!/bin/sh\nread request\n", 0o755).unwrap();
        let Read::Failed(message) = read_plan(exits, None, true).await else {
            panic!("an agent that exits is a failed read");
        };
        assert!(message.contains("exited"), "{message}");
    }
}

pub(crate) async fn external_model_catalog(
    bin: PathBuf,
    ultracode: bool,
) -> (Vec<ModelInfo>, Option<String>) {
    super::detect::timed_probe("claude-code", "models", claude_models_response(bin, None))
        .await
        .map(|response| {
            (
                parse_claude_model_list(&response, ultracode),
                configured_model(&crate::local::native_store::claude_home(
                    crate::local::native_store::NativeStore::Legacy,
                ))
                .or_else(|| claude_default_model(&response)),
            )
        })
        .unwrap_or_default()
}

/// The Full pass's probes on one binary. Auth and the ultracode parser check
/// share a single child (`probe_auth_and_ultracode`). The `list_models`
/// catalog child is only useful to a signed-in CLI, so it launches
/// speculatively only where file/env evidence says a login exists — a
/// signed-out install would just abort it after burning seconds of CPU the
/// other harnesses' probes need. When the live auth verdict surprises the
/// evidence (e.g. a login in an OS credential store), the catalog child is
/// launched late instead.
async fn claude_spec_probes(bin: PathBuf, sequence: u64) -> (AuthProbe, bool, Option<Value>) {
    let login_evidence = has_oauth_credentials() || has_api_credential();
    let models = login_evidence.then(|| {
        super::detect::spawn_timed_probe(
            "claude-code",
            "models",
            claude_models_response(bin.clone(), None),
        )
    });
    let (auth, ultracode) = super::detect::timed_probe(
        "claude-code",
        "auth+ultracode",
        probe_auth_and_ultracode(&bin, sequence, None),
    )
    .await;
    // External provider enumeration is deferred so auth can settle first.
    let external = external_provider(auth.method, auth.provider.as_deref());
    let models = match models {
        Some(task) if auth.state == HarnessAuthState::Ready && !external => {
            task.await.ok().flatten()
        }
        Some(task) => {
            task.abort();
            // Await teardown so the aborted probe's timing row lands in the
            // fill's sink before the pass can drain it.
            let _ = task.await;
            None
        }
        None if auth.state == HarnessAuthState::Ready && !external => {
            super::detect::timed_probe("claude-code", "models", claude_models_response(bin, None))
                .await
        }
        None => None,
    };
    (auth, ultracode, models)
}

#[test]
fn catalog_default_is_resolved_and_plan_alias_is_excluded() {
    let catalog = json!({"models":[{"value":"default","resolvedModel":"claude-opus-5-5"},{"value":"opus","resolvedModel":"claude-opus-5-5"},{"value":"opusplan"},{"value":"custom"}]});
    assert_eq!(
        claude_default_model(&catalog).as_deref(),
        Some("claude-opus-5-5")
    );
    assert_eq!(
        parse_claude_model_list(&catalog, false)
            .iter()
            .map(|m| m.id.as_str())
            .collect::<Vec<_>>(),
        ["opus", "custom"]
    );
}

#[test]
fn configured_plan_alias_resolves_like_a_missing_model() {
    if !crate::config::in_test_child(&[]) {
        return;
    }
    let root = crate::local::git::TemporaryDirectory::new("orx-claude-model").unwrap();
    for (setting, expected) in [
        ("opusplan", "claude-opus-5-5"),
        ("custom-opus", "custom-opus"),
    ] {
        std::fs::write(
            root.path().join("settings.json"),
            json!({"model":setting}).to_string(),
        )
        .unwrap();
        let mut info = HarnessInfo::new("claude-code", "Claude Code");
        info.agent_ready = true;
        info.models = vec![
            ModelInfo::new("opusplan"),
            ModelInfo::new("claude-opus-5-5"),
        ];
        super::resolve_model(&mut info, configured_model(root.path()).as_deref());
        assert_eq!(info.default_model.as_deref(), Some(expected));
        assert!(!info.models.iter().any(|model| model.id == "opusplan"));
        let routes = crate::local::model_routes::models(&json!({"harnesses":[info]}), &[]);
        assert!(routes
            .iter()
            .flat_map(|model| &model.routes)
            .all(|route| route.model != "opusplan"));
    }
}

fn configured_model(home: &Path) -> Option<String> {
    crate::local::shell_env::var("ANTHROPIC_MODEL")
        .and_then(|model| model.into_string().ok())
        .or_else(|| {
            read_json(home.join("settings.json"))
                .and_then(|settings| settings["model"].as_str().map(str::to_owned))
        })
        .filter(|model| super::concrete_model(model))
}

pub(crate) fn claude_default_model(result: &Value) -> Option<String> {
    result["models"]
        .as_array()?
        .iter()
        .find(|m| m["value"] == "default")?["resolvedModel"]
        .as_str()
        .map(str::to_owned)
}

/// `list_models` response → per-model `ModelInfo`. Split from the transport
/// for testability.
///
/// * `value` is the id the CLI's own picker submits (aliases like `sonnet`,
///   `opus[1m]`), so it's what we store and pass back as `--model`.
/// * Model-less and hybrid planning aliases are excluded.
/// * A model without `supportedEffortLevels` (Haiku) gets an empty list, which
///   hides the reasoning picker — same absent-vs-empty contract as opencode.
/// * `ultracode` is appended where the CLI accepts it (see
///   [`probe_auth_and_ultracode`]) and the model reaches `xhigh`, since the
///   mode is documented as `xhigh` + dynamic workflows.
fn parse_claude_model_list(result: &Value, ultracode: bool) -> Vec<ModelInfo> {
    let Some(models) = result.get("models").and_then(Value::as_array) else {
        return Vec::new();
    };
    models
        .iter()
        .filter_map(|m| {
            let value = m.get("value").and_then(Value::as_str)?;
            if !crate::local::harness::concrete_model(value) {
                return None;
            }
            let mut efforts: Vec<&str> = m
                .get("supportedEffortLevels")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            if ultracode && efforts.contains(&"xhigh") {
                efforts.push(CLAUDE_ULTRACODE);
            }
            // The catalog's `displayName` is unversioned ("Opus"); the version
            // lives in the description's first `·` segment ("Opus 4.8 with 1M
            // context · Best for everyday, complex tasks"). Promote that
            // segment to the display name and keep the rest as the blurb, so
            // the picker leads with the resolved version.
            let (name, blurb) = match m.get("description").and_then(Value::as_str) {
                Some(desc) => match desc.split_once('·') {
                    Some((head, tail)) => (Some(head.trim()), Some(tail.trim())),
                    None => (m.get("displayName").and_then(Value::as_str), Some(desc)),
                },
                None => (m.get("displayName").and_then(Value::as_str), None),
            };
            let mut info = ModelInfo::new(value)
                .with_reasoning(&efforts)
                .with_label(name, blurb);
            info.resolved_model = m
                .get("resolvedModel")
                .and_then(Value::as_str)
                .map(str::to_string);
            info.context_window = m.get("contextWindow").and_then(Value::as_u64);
            // Claude reports no default *tier* because its unset default isn't
            // one: with adaptive thinking, the CLI scales effort per request.
            // Name the sentinel row for what actually runs — preselecting a
            // fixed tier here would pin behavior the user never asked for.
            if m.get("supportsAdaptiveThinking") == Some(&Value::Bool(true)) {
                if let Some(choices) = info.reasoning_levels.as_mut() {
                    if let Some(sentinel) = choices.first_mut() {
                        sentinel.label = "Adaptive".to_string();
                    }
                }
            }
            Some(info)
        })
        .collect()
}

pub struct ClaudeCode;

/// Override inherited launch metadata so children identify OpenResearch.
pub(crate) const CLAUDE_ENTRYPOINT: &str = "openresearch";

/// Either credential Claude Code accepts. `ANTHROPIC_AUTH_TOKEN` is the one a
/// custom `ANTHROPIC_BASE_URL` gateway uses, so detecting only the api key
/// reports those working setups as signed out.
pub(super) const CLAUDE_CREDENTIAL_VARS: [&str; 2] = ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"];

fn has_api_credential() -> bool {
    CLAUDE_CREDENTIAL_VARS
        .iter()
        .any(|key| super::detect::api_key(key).is_some())
}

/// Turn Claude's private billing enum into a stable user-facing label. Unknown
/// values are deliberately hidden: exposing a new server-side enum verbatim is
/// both confusing and makes the dashboard depend on an undocumented contract.
fn billing_label(
    subscription: Option<&str>,
    tier: Option<&str>,
    value: Option<&str>,
) -> Option<String> {
    match (subscription, tier, value) {
        // The enum keeps the tiers' old names; Claude sells them as Max and Ultra.
        (Some("max") | None, Some("default_claude_max_5x"), _) => Some("Max".into()),
        (Some("max") | None, Some("default_claude_max_20x"), _) => Some("Ultra".into()),
        (Some("max"), _, _) => Some("Max".into()),
        (Some("pro"), _, _) => Some("Pro".into()),
        (_, _, Some("stripe_subscription" | "stripe_subscription_contracted")) => {
            Some("Subscription".to_string())
        }
        _ => None,
    }
}

/// One headless request on a throwaway `claude -p` child, mirroring how
/// Claude Code titles its own conversations with a cheap background model.
/// Deliberately *not* the session's resident child — a request there would
/// pollute the real conversation history. `--no-session-persistence` keeps
/// the throwaway request unrecorded.
///
/// `--model haiku`/`sonnet` are CLI model aliases of the kind we already pass
/// through from the catalog; a CLI too old to know them exits non-zero, and
/// the error carries what it printed.
async fn claude_one_shot(bin: &Path, request: OneShot<'_>) -> Result<String> {
    let out = claude_one_shot_output(bin, request, &[]).await?;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

/// A one-shot's reply and usage from `-p --output-format json`: one result object.
async fn claude_one_shot_reply(bin: &Path, request: OneShot<'_>) -> Result<OneShotReply> {
    let out = claude_one_shot_output(bin, request, &["--output-format", "json"]).await?;
    claude_result_reply(&out)
}

fn claude_result_reply(out: &[u8]) -> Result<OneShotReply> {
    let result: Value = serde_json::from_slice(out).map_err(|error| {
        anyhow!(
            "Claude Code answered something other than its JSON result ({error}): {}",
            super::one_line(&String::from_utf8_lossy(out), 200)
        )
    })?;
    let text = result["result"].as_str().unwrap_or_default().to_owned();
    if result["error"] == "authentication_failed" {
        return Err(super::OneShotAuthError.into());
    }
    if result["is_error"] == true {
        return Err(super::one_shot_request_error(&super::one_line(&text, 300)));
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
    let mut cmd = crate::process::tokio_command(bin);
    cmd.args([
        "-p",
        request.prompt,
        "--model",
        model,
        "--max-turns",
        "1",
        "--no-session-persistence",
        // A one-shot needs no tools and no MCP: booting the user's servers
        // for a single request would cost far more than the request itself.
        // With no tools to call, `--max-turns 1` can't be spent on a tool use.
        // The empty list is the documented "disable all tools" form; an older
        // CLI that rejects it exits non-zero, so the caller keeps its fallback.
        "--strict-mcp-config",
        "--tools",
        "",
        // Only the home's own settings: a project's, found in any folder above the working
        // directory (a `.claude` in the user's home among them), would bring its memory along.
        "--setting-sources",
        "user",
        // Nor the user's hooks: a sound, a notification or a hook's output on every look.
        "--settings",
        r#"{"disableAllHooks":true}"#,
        // Replace the agent system prompt: the default hauls ~8.5k tokens of
        // Claude Code scaffolding into a request that ignores it (measured
        // 8.5k → 1.9k input for titles). Latency is unchanged — the ~3s is
        // node boot plus one API round trip — but every request gets cheaper.
        "--system-prompt",
        request.system,
    ])
    .args(extra)
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .kill_on_drop(true)
    // Hermetic: run outside any repo so the child doesn't ingest the server
    // cwd's CLAUDE.md / settings into a request that carries its own context.
    .current_dir(std::env::temp_dir());
    prepare_env(&mut cmd);
    cmd.env("CLAUDE_CODE_ENTRYPOINT", CLAUDE_ENTRYPOINT);
    let (home, name) = if let Some(profile) = request.profile {
        crate::local::agent_profiles::home(profile, "claude-code")?;
        let env = crate::local::agent_profiles::login_env(profile)?;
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
            native_store::claude_secure_storage_config_dir(),
        );
        (
            native_store::prepare_claude(NativeStore::Isolated)?,
            "claude",
        )
    };
    // A one-shot brings its own context: the user's memory, skills and plugins would add
    // thousands of tokens to every request.
    cmd.env(
        "CLAUDE_CONFIG_DIR",
        native_store::prepare_claude_one_shot(&home, name)?,
    );
    // Plain text only — an ANSI-colorizing CLI (or a synced FORCE_COLOR) would
    // otherwise write escape codes straight into the reply.
    cmd.env("NO_COLOR", "1");
    let deadline = tokio::time::Instant::now() + request.timeout;
    let out = crate::process::agent_output_by(cmd.spawn()?, deadline)
        .await
        .ok_or_else(|| anyhow!("timed out after {}s", request.timeout.as_secs()))??;
    if !out.status.success() {
        // A JSON result says why in its own words.
        let said = serde_json::from_slice::<Value>(&out.stdout).ok();
        if said
            .as_ref()
            .is_some_and(|said| said["error"] == "authentication_failed")
        {
            return Err(super::OneShotAuthError.into());
        }
        if let Some(why) = said
            .as_ref()
            .and_then(|said| said["result"].as_str())
            .filter(|why| !why.trim().is_empty())
        {
            return Err(super::one_shot_request_error(&super::one_line(why, 300)));
        }
        // `-p` prints request failures (bad model, signed out) on stdout; stderr is diagnostics.
        let error = super::one_shot_exit_error(out.status, &[&out.stdout, &out.stderr]);
        return Err(super::one_shot_request_error(&error.to_string()));
    }
    Ok(out.stdout)
}

/// Every `claude` install, in preference order.
pub(super) fn claude_candidates() -> Vec<PathBuf> {
    let own = crate::config::home_dir().map(|home| home.join(".claude").join("local"));
    installs("claude", own)
}

/// The executable detection selected, else `claude` on PATH / the drop
/// locations. Sync callers (chat, one-shot) cannot probe, so reading detection's
/// choice is what keeps them off a stale launcher it already skipped.
pub(crate) fn find_claude() -> Option<PathBuf> {
    super::detect::selected_bin("claude-code", claude_candidates())
}

/// The first candidate that runs and is new enough for the OAuth gate — an
/// update writes to `~/.local/bin` while a pre-`MIN_CLAUDE_VERSION` `claude`
/// keeps its earlier PATH slot, which would report `Unsupported` forever.
pub(super) async fn find_claude_working() -> Option<(PathBuf, super::detect::BinProbe)> {
    super::detect::select_working("claude-code", claude_candidates(), Some(MIN_CLAUDE_VERSION))
        .await
}

impl ClaudeCode {
    /// `snapshot` skips the catalog probes (`ultracode`, `list_models`) and
    /// leaves models empty until the background full pass
    /// replaces it. It also skips the `--version` spawn — install is decided
    /// by discovery alone — and answers auth from files/env first, falling
    /// back to `auth status` only where a login could live in a credential
    /// store the filesystem cannot see (macOS Keychain, Windows).
    async fn detect_at(&self, snapshot: bool) -> Option<HarnessInfo> {
        let mut info = HarnessInfo::new(self.id(), self.name());
        // The Full pass overlaps the catalog/auth children with the
        // `--version` sweep — each spawn costs seconds, so sequencing them
        // made the fill their sum.
        let mut spec_probes = None;
        if snapshot {
            super::detect::record_selected(
                &mut info,
                true,
                "claude-code",
                find_claude,
                find_claude_working(),
            )
            .await;
        } else {
            let sequence = next_auth_sequence();
            let (selected, probes) = super::detect::select_and_speculate(
                "claude-code",
                claude_candidates(),
                Some(MIN_CLAUDE_VERSION),
                |bin| claude_spec_probes(bin, sequence),
            )
            .await;
            if let Some((bin, probe)) = selected {
                info.record_bin(&bin, probe);
            }
            spec_probes = probes;
        }
        let (spec_auth, ultracode, spec_models) = spec_probes
            .map(|(auth, ultracode, models)| (Some(auth), ultracode, models))
            .unwrap_or((None, false, None));
        info.claude_ultracode = ultracode;
        // The CLI owns OAuth and Keychain refresh. Its live status decides
        // whether this harness can run; a broken binary would only fail it too.
        if info.installed && !info.install_broken {
            let bin = info.bin_path.as_deref().map(Path::new);
            let probe = match (bin, snapshot) {
                (Some(_), false) => gate_oauth_version(
                    spec_auth.unwrap_or_else(|| AuthProbe::unknown(next_auth_sequence())),
                    info.version.as_deref(),
                ),
                (Some(_), true) => AuthProbe::unknown(0),
                (None, _) => AuthProbe::unknown(0),
            };
            info.auth_state = probe.state;
            info.auth_method = probe.method;
            info.auth_provider = probe.provider.clone();
            info.auth_observation = (!snapshot).then_some(probe.clone());
            info.login_eligible = login_eligible(&probe);
            info.auth_check_failed = probe.failed_check;
            info.needs_config_repair = probe.credential_conflict;
            if info.auth_state == HarnessAuthState::Ready {
                info.authenticated = true;
                // A token's account is not the saved login's, whose files may be left over.
                if probe.method == Some("oauth") && !probe.token {
                    let credential_tier = if cfg!(target_os = "macos") {
                        None
                    } else {
                        read_json(
                            native_store::claude_home(NativeStore::Legacy)
                                .join(".credentials.json"),
                        )
                        .and_then(|credentials| {
                            credentials
                                .get("claudeAiOauth")
                                .and_then(|oauth| nonempty_str(oauth, "rateLimitTier"))
                        })
                    };
                    info.plan = billing_label(
                        probe.subscription_type.as_deref(),
                        credential_tier.as_deref(),
                        None,
                    );
                    if let Some(acct) = read_json(native_store::claude_config_file())
                        .and_then(|cfg| cfg.get("oauthAccount").cloned())
                    {
                        info.account = nonempty_str(&acct, "emailAddress");
                        info.account_name = nonempty_str(&acct, "displayName")
                            .or_else(|| nonempty_str(&acct, "fullName"));
                        info.org = nonempty_str(&acct, "organizationName");
                        info.plan = billing_label(
                            probe.subscription_type.as_deref(),
                            credential_tier.as_deref().or_else(|| {
                                acct.get("organizationRateLimitTier")
                                    .and_then(Value::as_str)
                            }),
                            nonempty_str(&acct, "billingType").as_deref(),
                        );
                    }
                }
            }
        }

        info.agent_ready = info.ready();
        if info.agent_ready {
            // The resident child is only spawnable once the CLI is ready.
            info.supports_steering = true;
            // The speculated `list_models` response is parsed here, where the
            // ultracode verdict has landed.
            info.configured_model = configured_model(&crate::local::native_store::claude_home(
                crate::local::native_store::NativeStore::Legacy,
            ))
            .or_else(|| spec_models.as_ref().and_then(claude_default_model));
            let models = spec_models.and_then(|resp| {
                let parsed = parse_claude_model_list(&resp, ultracode);
                (!parsed.is_empty()).then_some(parsed)
            });
            if models.is_none() && !snapshot {
                info.agent_note = Some(if external_provider(info.auth_method, info.auth_provider.as_deref()) {
                    "Loading Claude Code models. Re-check this agent shortly."
                } else {
                    "Could not load Claude Code models. Re-check this agent or update Claude Code."
                }.to_string());
            }
            info = info.with_models(models.unwrap_or_default());
        } else if info.install_broken {
            info.agent_note = Some(info.broken_note("Reinstall it"));
        } else if info.auth_state == HarnessAuthState::Unsupported {
            info.agent_note = Some(
                "Update Claude Code to 2.1.211 or newer, then re-check this agent.".to_string(),
            );
        } else if info.installed {
            // A saved OAuth login overridden by the environment credential is
            // flagged where it is proven (`effective_auth_probe`): `claude auth
            // login` succeeds and changes nothing, so the recovery is to fix the
            // credential, not to sign in again.
            info.agent_note = Some(match info.auth_state {
                HarnessAuthState::Unknown if info.needs_config_repair =>
                    "Claude Code could not verify the effective `ANTHROPIC_API_KEY` or `ANTHROPIC_AUTH_TOKEN`. Fix or unset it, then re-check this agent.".to_string(),
                HarnessAuthState::Unknown =>
                    "Open a terminal and run `claude auth status`, then re-check this agent.".to_string(),
                _ => auth_recovery_note(info.auth_method, info.auth_provider.as_deref()).to_string(),
            });
        } else {
            info.agent_note =
                Some("Install Claude Code, then sign in with `claude auth login`.".to_string());
        }
        Some(info)
    }
}

/// Compaction re-reads the whole conversation, so it needs more room than a
/// control request but far less than a turn.
const CLAUDE_COMPACT_TIMEOUT: Duration = Duration::from_secs(180);

#[async_trait]
impl Harness for ClaudeCode {
    fn id(&self) -> &'static str {
        "claude-code"
    }

    fn name(&self) -> &'static str {
        "Claude Code"
    }

    fn supports_chat(&self) -> bool {
        true
    }

    fn supports_compaction(&self) -> bool {
        true
    }

    fn supports_resume(&self) -> bool {
        true
    }

    async fn adopt(
        &self,
        chat: &std::sync::Arc<crate::local::chat::ChatHost>,
        adoption: super::Adoption,
    ) -> Result<()> {
        chat.claude.adopt(chat, adoption).await
    }

    async fn compact(&self, ctx: &CompactCtx) -> Result<CompactOutcome> {
        let Some(native_id) = ctx.native_session_id.clone() else {
            return Ok(CompactOutcome::Fallback);
        };
        let lookup_id = native_id.clone();
        let native_session =
            tokio::task::spawn_blocking(move || native_store::claude_session(&lookup_id))
                .await
                .map_err(|error| anyhow!("Claude session lookup failed: {error}"))??
                .ok_or_else(|| {
                    anyhow!("Claude Code's saved conversation is unavailable for compaction")
                })?;
        if ctx.profile.is_some() && native_session.store == NativeStore::Legacy {
            return Ok(CompactOutcome::Fallback);
        }
        let project = ctx.project.clone();
        let session_id = ctx.session_id.clone();
        let skills_dir = self.session_skills_dir();
        let (repo, playbook) =
            tokio::task::spawn_blocking(move || ensure_playbook(&project, &session_id, skills_dir))
                .await
                .map_err(|error| anyhow!("playbook task failed: {error}"))??;
        let spec = SpawnSpec {
            chat: ctx.host.clone(),
            session_id: ctx.session_id.clone(),
            repo,
            playbook,
            resume: Some(native_id),
            fork_at: None,
            config: SpawnConfig {
                permission_mode: ctx.permission_mode,
                effort: claude_effort(ctx.reasoning_level.as_deref()).map(str::to_string),
                model: ctx.model.clone(),
                native_store: native_session.store,
                profile: ctx.profile.clone(),
                alphaxiv_signed_in: crate::alphaxiv::signed_in(),
                bridge_active: uses_permission_bridge(ctx.permission_mode)
                    && ctx.host.up_port().is_some(),
                bin: find_claude(),
            },
        };
        ctx.host
            .claude
            .compact_session(spec, CLAUDE_COMPACT_TIMEOUT)
            .await?;
        Ok(CompactOutcome::Native)
    }

    /// The resident child holds stdin open, so a second stream-json user
    /// message reaches the turn already running.
    fn supports_steering(&self) -> bool {
        true
    }

    async fn detect(&self) -> Option<HarnessInfo> {
        self.detect_at(false).await
    }

    async fn detect_snapshot(&self) -> Option<HarnessInfo> {
        self.detect_at(true).await
    }

    async fn run_turn(&self, ctx: &mut TurnCtx) -> TurnResult {
        run_turn(ctx)
            .await
            .map(|()| TurnOutcome::Completed)
            .map_err(|error| TurnFailure::adapter(error, ctx.delivery_state()))
    }

    async fn run_one_shot(&self, request: OneShot<'_>) -> Result<String> {
        let bin = find_claude().ok_or_else(|| anyhow!("{} is not installed", self.name()))?;
        claude_one_shot(&bin, request).await
    }

    fn one_shot_honours_model(&self) -> bool {
        false
    }

    /// `--tools ""` leaves the child no tool to call, and `--strict-mcp-config` no server.
    fn runs_without_tools(&self) -> bool {
        true
    }

    async fn one_shot_without_tools(&self, request: OneShot<'_>) -> Result<OneShotReply> {
        let bin = find_claude().ok_or_else(|| anyhow!("{} is not installed", self.name()))?;
        claude_one_shot_reply(&bin, request).await
    }

    fn options(&self) -> HarnessOptions {
        // Claude owns planning as one of its five native permission modes. The
        // permission bridge makes Manual and Accept edits actionable in
        // headless mode instead of letting their prompts die unseen.
        HarnessOptions::none()
            .with_permission_choices(
                vec![
                    OptionChoice::described("manual", "Manual", "Always ask before making changes"),
                    OptionChoice::described(
                        "acceptEdits",
                        "Accept edits",
                        "Automatically accept all file edits",
                    ),
                    OptionChoice::described("plan", "Plan", "Create a plan before making changes"),
                    OptionChoice::described("auto", "Auto", "Claude handles permission decisions"),
                    OptionChoice::described(
                        "bypassPermissions",
                        "Bypass permissions",
                        "Accepts all permissions",
                    ),
                ],
                "auto",
                PlanActivation::Permission,
            )
            // Harness-wide fallback only, and deliberately the conservative
            // five: `options()` is static and can't see the detected CLI
            // version, so `ultracode` is added per-model in `detect` where the
            // version IS known. The default is `Default` (no `--effort` at all),
            // so the CLI's own configured effort survives (issue #123).
            .with_reasoning_levels(&CLAUDE_EFFORT_LEVELS)
    }

    /// Two resume paths. A card the permission bridge surfaced mid-turn
    /// (`native_id` set) settles the held bridge request — the still-running
    /// turn unblocks in place ([`ResumeAction::Handled`]), except plan
    /// approval, which interrupts the paused plan turn and resumes via a new
    /// message under the approved mode. An end-turn card (no `native_id`)
    /// resumes by sending a *new user message* under `--resume` (see
    /// `run_turn`); a denied permission is the one case with no resume.
    async fn resume_from_prompt(
        &self,
        ctx: &ResumeCtx,
        prompt: &WirePrompt,
        answer: &PromptAnswer,
    ) -> Result<ResumeAction> {
        if let Some(native_id) = &prompt.native_id {
            // The bridge request lives inside a running turn; once that turn is
            // gone the card is stale. Normally `PendingGuard` resolves it at
            // turn teardown, but a process crash/restart skips that — leaving
            // a zombie card that renders actionable and swallows every answer
            // forever. Collapse it store-side before reporting the miss.
            if !ctx.is_busy().await {
                ctx.host
                    .resolve_zombie_prompt(&ctx.session_id, &answer.prompt_id);
                return Err(anyhow!("this approval is no longer pending"));
            }
            let note = answer.note.as_deref().filter(|s| !s.trim().is_empty());
            return match (prompt.kind.as_str(), answer.approve) {
                // Mid-turn tool approval: answer the held request; the turn
                // keeps streaming. The CLI requires updatedInput on an allow —
                // echo the card's recorded input.
                ("permission", true) => {
                    ctx.host.settle_permission(
                        native_id,
                        crate::local::chat::PermissionDecision::Allow {
                            updated_input: prompt.tool_input.clone(),
                        },
                    )?;
                    Ok(ResumeAction::Handled { plan_mode: None })
                }
                ("permission", false) => {
                    let message = match note {
                        Some(note) => format!(
                            "The user denied this action: {note}. Do not retry it; adjust course."
                        ),
                        None => "The user denied this action. Do not retry it; adjust course."
                            .to_string(),
                    };
                    ctx.host.settle_permission(
                        native_id,
                        crate::local::chat::PermissionDecision::Deny { message },
                    )?;
                    Ok(ResumeAction::Handled { plan_mode: None })
                }
                // Deny the held ExitPlanMode. With a note it's a revision
                // request — the model revises the plan in the same turn. With
                // no note it's a plain REJECTION (the strip's Reject button):
                // tell the model to stop, not to improvise a revision (or a
                // "what should change?" question card). The wording is
                // `synthesize_resume`'s plan-deny arm verbatim — one source
                // for both delivery shapes.
                ("plan", false) => {
                    let (message, _) = synthesize_resume("plan", answer);
                    ctx.host.settle_permission(
                        native_id,
                        crate::local::chat::PermissionDecision::Deny { message },
                    )?;
                    Ok(ResumeAction::Handled { plan_mode: None })
                }
                // Plan approval: don't settle the held request — the paused
                // plan turn gets interrupted (respond()'s SendMessage arm) and
                // replaced by a fresh implementation turn under the approved
                // mode, reusing the proven --resume machinery. The drained
                // bridge request is denied into the dying child, harmlessly.
                ("plan", true) => {
                    let (text, mode) = synthesize_resume("plan", answer);
                    check_full_access(mode)?;
                    Ok(ResumeAction::SendMessage {
                        text,
                        mode,
                        plan_mode: None,
                    })
                }
                ("question", _) => {
                    let input = question_answer_input(prompt, answer)?;
                    ctx.host.settle_permission(
                        native_id,
                        crate::local::chat::PermissionDecision::Allow {
                            updated_input: Some(input),
                        },
                    )?;
                    Ok(ResumeAction::Handled { plan_mode: None })
                }
                _ => Err(anyhow!("unsupported prompt kind for a bridge card")),
            };
        }

        // A denied permission closes the card without resuming; every other
        // answer continues the session.
        if prompt.kind == "permission" && !answer.approve {
            return Ok(ResumeAction::Nothing);
        }
        // Likewise a note-less plan REJECTION on an end-turn card: the turn is
        // already over — resuming just to say "stop" would end in fresh text
        // that `should_synthesize_plan` turns into ANOTHER card, so Reject
        // could never dismiss the strip. Close the card with no resume.
        if prompt.kind == "plan"
            && !answer.approve
            && answer.note.as_deref().is_none_or(|s| s.trim().is_empty())
        {
            return Ok(ResumeAction::Nothing);
        }
        let (text, mode) = synthesize_resume(&prompt.kind, answer);
        let session_mode = || -> Result<Option<PermissionMode>> {
            let session = crate::store::Store::open()?.get_chat_session(&ctx.session_id)?;
            Ok(session
                .and_then(|session| session.permission_mode)
                .and_then(|id| PermissionMode::from_id(&id)))
        };
        check_full_access(match mode {
            Some(mode) => Some(mode),
            None => session_mode()?,
        })?;
        // Reject an empty resume (e.g. a question answered with no selection and
        // no note) so `respond` leaves the card actionable.
        if text.trim().is_empty() {
            return Err(anyhow!("no answer provided"));
        }
        Ok(ResumeAction::SendMessage {
            text,
            mode,
            plan_mode: None,
        })
    }

    fn config_home(&self) -> Option<PathBuf> {
        Some(native_store::claude_home(NativeStore::Legacy))
    }

    fn native_skill_roots(&self) -> Vec<PathBuf> {
        self.config_home()
            .map(|home| vec![home.join("skills")])
            .unwrap_or_default()
    }

    fn skill_shim(&self) -> Option<&'static str> {
        Some(super::CLAUDE_SKILL)
    }

    fn session_skills_dir(&self) -> Option<&'static str> {
        Some(".claude/skills")
    }

    fn plugin_skills_dirs(&self) -> Vec<(String, PathBuf)> {
        self.config_home()
            .map(|home| installed_plugin_skills_dirs(&home))
            .unwrap_or_default()
    }
}

/// The skill roots of every plugin installed in Claude Code, labeled with the
/// plugin's own name. Keyed off `installed_plugins.json`, whose `installPath` is
/// the only thing that knows whether an install resolved to the version cache or
/// a marketplace checkout — and which of the marketplace's plugins are actually
/// installed rather than merely on offer.
fn installed_plugin_skills_dirs(config_home: &Path) -> Vec<(String, PathBuf)> {
    let manifest = config_home.join("plugins").join("installed_plugins.json");
    let Ok(text) = std::fs::read_to_string(&manifest) else {
        return Vec::new();
    };
    let Ok(json) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };
    let Some(plugins) = json.get("plugins").and_then(|v| v.as_object()) else {
        return Vec::new();
    };
    let mut out: Vec<(String, PathBuf)> = Vec::new();
    for (key, installs) in plugins {
        // Keys are `<plugin>@<marketplace>`, and a plugin name can itself be
        // scoped (`@acme/tools@market`) — so the marketplace is the last `@`.
        let label = key.rsplit_once('@').map_or(key.as_str(), |(name, _)| name);
        let Some(installs) = installs.as_array() else {
            continue;
        };
        for install in installs {
            let Some(path) = install.get("installPath").and_then(|v| v.as_str()) else {
                continue;
            };
            let root = PathBuf::from(path);
            // Only absolute installs; a relative path would resolve against the
            // server's working dir, which is not what the manifest meant.
            if !root.is_absolute() {
                continue;
            }
            for dir in plugin_skill_roots(&root) {
                if !out.iter().any(|(_, existing)| *existing == dir) {
                    out.push((label.to_string(), dir));
                }
            }
        }
    }
    out.sort();
    out
}

/// Where Claude Code loads one plugin's skills from: `skills/`, plus each
/// directory the manifest's `skills` field adds (a folder of skills or a single
/// skill folder), or the root itself when it is a lone skill.
fn plugin_skill_roots(root: &Path) -> Vec<PathBuf> {
    let Ok(real_root) = root.canonicalize() else {
        return Vec::new();
    };
    let manifest = root.join(".claude-plugin/plugin.json");
    let declared = if manifest.exists() {
        // Claude Code refuses the whole plugin over a manifest it can't parse.
        let paths = std::fs::read_to_string(&manifest)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .and_then(|manifest| manifest_skill_paths(&manifest));
        let Some(paths) = paths else {
            return Vec::new();
        };
        paths
    } else {
        Vec::new()
    };
    if declared.is_empty() && !root.join("skills").is_dir() && root.join("SKILL.md").is_file() {
        return vec![root.to_path_buf()];
    }
    let mut dirs = Vec::new();
    // Claude Code confines manifest paths only; it follows a `skills/` symlink anywhere.
    let skills = root.join("skills");
    if skills.is_dir() {
        dirs.push(skills);
    }
    for dir in declared.into_iter().map(|path| root.join(path)) {
        // A missing path, or a symlink out of the plugin, is skipped alone.
        let inside = dir
            .canonicalize()
            .is_ok_and(|real| real.starts_with(&real_root));
        if inside && dir.is_dir() && !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    dirs
}

/// The manifest's `skills` paths, normalized, or `None` when Claude Code would
/// reject the plugin: an entry that isn't a string, isn't `./`-relative, or
/// leaves the root.
fn manifest_skill_paths(manifest: &Value) -> Option<Vec<PathBuf>> {
    let paths = match manifest.get("skills") {
        None => return Some(Vec::new()),
        Some(Value::String(path)) => vec![path.as_str()],
        Some(Value::Array(paths)) => paths.iter().map(Value::as_str).collect::<Option<_>>()?,
        Some(_) => return None,
    };
    paths
        .into_iter()
        .map(|path| {
            let mut normal = PathBuf::new();
            let inside = Path::new(path).components().all(|part| match part {
                Component::CurDir => true,
                Component::Normal(part) => {
                    normal.push(part);
                    true
                }
                Component::ParentDir => normal.pop(),
                _ => false,
            });
            ((path == "." || path.starts_with("./")) && inside).then_some(normal)
        })
        .collect()
}

/// Internal policy → Claude Code `--permission-mode` value. Each provider-owned
/// choice already uses the CLI spelling. `Auto` is the default when the session
/// hasn't picked one.
pub(crate) fn claude_permission_mode(mode: Option<PermissionMode>) -> &'static str {
    match mode.unwrap_or(PermissionMode::Auto) {
        PermissionMode::Ask => "manual",
        PermissionMode::AcceptEdits => "acceptEdits",
        PermissionMode::Plan => "plan",
        PermissionMode::Auto => "auto",
        PermissionMode::Bypass => "bypassPermissions",
    }
}

/// Whether Claude may run with full access on this machine. Claude Code refuses
/// its skip-permissions flags as root unless `IS_SANDBOX=1` declares the machine
/// disposable, so as root that needs the user's confirmation first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FullAccess {
    Allowed,
    NeedsRootConsent,
    RootConsented,
}

pub(crate) fn full_access() -> FullAccess {
    if !runs_as_root() {
        FullAccess::Allowed
    } else if crate::telemetry::claude_root_full_access() {
        FullAccess::RootConsented
    } else {
        FullAccess::NeedsRootConsent
    }
}

/// Bypass permissions was asked for as root before the user confirmed it.
#[derive(Debug)]
pub(crate) struct RootBypassUnconfirmed;

impl std::fmt::Display for RootBypassUnconfirmed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            "Bypass permissions needs your confirmation on this machine because OpenResearch \
             runs as root. Choose Bypass permissions in the permissions menu to confirm, or pick \
             another mode.",
        )
    }
}

impl std::error::Error for RootBypassUnconfirmed {}

/// Refuses `mode` when it is bypass and Claude may not bypass permissions here yet.
pub(crate) fn check_full_access(mode: Option<PermissionMode>) -> Result<()> {
    if mode == Some(PermissionMode::Bypass) && full_access() == FullAccess::NeedsRootConsent {
        return Err(RootBypassUnconfirmed.into());
    }
    Ok(())
}

#[cfg(test)]
pub(crate) static TEST_RUNS_AS_ROOT: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

fn runs_as_root() -> bool {
    #[cfg(test)]
    return TEST_RUNS_AS_ROOT.load(std::sync::atomic::Ordering::Relaxed);
    // SAFETY: getuid has no failure mode. Claude checks the real uid too.
    #[cfg(all(unix, not(test)))]
    return unsafe { libc::getuid() } == 0;
    #[cfg(all(not(unix), not(test)))]
    false
}

pub(crate) fn uses_permission_bridge(mode: Option<PermissionMode>) -> bool {
    matches!(
        mode.unwrap_or(PermissionMode::Auto),
        PermissionMode::Ask
            | PermissionMode::AcceptEdits
            | PermissionMode::Plan
            | PermissionMode::Auto
            | PermissionMode::Bypass
    )
}

/// Path (relative to the worktree) of the native-hook settings file we write and
/// pass via `--settings`. Lives under the same agent dir as the playbook, which
/// is already git-excluded.
const PLAN_SETTINGS_REL: &str = ".openresearch/agent/claude-plan-settings.json";

/// Directory (relative to the worktree) of the MCP configs wiring the
/// `orx mcp` bridge, one per chat: chats sharing a worktree spawn at once,
/// and each config names its own chat. Same git-excluded agent dir.
const MCP_CONFIG_DIR_REL: &str = ".openresearch/agent";

pub(crate) fn write_settings(repo: &std::path::Path, plan: bool) -> Result<PathBuf> {
    let orx = crate::paths::spawnable_exe()
        .map_err(|e| anyhow!("cannot resolve orx binary path for native hooks: {e}"))?;
    let hook = serde_json::json!([{
        "type": "command",
        "command": format!(
            "{} plan-gate",
            crate::jobs::ssh::sh_quote(&orx.to_string_lossy())
        ),
    }]);
    let mut hooks = Vec::new();
    if plan {
        hooks.push(serde_json::json!({"matcher":"Bash","hooks":hook}));
        hooks.push(serde_json::json!({"matcher":"ExitPlanMode","hooks":hook}));
    }
    let allow: Vec<_> = crate::commands::alphaxiv_mcp::RESEARCH_TOOLS
        .iter()
        .chain(crate::commands::alphaxiv_mcp::LIBRARY_READ_TOOLS)
        .map(|name| format!("mcp__alphaxiv__{name}"))
        .collect();
    let ask: Vec<_> = crate::commands::alphaxiv_mcp::WRITE_TOOLS
        .iter()
        .map(|name| format!("mcp__alphaxiv__{name}"))
        .collect();
    let mut settings =
        serde_json::json!({"hooks":{"PreToolUse":hooks}, "permissions":{"allow":allow, "ask":ask}});
    // Dev data lives under the checkout (dev.ts), so Claude would load its
    // CLAUDE.md, which also suppresses a test repo's own AGENTS.md.
    if cfg!(debug_assertions) {
        if let Ok(checkout) = crate::paths::canonicalize(env!("CARGO_MANIFEST_DIR")) {
            let checkout = checkout.to_string_lossy();
            settings["claudeMdExcludes"] =
                serde_json::json!([format!("{checkout}/*"), format!("{checkout}/.claude/**")]);
        }
    }
    let path = repo.join(PLAN_SETTINGS_REL);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| anyhow!("cannot create {}: {e}", parent.display()))?;
    }
    std::fs::write(&path, serde_json::to_vec_pretty(&settings).unwrap())
        .map_err(|e| anyhow!("cannot write {}: {e}", path.display()))?;
    Ok(path)
}

/// Write the chat's `--mcp-config` file and return its path: alphaXiv always,
/// and with `gate` the `orx mcp` bridge (this same binary), whose env
/// block carries the `orx up` port, the session id, and a fresh per-child
/// token minted at spawn — everything the resident bridge needs to relay
/// requests back to the running server for the child's whole life.
pub(crate) fn write_mcp_config(
    repo: &std::path::Path,
    session_id: &str,
    gate: Option<(u16, &str)>,
) -> Result<PathBuf> {
    let orx = crate::paths::spawnable_exe()
        .map_err(|e| anyhow!("cannot resolve orx binary path for the mcp bridge: {e}"))?;
    let orx = orx.to_string_lossy();
    let mut config = serde_json::json!({"mcpServers": {
        "alphaxiv": {"type":"stdio", "command":orx, "args":["alphaxiv-mcp"]}
    }});
    if let Some((up_port, token)) = gate {
        config["mcpServers"]["orx"] = serde_json::json!({
            "type": "stdio",
            "command": orx,
            "args": ["mcp"],
            // Orchestration tools are few and needed unprompted, so they
            // skip tool search.
            "alwaysLoad": true,
            "env": {
                "ORX_UP_PORT": up_port.to_string(),
                "ORX_SESSION_ID": session_id,
                "ORX_GATE_TOKEN": token,
                "ORX_AGENT_TOKEN": crate::local::chat::delegation::agent_token(session_id),
            },
        });
    }
    let path = repo
        .join(MCP_CONFIG_DIR_REL)
        .join(format!("claude-mcp-{session_id}.json"));
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| anyhow!("cannot create {}: {e}", parent.display()))?;
    }
    crate::local::git::atomic_write_with_mode(
        &path,
        &serde_json::to_vec_pretty(&config).unwrap(),
        Some(0o600),
    )
    .map_err(|e| anyhow!("cannot protect {}: {e}", path.display()))?;
    Ok(path)
}

/// Session reasoning id → Claude's `--effort` value.
///
/// Only the `default` sentinel (and an absent level) send nothing; every other
/// value is forwarded. The composer only offers what `list_models` reported
/// for the selected model (plus a probe-verified `ultracode`), so an allowlist
/// here would drop tiers a future catalog genuinely advertises — the same
/// policy as `codex_reasoning` for catalog models and `opencode_variant`.
/// Claude is also the gentlest harness to forward into: an unknown value warns
/// on stderr and runs at the default effort rather than failing the turn.
fn claude_effort(level: Option<&str>) -> Option<&str> {
    level.filter(|l| *l != REASONING_DEFAULT_ID)
}

/// The follow-up message + resume mode for an answered Claude prompt — Claude's
/// resume strategy: a prompt ends the turn and the answer becomes a *new user
/// message* that continues via `--resume`. `ChatHost` validates `resume_mode`
/// against Claude's advertised choices before this helper parses it; an absent
/// id falls through to the per-kind default.
pub(crate) fn synthesize_resume(
    kind: &str,
    req: &PromptAnswer,
) -> (String, Option<PermissionMode>) {
    let note = req.note.as_deref().filter(|s| !s.trim().is_empty());
    let chosen = req.resume_mode.as_deref().and_then(PermissionMode::from_id);
    match kind {
        "plan" if req.approve => {
            let mut text = "The user approved the plan. Proceed with implementing it.".to_string();
            if let Some(note) = note {
                text.push_str(&format!("\n\nAdditional guidance: {note}"));
            }
            // Approving a plan means leaving plan mode; default to `auto`.
            (text, chosen.or(Some(PermissionMode::Auto)))
        }
        "plan" => {
            // Stay in plan mode. With a note it's a revision request; without
            // one it's a plain rejection — stop, don't guess at revisions.
            let text = note
                .map(|n| format!("Keep refining the plan: {n}"))
                .unwrap_or_else(|| {
                    "The user rejected this plan. Stop planning and wait for \
                     further instructions."
                        .to_string()
                });
            (text, Some(PermissionMode::Plan))
        }
        "permission" => {
            // Approving a blocked tool must resume under a mode that actually
            // *grants* it. Claude's `--permission-mode` is coarse: `acceptEdits`
            // only auto-approves file edits, so it leaves a Bash (or any
            // non-edit) denial in place — the tool is denied again and the card
            // re-appears in a loop. `bypassPermissions` is the only mode that lets the
            // previously-blocked tool through, so that's the default for an
            // approval (a caller can still override via `resume_mode`). Verified
            // against the CLI: acceptEdits re-denies Bash, bypassPermissions clears it.
            let text = "The user approved that action. Continue.".to_string();
            (text, chosen.or(Some(PermissionMode::Bypass)))
        }
        "question" if !req.approve => (SKIPPED_QUESTION_MESSAGE.to_string(), None),
        // question (or anything else): feed the selection back as the user's reply.
        _ => (req.contextualized_answer(req.plain_answer_text()), None),
    }
}

/// Whether a finished plan-mode turn needs a synthesized plan card: the model
/// presented its plan as plain text without calling ExitPlanMode (and without
/// asking a question), and the turn didn't error. Without a card the user is
/// stranded — only a plan-card answer switches the resume mode, so a plain
/// chat reply would resume still in plan mode. A trivial Q&A turn in plan mode
/// also gets a card: in plan mode the only exit *is* a plan answer, so the
/// card is always the recourse.
pub(crate) fn should_synthesize_plan(
    plan_mode: bool,
    saw_prompt: bool,
    errored: bool,
    final_text: &str,
) -> bool {
    plan_mode && !saw_prompt && !errored && !final_text.trim().is_empty()
}

/// ExitPlanMode → a `plan` prompt (its `input.plan` is the proposed markdown).
fn plan_prompt(name: &str, input: Option<&Value>) -> Option<WirePrompt> {
    if name != "ExitPlanMode" {
        return None;
    }
    let plan = input
        .and_then(|i| i.get("plan"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    Some(WirePrompt {
        kind: "plan".into(),
        plan: Some(plan),
        ..Default::default()
    })
}

pub(crate) const SKIPPED_QUESTION_MESSAGE: &str =
    "The user skipped this question. Do not retry it or treat it as answered.";

fn question_answer_input(prompt: &WirePrompt, answer: &PromptAnswer) -> Result<Value> {
    let mut input = prompt
        .tool_input
        .clone()
        .ok_or_else(|| anyhow!("question input is missing"))?;
    if !answer.approve {
        // The batch continues; an entirely skipped call is denied by the host.
        input["answers"] = serde_json::json!({});
        return Ok(input);
    }
    let text = answer.contextualized_answer(answer.plain_answer_text());
    if text.trim().is_empty() {
        return Err(anyhow!("select an option (or add a note) to answer"));
    }
    let question = prompt
        .question
        .as_deref()
        .ok_or_else(|| anyhow!("question text is missing"))?;
    input["answers"] = serde_json::json!({ question: text });
    Ok(input)
}

/// AskUserQuestion → a `question` prompt. Claude's schema is
/// `{questions: [{question, header, options: [{label, description}], multiSelect}]}`;
/// The bridge presents each question separately and collects the whole batch. Also
/// used by the plan-mode bridge (`ChatHost::request_permission`, via the
/// harness re-export) to build the held mid-turn question card.
pub(crate) fn question_prompt(name: &str, input: Option<&Value>) -> Option<WirePrompt> {
    if name != "AskUserQuestion" {
        return None;
    }
    let q = input
        .and_then(|i| i.get("questions"))
        .and_then(Value::as_array)
        .and_then(|qs| qs.first())?;
    let options = q
        .get("options")
        .and_then(Value::as_array)
        .map(|opts| {
            opts.iter()
                .filter_map(|o| {
                    Some(WireQuestionOption {
                        label: o.get("label").and_then(Value::as_str)?.to_string(),
                        description: o
                            .get("description")
                            .and_then(Value::as_str)
                            .map(str::to_string),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Some(WirePrompt {
        kind: "question".into(),
        question: q
            .get("question")
            .and_then(Value::as_str)
            .map(str::to_string),
        header: q.get("header").and_then(Value::as_str).map(str::to_string),
        options,
        multi_select: q
            .get("multiSelect")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        ..Default::default()
    })
}

/// Claude's tool inputs are snake_case; the UI summarizes via `filePath`.
fn normalize_input(input: &Value) -> Value {
    let mut input = input.clone();
    if let Some(obj) = input.as_object_mut() {
        if let Some(fp) = obj.get("file_path").cloned() {
            obj.entry("filePath").or_insert(fp);
        }
    }
    input
}

/// tool_result content: plain string or [{type: "text", text}] blocks.
fn result_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|b| b.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// True for the stdout acknowledgment of the exact stdin message we sent
/// (`--replay-user-messages` re-emits it, string or single-text-block form,
/// byte-exact — verified live on claude 2.1.212). The echo also carries an
/// undocumented `isReplay: true`; content equality is deliberately the sole
/// discriminator, so a future CLI dropping that field changes nothing. A
/// mid-turn synthetic `user` event (a tool_result) can't collide: those carry
/// `tool_result` blocks, never a single text block equal to the prompt.
fn replays_user_message(event: &Value, text: &str) -> bool {
    replayed_text(event) == Some(text)
}

/// The text of a `user` event shaped like a replayed stdin message.
fn replayed_text(event: &Value) -> Option<&str> {
    if event.get("type").and_then(Value::as_str) != Some("user") {
        return None;
    }
    match event.pointer("/message/content")? {
        Value::String(content) => Some(content),
        Value::Array(blocks) if blocks.len() == 1 => {
            let block = &blocks[0];
            if block.get("type").and_then(Value::as_str) != Some("text") {
                return None;
            }
            block.get("text").and_then(Value::as_str)
        }
        _ => None,
    }
}

/// Whether an event is part of the turn we submitted, tracked through
/// `saw_user_echo`: everything before the child echoes our user message is
/// `--resume`/startup replay of prior-session output, if any — fatally
/// including a stale `result` that would end the turn instantly. The echo
/// itself is consumed (returns `false`); everything after it belongs to the
/// turn.
pub(crate) fn belongs_to_current_turn(event: &Value, text: &str, saw_user_echo: &mut bool) -> bool {
    if *saw_user_echo {
        return true;
    }
    *saw_user_echo = replays_user_message(event, text);
    false
}

fn observe_turn_boundary(event: &Value, text: &str, saw_user_echo: &mut bool) -> (bool, bool) {
    let had_user_echo = *saw_user_echo;
    let belongs = belongs_to_current_turn(event, text, saw_user_echo);
    (belongs, !had_user_echo && *saw_user_echo)
}

/// The per-turn state `apply_event` folds each stream-json line into. Kept
/// store-free so the caller (not the fold) owns every side effect — the native
/// session id is committed only after an accepted attempt, and every flush happens there
/// too, which is what lets the fold run against a bare `TurnCtx::test_stub()` in
/// the fixture tests. A checkpoint saves it, so its fields only grow.
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct TurnState {
    /// Whether this child was spawned with the `orx mcp` bridge active. With the
    /// bridge on, ExitPlanMode / AskUserQuestion come from the bridge (held,
    /// mid-turn-answerable), so their `tool_use` renders nothing.
    bridge_active: bool,
    /// At least one `result` event has landed. With background tasks a turn
    /// spans several segments, each with its own result — this validates the
    /// stream ended shaped like a turn, not that a given result was terminal.
    saw_result: bool,
    /// An interactive card was surfaced this turn (suppresses the synthesized
    /// plan card — see `should_synthesize_plan`).
    saw_prompt: bool,
    /// The turn ended with a genuine failure (drives the error path).
    turn_errored: bool,
    /// Claude's typed headless auth failure. Its synthetic assistant text is
    /// suppressed and the resident child is quarantined by the caller.
    auth_failed: bool,
    usage_limited: bool,
    /// Any real output or tool activity makes transparent resubmission unsafe.
    had_activity: bool,
    /// An `assistant` event this turn already stamped `cache_warmed_at`.
    cache_warmed_this_turn: bool,
    /// An `assistant` event this turn already reported `cache_ttl_secs`.
    cache_ttl_seen_this_turn: bool,
    /// The last non-empty assistant text block — the plan, if the model wrote
    /// one as plain text. A resumed turn reads it back from the transcript.
    #[serde(skip)]
    last_text: String,
    /// The provisional native session id from the latest `system/init` or
    /// `result`. An auth-failed attempt never commits it to the store.
    native_session_id: Option<String>,
    /// The newest main-loop message in that session, where a fork ending at
    /// this turn branches it (`--resume-session-at`).
    native_message_id: Option<String>,
    /// The in-flight assistant message id from the stream's `message_start` —
    /// deltas carry only a block `index`, so this is what keys them to the
    /// same `{mid}-{index}` part ids the final complete `assistant` event
    /// upserts.
    stream_mid: Option<String>,
    /// Per sub-agent (keyed by `parent_tool_use_id`), the in-flight message id of
    /// that sub-agent's stream — the child equivalent of `stream_mid`, so two
    /// concurrent sub-agents' deltas key to distinct child part ids.
    sub_stream_mid: std::collections::HashMap<String, String>,
    /// Content blocks already consumed from prior `assistant` events, keyed
    /// per message id (subagent events namespaced by `parent_tool_use_id`) —
    /// see the `assistant` arm for why this offset exists.
    assistant_blocks_seen: HashMap<String, usize>,
    /// Background sub-agents (and, in a spawned helper, background shell
    /// commands) started this turn that haven't reached their terminal
    /// `task_notification` yet, keyed by task_id.
    /// A `result` while entries remain is a segment boundary, not the end of
    /// the turn — the CLI auto-resumes with the task's report once it
    /// finishes, and ending the turn there would silently drop that whole
    /// continuation. The tool_use_id keeps the spawning part `running` (the
    /// async launch acknowledgement would otherwise complete it at launch and
    /// kill every running indicator while the task works).
    pending_tasks: HashMap<String, PendingTask>,
    /// Whether any background task ran this turn (stays true after completion)
    /// — gates the post-result grace wait for the auto-resume segment, which
    /// can trail the result even when every task already finished.
    saw_background_task: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PendingTask {
    tool_use_id: Option<String>,
}

/// The spawning `Task` tool_use id for a sub-agent event (`parent_tool_use_id`),
/// or `None` for a main-loop event. Claude Code tags every sub-agent
/// `stream_event`/`assistant`/`user` with this — and its value *is* the Task
/// part's WirePart id, so it directly names the spawn part the sub-agent's
/// transcript hangs under (no thread→part map needed, unlike Codex).
fn subagent_parent(event: &Value) -> Option<&str> {
    event.get("parent_tool_use_id").and_then(Value::as_str)
}

/// Route a sub-agent `assistant` message's content blocks into the spawning Task
/// part's `children` (ids namespaced by `parent` so concurrent sub-agents can't
/// collide). Mirrors the main-loop block handling minus the interactive-prompt /
/// bridge special-casing, which only applies to the main session. `start` is the
/// message-cumulative index of this event's first block: the CLI emits one
/// `assistant` event per content block (see the main-loop arm), so each event
/// continues the message where the last left off — the offset shifts the ids,
/// it does NOT skip elements of this event's (usually single-element) array.
fn apply_subagent_blocks(
    ctx: &mut TurnCtx,
    parent: &str,
    mid: &str,
    start: usize,
    blocks: &[Value],
) {
    for (n, block) in blocks.iter().enumerate() {
        let i = start + n;
        let ns = |id: &str| format!("{parent}:{id}");
        match block.get("type").and_then(Value::as_str) {
            Some("text") => {
                let text = block.get("text").and_then(Value::as_str).unwrap_or("");
                if !text.is_empty() {
                    ctx.upsert_child(parent, WirePart::text(ns(&format!("{mid}-{i}")), text));
                }
            }
            Some("thinking") => {
                // An empty text/thinking block (encrypted reasoning) must not
                // mint an invisible child part, nor blank one the deltas built.
                let text = block.get("thinking").and_then(Value::as_str).unwrap_or("");
                if !text.is_empty() {
                    ctx.upsert_child(parent, WirePart::reasoning(ns(&format!("{mid}-{i}")), text));
                }
            }
            Some("tool_use") => {
                let raw_id = block
                    .get("id")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("{mid}-{i}"));
                let name = block.get("name").and_then(Value::as_str).unwrap_or("");
                let input = block.get("input");
                ctx.upsert_child(
                    parent,
                    WirePart {
                        id: ns(&raw_id),
                        kind: "tool".into(),
                        text: None,
                        tool: Some(name.to_string()),
                        state: Some(WireToolState {
                            status: "running".into(),
                            input: input.map(normalize_input),
                            output: None,
                            error: None,
                            title: None,
                        }),
                        prompt: None,
                        phase: None,
                        children: Vec::new(),
                        orx: None,
                    },
                );
            }
            _ => {}
        }
    }
}

/// Fold one stream-json output object into the turn's transcript + `TurnState`.
/// Pure w.r.t. the store — touches only `ctx.assistant.parts` (via the TurnCtx
/// helpers) and `state` — so it is fixture-tested against `TurnCtx::test_stub()`.
/// Returns `true` when this event is the terminal `result` (the caller stops
/// the recv loop). Native-session-id application and flushing are the caller's
/// job, keeping this store-free.
fn apply_event(ctx: &mut TurnCtx, state: &mut TurnState, event: &Value) -> bool {
    let kind = event.get("type").and_then(Value::as_str);
    if matches!(kind, Some("user" | "assistant")) && subagent_parent(event).is_none() {
        if let Some(uuid) = event.get("uuid").and_then(Value::as_str) {
            state.native_message_id = Some(uuid.to_string());
        }
    }
    match kind {
        // Partial-message deltas (opt-in via --include-partial-messages): the
        // text/thinking streams token by token instead of landing as one block
        // when the complete `assistant` event arrives. Deltas build a part
        // under the same `{mid}-{index}` id that the assistant event upserts,
        // so the authoritative full text simply overwrites the accumulated
        // one (the `assistant` arm reconstructs the block index from a
        // running offset). That overwrite (and part ordering) leans on two stream-protocol
        // invariants: the stream's message id equals the assistant events',
        // and a block's `index` is its position in the message's content,
        // with blocks streamed in ascending order.
        Some("stream_event") => {
            // A subagent's nested stream carries `parent_tool_use_id` (the id of
            // the spawning Task tool_use — which is the Task part's own id). Its
            // deltas stream into that part's `children`; a main-loop delta (no
            // parent) streams into the top-level transcript as before.
            let parent = subagent_parent(event);
            let inner = event.get("event").unwrap_or(&Value::Null);
            match inner.get("type").and_then(Value::as_str) {
                Some("message_start") => {
                    // An interrupt kills the child before `assistant`; the model is known here.
                    if let Some(message) = inner.get("message") {
                        record_message(ctx, message);
                    }
                    // Sub-agent streams have their own message ids; namespace the
                    // stream mid per parent so a concurrent sub-agent's deltas
                    // don't collide with the main stream's.
                    if let Some(mid) = inner.pointer("/message/id").and_then(Value::as_str) {
                        match parent {
                            Some(p) => {
                                state.sub_stream_mid.insert(p.to_string(), mid.to_string());
                            }
                            None => {
                                ctx.mark_final_text(|_| false);
                                state.stream_mid = Some(mid.to_string());
                            }
                        }
                    }
                }
                Some("message_delta") if parent.is_none() => {
                    if inner.pointer("/delta/stop_reason").and_then(Value::as_str)
                        == Some("end_turn")
                        && state.pending_tasks.is_empty()
                    {
                        mark_stream_final(ctx, state);
                    }
                }
                Some("content_block_delta") => {
                    let mid = match parent {
                        Some(p) => state.sub_stream_mid.get(p).map(String::as_str),
                        None => state.stream_mid.as_deref(),
                    };
                    let (Some(mid), Some(index)) =
                        (mid, inner.get("index").and_then(Value::as_u64))
                    else {
                        return false;
                    };
                    let delta = inner.get("delta").unwrap_or(&Value::Null);
                    let (reasoning, field) = match delta.get("type").and_then(Value::as_str) {
                        Some("text_delta") => (false, "text"),
                        Some("thinking_delta") => (true, "thinking"),
                        _ => return false,
                    };
                    let Some(text) = delta.get(field).and_then(Value::as_str) else {
                        return false;
                    };
                    // An empty delta has nothing to append and must not mint a
                    // part: an empty part renders nothing but still breaks
                    // tool-run grouping in the UI. Encrypted-reasoning models
                    // (e.g. Fable) stream exactly this — every `thinking_delta`
                    // is empty, the payload rides in `signature_delta`. (The UI
                    // also skips invisible parts, for transcripts stored before
                    // this guard existed; both layers are required.)
                    if text.is_empty() {
                        return false;
                    }
                    state.had_activity = true;
                    match parent {
                        Some(p) => {
                            // Namespace the child id by parent so two sub-agents'
                            // block indices can't collide.
                            let id = format!("{p}:{mid}-{index}");
                            ctx.append_child_text(p, &id, text, || {
                                if reasoning {
                                    WirePart::reasoning(id.clone(), "")
                                } else {
                                    WirePart::text(id.clone(), "")
                                }
                            });
                        }
                        None => {
                            let id = format!("{mid}-{index}");
                            if !ctx.assistant.parts.iter().any(|p| p.id == id) {
                                ctx.upsert_part(if reasoning {
                                    WirePart::reasoning(id.clone(), "")
                                } else {
                                    WirePart::text(id.clone(), "")
                                });
                            }
                            ctx.append_part_text(&id, text);
                        }
                    }
                }
                _ => {}
            }
        }
        Some("system") => match event.get("subtype").and_then(Value::as_str) {
            Some("init") => {
                if let Some(sid) = event.get("session_id").and_then(Value::as_str) {
                    state.native_session_id = Some(sid.to_string());
                }
            }
            Some("task_started") => {
                if event.get("task_type").and_then(Value::as_str) == Some("local_agent") {
                    if let Some(id) = event.get("task_id").and_then(Value::as_str) {
                        let tool_use_id = event
                            .get("tool_use_id")
                            .and_then(Value::as_str)
                            .map(str::to_string);
                        state
                            .pending_tasks
                            .insert(id.to_string(), PendingTask { tool_use_id });
                        state.saw_background_task = true;
                    }
                }
            }
            // The task's real end: retire it and stamp the spawn part terminal
            // — the async-launch tool_result deliberately left it `running`.
            Some("task_notification") => {
                if let Some(id) = event.get("task_id").and_then(Value::as_str) {
                    let task = state.pending_tasks.remove(id);
                    if let Some(part) = task
                        .and_then(|task| task.tool_use_id)
                        .and_then(|tid| find_part_mut(&mut ctx.assistant.parts, &tid))
                    {
                        if let Some(part_state) = part.state.as_mut() {
                            if part_state.status == "running" {
                                let status = event.get("status").and_then(Value::as_str);
                                let ok = status == Some("completed");
                                part_state.status = if ok { "completed" } else { "error" }.into();
                                if !ok {
                                    // Give the failure a real message — the
                                    // spawn tool's own result was only the
                                    // launch acknowledgement.
                                    part_state.error = Some(
                                        event
                                            .get("summary")
                                            .and_then(Value::as_str)
                                            .unwrap_or("The background agent failed")
                                            .to_string(),
                                    );
                                }
                            }
                        }
                    }
                }
            }
            _ => {}
        },
        Some("assistant") => {
            if let Some(message) = event.get("message") {
                record_message(ctx, message);
            }
            if event
                .get("error")
                .or_else(|| event.pointer("/message/error"))
                .and_then(Value::as_str)
                == Some("authentication_failed")
            {
                state.auth_failed = true;
                state.turn_errored = true;
                return false;
            }
            if subagent_parent(event).is_none()
                && event.get("error").and_then(Value::as_str) == Some("rate_limit")
            {
                let detail = event
                    .pointer("/message/content")
                    .and_then(Value::as_array)
                    .map(|blocks| {
                        blocks
                            .iter()
                            .filter_map(|block| block.get("text").and_then(Value::as_str))
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                    .filter(|text| !text.is_empty())
                    .unwrap_or_else(|| "Claude Code usage limit reached".into());
                if let Some(reset_at) = event
                    .pointer("/api_error_params/rate_limit_info")
                    .and_then(rate_limit_reset_at)
                {
                    ctx.mark_usage_reset_at(reset_at);
                }
                state.usage_limited = true;
                state.turn_errored = true;
                ctx.mark_terminal_failure("claude_usage_limit", detail);
                return false;
            }
            let mid = event
                .pointer("/message/id")
                .and_then(Value::as_str)
                .unwrap_or("m")
                .to_string();
            let blocks = event
                .pointer("/message/content")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            // The CLI emits one `assistant` event per content block (a
            // single-element `content` array), so each event continues the
            // message where the last left off; a message's first event starts
            // at offset 0, so a single full-content array behaves the same.
            // The counter trusts the CLI to emit each block exactly once, in
            // order — the events carry no wire index to cross-check. A
            // subagent's events (parent_tool_use_id set) get their own
            // namespace so they can never advance the main message's offset.
            let parent = subagent_parent(event).map(str::to_string);
            let offset_key = match parent.as_deref() {
                Some(parent) => format!("{parent}:{mid}"),
                None => mid.clone(),
            };
            let offset = state
                .assistant_blocks_seen
                .get(&offset_key)
                .copied()
                .unwrap_or(0);
            // A sub-agent's message: route its blocks into the spawning Task
            // part's `children` (namespaced ids, same offset), never into the
            // top-level transcript, and skip prompt-card / usage handling (a
            // sub-agent drives neither the main interactive flow nor its meter).
            if let Some(parent) = parent.as_deref() {
                apply_subagent_blocks(ctx, parent, &mid, offset, &blocks);
                state
                    .assistant_blocks_seen
                    .insert(offset_key, offset + blocks.len());
                return false;
            }
            for (n, block) in blocks.iter().enumerate() {
                let i = offset + n;
                match block.get("type").and_then(Value::as_str) {
                    Some("text") => {
                        let text = block.get("text").and_then(Value::as_str).unwrap_or("");
                        if !text.trim().is_empty() {
                            state.last_text = text.to_string();
                        }
                        // Empty-block guard, same as the thinking arm below.
                        if !text.is_empty() {
                            state.had_activity = true;
                            ctx.upsert_part(WirePart::text(format!("{mid}-{i}"), text));
                        }
                    }
                    Some("thinking") => {
                        // An empty block (encrypted reasoning sends
                        // `thinking: ""` — the content is in `signature`) must
                        // not mint an invisible part that splits tool-run
                        // grouping, nor wipe text the deltas already built.
                        let text = block.get("thinking").and_then(Value::as_str).unwrap_or("");
                        if !text.is_empty() {
                            state.had_activity = true;
                            ctx.upsert_part(WirePart::reasoning(format!("{mid}-{i}"), text));
                        }
                    }
                    Some("tool_use") => {
                        state.had_activity = true;
                        let id = block
                            .get("id")
                            .and_then(Value::as_str)
                            .map_or_else(|| format!("{mid}-{i}"), str::to_string);
                        let name = block.get("name").and_then(Value::as_str).unwrap_or("");
                        let input = block.get("input");
                        // ExitPlanMode / AskUserQuestion surface as interactive
                        // prompt cards instead of plain tool rows, and the user's
                        // choice resumes the session. With the bridge active,
                        // BOTH cards come from the bridge instead (held,
                        // mid-turn-answerable). ExitPlanMode then renders NOTHING:
                        // the denial that carries the user's answer back would
                        // paint a spurious error row once the tool_result lands.
                        // The AskUserQuestion row marks where in the turn the
                        // dashboard shows its card, `perm_{id}…`.
                        if state.bridge_active && name == "ExitPlanMode" {
                            continue;
                        }
                        if let Some(prompt) = plan_prompt(name, input)
                            .or_else(|| question_prompt(name, input))
                            .filter(|_| !state.bridge_active)
                        {
                            state.saw_prompt = true;
                            ctx.upsert_part(WirePart::prompt(id, prompt));
                        } else {
                            // Preserve children: a Task tool_use re-sent after its
                            // sub-agent already streamed must not drop the nested
                            // transcript. (Plain tools have no children, so this is
                            // an ordinary upsert for them.)
                            ctx.upsert_part_preserving_children(WirePart {
                                id,
                                kind: "tool".into(),
                                text: None,
                                tool: Some(name.to_string()),
                                state: Some(WireToolState {
                                    status: "running".into(),
                                    input: input.map(normalize_input),
                                    output: None,
                                    error: None,
                                    title: None,
                                }),
                                prompt: None,
                                phase: None,
                                children: Vec::new(),
                                orx: None,
                            });
                        }
                    }
                    _ => {}
                }
            }
            // Advance by the content-array length, not a render count: a
            // bridge-suppressed ExitPlanMode/AskUserQuestion or an unknown
            // block type still occupies its position in the message.
            state
                .assistant_blocks_seen
                .insert(offset_key, offset + blocks.len());
            // Per-message usage gives live updates during multi-step turns; the
            // window arrives later on `result`, so report the token count only.
            // (Sub-agent messages returned early above, so their smaller counts
            // never reach — and never clobber — the main session's meter.)
            let usage = event.pointer("/message/usage");
            if let Some(used) = claude_used_tokens(usage) {
                state.had_activity |= used > 0;
                let cache_ttl_secs = claude_cache_ttl_secs(usage);
                let cache_warmed_at = (cache_ttl_secs.is_some() || claude_cache_touched(usage))
                    .then(crate::store::now_ms);
                state.cache_ttl_seen_this_turn |= cache_ttl_secs.is_some();
                state.cache_warmed_this_turn |= cache_warmed_at.is_some();
                ctx.report_usage(ContextUsage {
                    used_tokens: used,
                    context_window: None,
                    cache_ttl_secs,
                    cache_warmed_at,
                    ..Default::default()
                });
            }
        }
        Some("user") => {
            // The replay of a steer marks where the model read it.
            if let Some(text) = replayed_text(event).filter(|_| subagent_parent(event).is_none()) {
                if let Some(steer) = ctx.host.pending_steer_sent_as(&ctx.session_id, text) {
                    ctx.record_steer(&steer);
                }
                return false;
            }
            // Synthetic tool-result turns: complete the matching tool part. A
            // sub-agent's tool_result carries the bare `tool_use_id`; its part
            // lives in the spawning Task part's children under the namespaced id.
            let parent = subagent_parent(event);
            let blocks = event
                .pointer("/message/content")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            for block in &blocks {
                if block.get("type").and_then(Value::as_str) != Some("tool_result") {
                    continue;
                }
                state.had_activity = true;
                let Some(tool_id) = block.get("tool_use_id").and_then(Value::as_str) else {
                    continue;
                };
                let is_error = block
                    .get("is_error")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let text = block.get("content").map(result_text).unwrap_or_default();
                let part_id = match parent {
                    Some(p) => format!("{p}:{tool_id}"),
                    None => tool_id.to_string(),
                };
                // An async spawn's immediate acknowledgement ("Async agent
                // launched…") is not the call's real end — the agent is still
                // running, and completing the part here would kill every
                // running indicator for it. It's internal metadata, not a
                // report, so it isn't stored either; the terminal
                // task_notification stamps the part. (Sync spawns are never
                // pending here: their task_notification precedes this result.)
                let launch_ack = parent.is_none()
                    && !is_error
                    && state
                        .pending_tasks
                        .values()
                        .any(|task| task.tool_use_id.as_deref() == Some(part_id.as_str()));
                if launch_ack {
                    continue;
                }
                if let Some(part) = find_part_mut(&mut ctx.assistant.parts, &part_id) {
                    if let Some(state) = part.state.as_mut() {
                        state.status = if is_error { "error" } else { "completed" }.into();
                        if is_error {
                            state.error = Some(text.clone());
                        } else {
                            state.output = Some(text.clone());
                        }
                    }
                }
            }
        }
        Some("rate_limit_event") => {
            let info = &event["rate_limit_info"];
            if info["status"] == "rejected" {
                if let Some(reset_at) = rate_limit_reset_at(info) {
                    ctx.mark_usage_reset_at(reset_at);
                }
            }
            crate::local::usage::observed(&ctx.host, &ctx.harness, ctx.profile.as_deref());
        }
        Some("result") => {
            if let Some(scope) = event.get("session_id").and_then(Value::as_str) {
                let samples = claude_result_usage_samples(event);
                ctx.record_native_aggregate(
                    &format!("claude-{}:", ctx.attempt_count_for_usage()),
                    scope,
                    &samples,
                );
            }
            state.saw_result = true;
            // Resume mints a fresh session id per turn — track the latest.
            if let Some(sid) = event.get("session_id").and_then(Value::as_str) {
                state.native_session_id = Some(sid.to_string());
            }
            // We deliberately do NOT turn `permission_denials` into approve-me
            // cards. Headless has no interactive approval, and of the modes we
            // offer, only Plan produces denials — and those are *expected*
            // (read-only by design). Surfacing an "Allow" that re-ran the turn
            // under bypass would silently defeat plan mode. The model already
            // narrates the block in text; the recourse is approving the plan
            // (the ExitPlanMode card), which leaves plan mode. Auto/Bypass never
            // deny in the first place.
            //
            // A plan pause is NOT a failure: the CLI records the blocked tools
            // in `permission_denials` but still reports `subtype: "success"` /
            // `is_error: false`. So drive the error path off the result status
            // alone — a genuine failure is still surfaced.
            let subtype = event.get("subtype").and_then(Value::as_str).unwrap_or("");
            let is_error = event
                .get("is_error")
                .and_then(Value::as_bool)
                .unwrap_or(subtype != "success");
            if is_error {
                state.turn_errored = true;
                if !state.auth_failed && !state.usage_limited {
                    let detail = event
                        .get("result")
                        .and_then(Value::as_str)
                        .unwrap_or(subtype)
                        .to_string();
                    if is_transient_api_error(event, &detail) {
                        let detail = detail.trim();
                        ctx.assistant.parts.retain(|part| {
                            part.kind != "text"
                                || part
                                    .text
                                    .as_deref()
                                    .is_none_or(|text| text.trim() != detail)
                        });
                        let mut part = WirePart::tool(
                            format!("api-error-{}", ctx.assistant.parts.len()),
                            "api_error",
                            "error",
                            Some(detail.to_string()),
                        );
                        if let Some(state) = part.state.as_mut() {
                            state.title = Some("Temporary API error".into());
                        }
                        ctx.assistant.parts.push(part);
                    } else {
                        ctx.push_error(format!("claude: {detail}"));
                    }
                }
            }
            state.had_activity |=
                report_result_usage(ctx, state, event).is_some_and(|used| used > 0);
            if !state.pending_tasks.is_empty() {
                return false;
            }
            if !is_error {
                mark_stream_final(ctx, state);
            }
            return true;
        }
        _ => {}
    }
    false
}

/// When the limit a `rate_limit_info` names resets, in epoch ms; Claude Code gives seconds. None
/// for a limit on one model, which leaves the account's other models working.
fn rate_limit_reset_at(info: &Value) -> Option<i64> {
    if matches!(
        info["rateLimitType"].as_str(),
        Some("seven_day_opus" | "seven_day_sonnet")
    ) {
        return None;
    }
    info.get("resetsAt")?.as_i64()?.checked_mul(1000)
}

fn is_transient_api_error(event: &Value, detail: &str) -> bool {
    let api_failure = event.get("terminal_reason").and_then(Value::as_str) == Some("api_error")
        || detail.trim_start().starts_with("API Error:");
    let detail = detail.to_ascii_lowercase();
    api_failure
        && [
            "connection to the api was lost",
            "connection dropped",
            "enotfound",
            "eai_again",
            "econnreset",
            "etimedout",
            "socket hang up",
        ]
        .iter()
        .any(|marker| detail.contains(marker))
}

fn mark_stream_final(ctx: &mut TurnCtx, state: &TurnState) {
    if let Some(mid) = state.stream_mid.as_deref() {
        let prefix = format!("{mid}-");
        ctx.mark_final_text(|part| part.id.starts_with(&prefix));
    }
}

/// One native message's model and usage snapshot, recorded even when only one is reported.
fn record_message(ctx: &TurnCtx, message: &Value) {
    let (Some(id), model, usage) = (
        message.get("id").and_then(Value::as_str),
        message.get("model").and_then(Value::as_str),
        message.get("usage"),
    ) else {
        return;
    };
    if model.is_none() && usage.is_none() {
        return;
    }
    let field = |key| {
        usage
            .and_then(|usage| usage.get(key))
            .and_then(Value::as_u64)
    };
    ctx.record_native_usage(
        &format!("claude-{}:{id}", ctx.attempt_count_for_usage()),
        model,
        None,
        crate::store::TokenUsage {
            input_tokens: field("input_tokens")
                .and_then(|input| input.checked_add(field("cache_read_input_tokens")?))
                .and_then(|input| input.checked_add(field("cache_creation_input_tokens")?)),
            // Assistant output is a partial subtotal; terminal modelUsage includes reasoning.
            output_tokens: field("output_tokens"),
            cache_read_tokens: field("cache_read_input_tokens"),
            cache_write_tokens: field("cache_creation_input_tokens"),
            reasoning_tokens: None,
        },
        None,
    );
}

/// Per model: its running totals for the process, and what Claude Code says they cost.
fn claude_result_usage_samples(
    event: &Value,
) -> Vec<(
    String,
    Option<String>,
    crate::store::TokenUsage,
    Option<crate::store::Cost>,
)> {
    event
        .get("modelUsage")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(|models| models.iter())
        .map(|(model, usage)| {
            let field = |name| usage.get(name).and_then(Value::as_u64);
            (
                model.clone(),
                usage
                    .get("provider")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                crate::store::TokenUsage {
                    input_tokens: field("inputTokens")
                        .and_then(|input| input.checked_add(field("cacheReadInputTokens")?))
                        .and_then(|input| input.checked_add(field("cacheCreationInputTokens")?)),
                    output_tokens: field("outputTokens"),
                    cache_read_tokens: field("cacheReadInputTokens"),
                    cache_write_tokens: field("cacheCreationInputTokens"),
                    reasoning_tokens: field("thinkingTokens"),
                },
                usage
                    .get("costUSD")
                    .and_then(Value::as_f64)
                    .and_then(|dollars| crate::store::Cost::of(dollars, "USD")),
            )
        })
        .collect()
}

/// Sum the four token buckets of a Claude `usage` object into the context-window
/// occupancy of that request (input + cache read + cache write + output).
/// Returns `None` when the object is absent or carries none of the fields.
fn claude_used_tokens(usage: Option<&Value>) -> Option<u64> {
    let usage = usage?;
    let field = |name: &str| usage.get(name).and_then(Value::as_u64);
    let keys = [
        "input_tokens",
        "cache_creation_input_tokens",
        "cache_read_input_tokens",
        "output_tokens",
    ];
    if keys.iter().all(|k| field(k).is_none()) {
        return None;
    }
    Some(keys.iter().filter_map(|k| field(k)).sum())
}

/// The lifetime of the cache this request wrote, read off the API's per-TTL
/// write buckets; `None` for a request that only read the cache.
fn claude_cache_ttl_secs(usage: Option<&Value>) -> Option<u64> {
    let written = |bucket: &str| {
        usage
            .and_then(|usage| usage.pointer(&format!("/cache_creation/{bucket}")))
            .and_then(Value::as_u64)
            .is_some_and(|tokens| tokens > 0)
    };
    // The shorter bucket wins: that part of the prompt goes cold first.
    if written("ephemeral_5m_input_tokens") {
        Some(5 * 60)
    } else if written("ephemeral_1h_input_tokens") {
        Some(60 * 60)
    } else {
        None
    }
}

/// Whether this request wrote or read the prompt cache, resetting its TTL.
fn claude_cache_touched(usage: Option<&Value>) -> bool {
    ["cache_creation_input_tokens", "cache_read_input_tokens"]
        .into_iter()
        .any(|key| {
            usage
                .and_then(|u| u.get(key))
                .and_then(Value::as_u64)
                .is_some_and(|tokens| tokens > 0)
        })
}

/// Fold the terminal `result` event's usage into the meter: `modelUsage` reports
/// the context window (keyed by model id — pick the turn's model, else the
/// largest entry, so subagent models don't win); occupancy comes from the
/// `assistant` usage already captured this turn, else the last
/// `usage.iterations[]` entry, else the top-level `usage` aggregate.
fn report_result_usage(ctx: &mut TurnCtx, state: &TurnState, event: &Value) -> Option<u64> {
    let model_usage = event.get("modelUsage").and_then(Value::as_object);
    let entry = model_usage.and_then(|map| {
        map.get(ctx.model.as_deref().unwrap_or_default())
            .or_else(|| {
                map.values().max_by_key(|v| {
                    v.get("inputTokens").and_then(Value::as_u64).unwrap_or(0)
                        + v.get("outputTokens").and_then(Value::as_u64).unwrap_or(0)
                        + v.get("cacheReadInputTokens")
                            .and_then(Value::as_u64)
                            .unwrap_or(0)
                        + v.get("cacheCreationInputTokens")
                            .and_then(Value::as_u64)
                            .unwrap_or(0)
                })
            })
    });
    let context_window = entry
        .and_then(|e| e.get("contextWindow"))
        .and_then(Value::as_u64);
    // Prefer usage already captured from an `assistant` event; else fall back to
    // the LAST iteration (the aggregate overstates a multi-iteration context).
    let last_usage = event
        .pointer("/usage/iterations")
        .and_then(Value::as_array)
        .and_then(|it| it.last())
        .filter(|last| claude_used_tokens(Some(last)).is_some())
        .or_else(|| event.get("usage"));
    let event_used = last_usage.and_then(|usage| claude_used_tokens(Some(usage)));
    let used = ctx
        .context_usage
        .as_ref()
        .map(|u| u.used_tokens)
        .or(event_used);
    if let Some(used) = used {
        let result_ttl = event_used.and_then(|_| claude_cache_ttl_secs(last_usage));
        let cache_ttl_secs = (!state.cache_ttl_seen_this_turn)
            .then_some(result_ttl)
            .flatten();
        let cache_warmed_at = (!state.cache_warmed_this_turn
            && event_used.is_some()
            && (result_ttl.is_some() || claude_cache_touched(last_usage)))
        .then(crate::store::now_ms);
        ctx.report_usage(ContextUsage {
            used_tokens: used,
            context_window,
            cache_ttl_secs,
            cache_warmed_at,
            ..Default::default()
        });
    }
    event_used
}

fn commit_attempt_session(ctx: &mut TurnCtx, state: &TurnState) {
    if !state.auth_failed || state.had_activity {
        if let Some(sid) = state.native_session_id.as_deref() {
            ctx.set_native_session_id(sid);
        }
        if state.native_message_id.is_some() {
            ctx.native_message_id = state.native_message_id.clone();
        }
    }
}

/// The reasoning-level → `--effort` value the spawn config carries. Split out so
/// the harness and the host agree on exactly what the child was launched with.
fn spawn_config(ctx: &TurnCtx, native_store: NativeStore) -> SpawnConfig {
    SpawnConfig {
        permission_mode: ctx.permission_mode,
        effort: claude_effort(ctx.reasoning_level.as_deref()).map(str::to_string),
        model: ctx.model.clone(),
        native_store,
        profile: ctx.profile.clone(),
        alphaxiv_signed_in: crate::alphaxiv::signed_in(),
        // A failed bridge setup must respawn next turn rather than reuse a child without input.
        bridge_active: uses_permission_bridge(ctx.permission_mode) && ctx.host.up_port().is_some(),
        bin: find_claude(),
    }
}

/// Deadline for a turn's first sign of life — any stdout line at all, echo or
/// pre-echo. A healthy child (resident or freshly spawned, `--resume`
/// rehydration included) emits its per-turn `system`/`init` within seconds of
/// a message; TOTAL silence this long means a wedged child (seen live: a
/// resident child stuck in an expired-OAuth refresh). From the first line on,
/// waits get the shared [`super::TURN_WATCHDOG`] instead (a long-running tool
/// or an API backoff burst emits nothing for minutes, legitimately).
const FIRST_EVENT_TIMEOUT: Duration = Duration::from_secs(120);

/// How long after a `result` to wait for the CLI's background-task auto-resume
/// segment before declaring the turn over. The continuation is queued locally
/// by the CLI, so it arrives within milliseconds when it exists at all.
const BACKGROUND_RESUME_GRACE: Duration = Duration::from_secs(3);

/// How far a Claude turn has got, saved with each checkpoint for a successor to go on from.
/// Stored with the turn, so its fields only grow.
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Progress {
    turn: TurnState,
    saw_user_echo: bool,
    saw_event: bool,
    folds_before_echo: bool,
    /// The prompt, until Claude echoes it back.
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt: Option<String>,
    /// The turn's result is applied; only a segment already under way can extend it.
    finishing: bool,
    /// Steers written to the child that it may not have read yet.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    steers: Vec<crate::local::chat::SteerMessage>,
}

/// Commits the transcript with a checkpoint at `applied`.
fn checkpoint(
    ctx: &mut TurnCtx,
    keeper: &crate::keep::KeptHandle,
    applied: u64,
    progress: &Progress,
) {
    if let Err(error) = ctx.flush_at(keeper, applied, progress) {
        eprintln!("orx up: could not save turn {}: {error:#}", ctx.turn_id);
    }
}

async fn run_attempt(ctx: &mut TurnCtx, spec: SpawnSpec) -> Result<(TurnState, u64)> {
    let resume = ctx.resume.take();
    let resumed_alone = ctx.continuation;
    let forking = spec.fork_at.is_some();
    let (route, mut rx, progress) = match resume {
        Some(resume) => {
            let mut progress: Progress = serde_json::from_value(resume.state).map_err(|error| {
                anyhow!("Claude Code's checkpoint for this turn is unreadable: {error}")
            })?;
            progress.turn.last_text = ctx
                .assistant
                .parts
                .iter()
                .rev()
                .filter(|part| part.kind == "text")
                .find_map(|part| part.text.clone().filter(|text| !text.trim().is_empty()))
                .unwrap_or_default();
            let (route, rx) = ctx
                .host
                .claude
                .resume_turn(&ctx.session_id, &resume.keep_id)
                .await
                .ok_or_else(|| anyhow!("Claude Code stopped before this turn could resume"))?;
            let sent = std::mem::take(&mut progress.steers);
            match ctx.host.hold_steers(&ctx.session_id, sent) {
                Ok(held) => progress.steers = held,
                // They run as queued messages instead.
                Err(error) => eprintln!(
                    "orx up: could not hold the steers turn {} sent before the restart: {error:#}",
                    ctx.turn_id
                ),
            }
            route.client().hold_steers(&progress.steers);
            (route, rx, Some(progress))
        }
        None if resumed_alone => {
            let (route, rx) = ctx
                .host
                .claude
                .take_continuation(&ctx.session_id)
                .await
                .ok_or_else(|| {
                    anyhow!("Claude Code stopped before what it wrote on its own could be recorded")
                })?;
            (route, rx, None)
        }
        None => loop {
            // Outside the retry budget: the check's own timeout bounds it.
            let settling = std::time::Instant::now();
            ctx.host.claude.settle_auth(&spec).await;
            if let Some(started) = ctx.orx_retry_started.as_mut() {
                *started += settling.elapsed();
            }
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            let acquire = ctx.host.claude.acquire_turn(spec.clone(), tx);
            let result = match ctx.orx_retry_remaining() {
                Some(remaining) => tokio::time::timeout(remaining, acquire)
                    .await
                    .map_err(|_| anyhow!("Claude Code setup exceeded the ORX retry budget"))?,
                None => acquire.await,
            };
            match result {
                Ok(route) => {
                    ctx.clear_retry_status();
                    break (route, rx, None);
                }
                Err(error) => {
                    ctx.host.claude.kill_session(&ctx.session_id).await;
                    let signed_out = error.downcast_ref::<super::SignedOut>().is_some();
                    let refused = error.downcast_ref::<RootBypassUnconfirmed>().is_some();
                    let retry = (!signed_out && !refused)
                        .then(|| ctx.schedule_orx_retry(None))
                        .flatten();
                    let Some((retry_number, delay)) = retry else {
                        let kind = if signed_out {
                            "claude_signed_out"
                        } else {
                            "claude_setup"
                        };
                        ctx.mark_setup_failure(kind, &error);
                        return Err(error);
                    };
                    eprintln!(
                        "orx up: Claude Code setup for turn {} failed, retrying: {error:#}",
                        ctx.turn_id
                    );
                    ctx.show_retry_status(
                        "orx",
                        "Restarting Claude Code",
                        retry_number as i64 + 1,
                        Some(ORX_MAX_ATTEMPTS as i64),
                        Some(crate::store::now_ms() + delay.as_millis() as i64),
                    );
                    tokio::time::sleep(delay).await;
                }
            }
        },
    };
    let client = route.client();
    let keeper = client.keeper();
    let mut applied = route.start();
    let auth_generation = client.auth_generation();
    let resumed = progress.is_some();
    let mut progress = progress.unwrap_or_else(|| Progress {
        turn: TurnState {
            bridge_active: client.config().bridge_active,
            ..Default::default()
        },
        // A continuation has no prompt: everything the child writes is the turn.
        saw_user_echo: resumed_alone,
        // On a child that has served a turn, a segment it starts on its own before
        // the prompt's echo, held or not, is folded in; its `result` ends nothing.
        folds_before_echo: route.served() && !resumed_alone,
        prompt: (!resumed_alone).then(|| ctx.text.clone()),
        ..Default::default()
    });
    if let Some(execution) = ctx.usage_execution_id().filter(|_| !resumed) {
        crate::store::Store::open()?.begin_native_usage_attempt(
            execution,
            &format!("claude-{}:", ctx.attempt_count_for_usage()),
            "claude-code",
            ctx.native_session_id.as_deref(),
        )?;
    }
    if !resumed && !resumed_alone {
        ctx.persist_delivery(DeliveryState::Unknown)?;
        if let Err(e) = client.send_user_message(&ctx.text).await {
            ctx.host.claude.kill_session(&ctx.session_id).await;
            let log = crate::store::data_dir().join("agent-claude.log");
            if forking {
                return Err(abandon_fork(ctx, &spec, &log));
            }
            return Err(anyhow!(
                "claude stdin write failed: {e}; see {}",
                log.display()
            ));
        }
        // A successor waits for the prompt's echo instead of sending it again.
        checkpoint(ctx, keeper, applied, &progress);
    }

    // Absolute, so steering can't push it back: a wedged child that the user
    // keeps typing at must still trip the detector.
    let mut deadline = tokio::time::Instant::now()
        + if progress.saw_event {
            super::TURN_WATCHDOG
        } else {
            FIRST_EVENT_TIMEOUT
        };
    // An event received during the post-result grace wait below, replayed at
    // the top of the next iteration.
    let mut queued: Option<TurnEvent> = None;
    loop {
        if progress.finishing {
            // The turn goes on only into another segment's `init`: one
            // already waiting (a second held segment) or, after background
            // sub-agents, the report the CLI queues as a fresh segment
            // right after the result. A quiet window means the report was
            // already delivered in this segment; a failed turn has nothing
            // to resume. Task updates before that `init` are applied, and
            // a closed child just ends the finished turn. The route ends
            // only once nothing more is queued for it, so a segment that
            // starts as the turn ends is held for another turn, not lost.
            let grace = progress.turn.saw_background_task && !progress.turn.turn_errored;
            if grace {
                checkpoint(ctx, keeper, applied, &progress);
            }
            let until = tokio::time::Instant::now()
                + if grace {
                    BACKGROUND_RESUME_GRACE
                } else {
                    Duration::ZERO
                };
            let next_segment = loop {
                let event = match tokio::time::timeout_at(until, rx.recv()).await {
                    Ok(event) => event,
                    Err(_) => {
                        // What the turn applied is durable before the reader takes over.
                        checkpoint(ctx, keeper, applied, &progress);
                        route.end(&mut rx)
                    }
                };
                match event {
                    Some(TurnEvent::Line(line, offset)) if starts_segment(&line) => {
                        break Some(TurnEvent::Line(line, offset))
                    }
                    Some(TurnEvent::Line(line, offset)) => {
                        apply_event(ctx, &mut progress.turn, &line);
                        applied = offset;
                    }
                    Some(TurnEvent::Closed) => {
                        ctx.host.claude.kill_session(&ctx.session_id).await;
                        break None;
                    }
                    None => break None,
                }
            };
            let Some(init) = next_segment else {
                break;
            };
            progress.finishing = false;
            queued = Some(init);
        }
        // A continuation stashed by the grace wait replays without waiting.
        // Otherwise `steering` is borrowed out of `ctx` so the borrow ends with
        // the select — the steer arm's handler needs `&mut ctx`.
        let waited = match queued.take() {
            Some(event) => Waited::Event(Ok(Some(event))),
            None => {
                let flush_due = ctx.flush_due();
                let steering = &mut ctx.steering;
                tokio::select! {
                    event = tokio::time::timeout_at(deadline, rx.recv()) => Waited::Event(event),
                    steer = super::next_steer(steering) => Waited::Steer(steer),
                    _ = flush_due => Waited::Flush,
                }
            }
        };
        let event = match waited {
            Waited::Flush => {
                checkpoint(ctx, keeper, applied, &progress);
                continue;
            }
            Waited::Steer(steer) => {
                // Released steers already run as queued messages. The child
                // replays one when the model reads it, which records it; a
                // failed write means the child is gone and the turn errors out.
                // Checkpointed before the write, so a hand-off that cuts it short
                // leaves the successor holding the steer, released if never read.
                if ctx.host.steer_pending(&ctx.session_id, &steer.id) {
                    let host = ctx.host.clone();
                    progress
                        .steers
                        .retain(|sent| host.steer_pending(&ctx.session_id, &sent.id));
                    progress.steers.push(steer.clone());
                    checkpoint(ctx, keeper, applied, &progress);
                    if client.send_steer(&steer).await.is_err() {
                        ctx.host.release_steer(&ctx.session_id, &steer.id);
                        progress.steers.retain(|sent| sent.id != steer.id);
                    }
                }
                continue;
            }
            Waited::Event(Ok(event)) => {
                deadline = tokio::time::Instant::now() + super::TURN_WATCHDOG;
                event
            }
            // Card think-time is unbounded by design: re-arm, or an elapsed
            // absolute deadline would spin this arm instead of waiting.
            Waited::Event(Err(_)) if ctx.host.has_pending_permission(&ctx.session_id) => {
                deadline = tokio::time::Instant::now()
                    + if progress.saw_event {
                        super::TURN_WATCHDOG
                    } else {
                        FIRST_EVENT_TIMEOUT
                    };
                continue;
            }
            Waited::Event(Err(_)) => {
                commit_attempt_session(ctx, &progress.turn);
                ctx.host.claude.interrupt_session(&ctx.session_id).await;
                let _ = ctx.flush();
                let (what, hint) = if progress.saw_event {
                    (
                        format!(
                            "went quiet for {} minutes",
                            super::TURN_WATCHDOG.as_secs() / 60
                        ),
                        "",
                    )
                } else {
                    (
                        format!("produced no output for {}s", FIRST_EVENT_TIMEOUT.as_secs()),
                        " (check Claude Code in Agents settings)",
                    )
                };
                return Err(anyhow!(
                    "claude {what} — killed the wedged child{hint}. Sending another message \
                     resumes the session; see {}",
                    crate::store::data_dir().join("agent-claude.log").display()
                ));
            }
        };
        let Some(event) = event else {
            break;
        };
        match event {
            TurnEvent::Line(value, offset) => {
                let prompt = progress.prompt.as_deref().unwrap_or_default();
                let (belongs, accepted_now) =
                    observe_turn_boundary(&value, prompt, &mut progress.saw_user_echo);
                if accepted_now {
                    progress.prompt = None;
                    ctx.mark_delivery(DeliveryState::Accepted);
                }
                if accepted_now && progress.folds_before_echo {
                    // A folded segment's failure was its own; the prompt's result decides this turn.
                    progress.turn.turn_errored = false;
                    progress.turn.usage_limited = false;
                    progress.turn.auth_failed = false;
                    ctx.terminal_error = None;
                }
                let folded = progress.folds_before_echo && !accepted_now;
                progress.saw_event = true;
                applied = offset;
                if !belongs && !folded {
                    if starts_segment(&value) {
                        if let Some(sid) = value.get("session_id").and_then(Value::as_str) {
                            progress.turn.native_session_id = Some(sid.to_string());
                        }
                    }
                    continue;
                }
                progress.finishing =
                    apply_event(ctx, &mut progress.turn, &value) && progress.saw_user_echo;
                if progress.turn.had_activity {
                    commit_attempt_session(ctx, &progress.turn);
                }
                // A card answered before a restart is not posted again to set this anew.
                progress.turn.saw_prompt |= ctx.host.bridge_prompted(&ctx.session_id);
                ctx.maybe_flush_at(keeper, applied, &progress);
            }
            TurnEvent::Closed => {
                commit_attempt_session(ctx, &progress.turn);
                ctx.host.claude.kill_session(&ctx.session_id).await;
                let _ = ctx.flush();
                let log = crate::store::data_dir().join("agent-claude.log");
                if forking && !progress.saw_user_echo {
                    return Err(abandon_fork(ctx, &spec, &log));
                }
                return Err(anyhow!("claude exited mid-turn; see {}", log.display()));
            }
        }
    }

    let state = progress.turn;
    if !state.saw_result {
        commit_attempt_session(ctx, &state);
        ctx.host.claude.kill_session(&ctx.session_id).await;
        let _ = ctx.flush();
        return Err(anyhow!(
            "claude ended the turn without a result; see {}",
            crate::store::data_dir().join("agent-claude.log").display()
        ));
    }

    if state.auth_failed && !progress.saw_user_echo {
        ctx.mark_delivery(DeliveryState::Rejected);
    }
    commit_attempt_session(ctx, &state);
    if !state.turn_errored {
        report_compact_at(ctx, client).await;
    }
    Ok((state, auth_generation))
}

/// Where the resident child compacts on its own, asked after each turn so it
/// follows a model switch. Best effort: the next turn asks again.
async fn report_compact_at(ctx: &mut TurnCtx, client: &crate::local::claude::ClaudeClient) {
    let request = client.control_request(json!({ "subtype": "get_context_usage" }));
    let Ok(Ok(Ok(context))) = tokio::time::timeout(Duration::from_secs(2), request).await else {
        return;
    };
    if let Some(compact_at) = compact_at(&context) {
        ctx.report_compact_at(compact_at);
    }
}

/// Where auto-compact fires, `Some(None)` when it is off; None when the answer can't say.
fn compact_at(context: &Value) -> Option<Option<u64>> {
    let enabled = context.get("isAutoCompactEnabled")?.as_bool()?;
    Some(
        enabled
            .then(|| context.get("autoCompactThreshold")?.as_u64())
            .flatten(),
    )
}

/// A child that dies before echoing the prompt never read it, so the turn can
/// be retried; it retries from a new session the handoff fills with the
/// branch, since the CLI may not take the branch point again (an unknown
/// message, or `--resume-session-at` gone from a newer release).
fn abandon_fork(ctx: &mut TurnCtx, spec: &SpawnSpec, log: &Path) -> crate::error::Error {
    eprintln!(
        "orx up: Claude could not branch session={} native={:?} at={:?}",
        ctx.session_id, spec.resume, spec.fork_at
    );
    ctx.mark_delivery(DeliveryState::Rejected);
    ctx.native_session_id = None;
    ctx.native_fork_at = None;
    let cleared = crate::store::Store::open()
        .and_then(|store| store.set_chat_session_native_id(&ctx.session_id, None));
    match cleared {
        Ok(()) => anyhow!(
            "Claude Code could not resume this branch from its saved session. Retry to start \
             a new Claude session from this branch's conversation; Claude's error is in {}",
            log.display()
        ),
        Err(error) => anyhow!(
            "Claude Code could not resume this branch, and orx could not set its saved \
             session aside: {error}"
        ),
    }
}

async fn run_turn(ctx: &mut TurnCtx) -> Result<()> {
    let project = ctx.project.clone();
    let session_id = ctx.session_id.clone();
    // The modular orx skills land in the harness's session-skills dir, fresh,
    // for this session's agent to auto-load — source of truth is the trait. Run
    // per turn (worktree + skills refresh); the resident child re-reads the
    // playbook only on respawn, same tradeoff as codex (see opencode.rs's
    // playbook-freshness comment).
    let skills_dir = ClaudeCode.session_skills_dir();
    let (repo, playbook) =
        tokio::task::spawn_blocking(move || ensure_playbook(&project, &session_id, skills_dir))
            .await
            .map_err(|e| anyhow!("playbook task failed: {e}"))??;

    let plan_mode = ctx.permission_mode == Some(PermissionMode::Plan);
    // Clear any bridge-card flag a previous aborted turn left behind so it can't
    // suppress this turn's fallback.
    let _ = ctx.host.take_bridge_prompted(&ctx.session_id);
    // Sweep zombie HELD cards (native_id) a crashed/restarted process left
    // unresolved: they can never be answered again, and once this turn makes the
    // session busy one could capture the composer's typed-text routing. End-turn
    // cards are deliberately left alone — they resume via --resume. A resumed
    // turn's held cards are still live: their requests are posted again.
    if ctx.resume.is_none() {
        let _ = ctx.host.resolve_stale_prompts(&ctx.session_id, true);
    }

    let native_session = match ctx.native_session_id.clone() {
        Some(id) => tokio::task::spawn_blocking(move || native_store::claude_session(&id))
            .await
            .map_err(|error| anyhow!("Claude session lookup failed: {error}"))??,
        None => None,
    };
    let native_session = native_session
        .filter(|session| ctx.profile.is_none() || session.store == NativeStore::Isolated);
    let native_store = native_session
        .as_ref()
        .map(|session| session.store)
        .unwrap_or(NativeStore::Isolated);
    let resume = ctx
        .native_session_id
        .clone()
        .filter(|_| native_session.is_some());
    let fork_at = ctx.native_fork_at.clone().filter(|_| resume.is_some());
    if ctx.native_session_id.is_some() && resume.is_none() && ctx.resume.is_none() {
        if let Some(recovery) = super::native_recovery_context(ctx, "Claude Code")? {
            ctx.text = format!("{recovery}\n\n{}", ctx.text);
        }
    }
    let base_spec = SpawnSpec {
        chat: ctx.host.clone(),
        session_id: ctx.session_id.clone(),
        repo,
        playbook,
        resume: resume.clone(),
        fork_at,
        config: spawn_config(ctx, native_store),
    };
    let mut retry_count = 0;
    let mut state;
    let mut signed_out = false;
    loop {
        // Always resume from the last known-good session id. An auth-failed
        // process can emit a synthetic init id that has no persisted history.
        let mut spec = base_spec.clone();
        spec.resume = resume.clone();
        let (attempt, failed_generation) = run_attempt(ctx, spec).await?;
        if !attempt.auth_failed {
            state = attempt;
            break;
        }
        if ctx.profile.is_some() {
            signed_out = true;
            ctx.push_error(
                "Claude Code is signed out of this account. Sign in to it again, then retry this message."
                    .to_string(),
            );
            state = attempt;
            break;
        }

        let auth = if retry_count == 0 {
            ctx.host
                .claude
                .recover_auth_failure(&ctx.session_id, failed_generation)
                .await
        } else {
            ctx.host
                .claude
                .reject_auth_generation(&ctx.session_id, failed_generation)
                .await
        };
        let snapshot = ctx.host.claude.auth_snapshot();
        if ctx.host.claude.claim_auth_announcement(snapshot.generation) {
            ctx.host.emit_event(
                "harness.auth",
                serde_json::json!({ "harness": "claude-code", "authState": snapshot.state }),
            );
        }
        if auth == HarnessAuthState::Ready
            && !attempt.had_activity
            && retry_count == 0
            && ctx.delivery_state() == crate::local::chat::DeliveryState::Rejected
        {
            retry_count += 1;
            let Some((retry_number, delay)) = ctx.schedule_orx_retry(None) else {
                state = attempt;
                ctx.mark_terminal_failure(
                    "claude_auth",
                    "Claude Code authentication recovery exhausted the ORX retry budget",
                );
                break;
            };
            ctx.show_retry_status(
                "orx",
                "Claude Code authentication recovered",
                retry_number as i64 + 1,
                Some(ORX_MAX_ATTEMPTS as i64),
                Some(crate::store::now_ms() + delay.as_millis() as i64),
            );
            tokio::time::sleep(delay).await;
            continue;
        }

        signed_out = login_eligible_state(
            snapshot.state,
            snapshot.method,
            snapshot.provider.as_deref(),
            snapshot.credential_conflict,
        );
        let detail = match auth {
            HarnessAuthState::NeedsLogin if signed_out => {
                "Claude Code is signed out. Sign in with `claude auth login`, then retry this message."
            }
            HarnessAuthState::NeedsLogin => {
                "Claude Code authentication needs attention. Check `claude auth status`, then retry this message."
            }
            HarnessAuthState::Unknown => {
                "Claude Code authentication could not be verified. Run `claude auth status`, then re-check the agent."
            }
            _ => "Claude Code authentication failed. Re-check the agent, then retry this message.",
        };
        ctx.push_error(detail.to_string());
        state = attempt;
        break;
    }

    // The model sometimes ends a plan-mode turn with its plan as plain text and
    // no ExitPlanMode call. Headless leaves no way out of plan mode then — only
    // a plan-card answer switches the resume mode, so a chat "yes" would resume
    // still read-only. Synthesize a card from the final text so approval always
    // has a handle. A plan/permission card the bridge surfaced mid-turn counts
    // as "saw a prompt" (e.g. keep-planning continued this same turn); a mid-turn
    // *question* deliberately does not — its answer is no exit recourse, and the
    // turn may still end with a texty plan.
    let saw_prompt = state.saw_prompt || ctx.host.take_bridge_prompted(&ctx.session_id);
    if should_synthesize_plan(plan_mode, saw_prompt, state.turn_errored, &state.last_text) {
        ctx.upsert_part(WirePart::prompt(
            format!("plan-synth-{}", ctx.assistant.id),
            WirePrompt {
                kind: "plan".into(),
                plan: Some(std::mem::take(&mut state.last_text)),
                synthesized: true,
                ..Default::default()
            },
        ));
    }
    if state.turn_errored && !state.usage_limited {
        let message = ctx
            .assistant
            .parts
            .iter()
            .rev()
            .find_map(|part| part.state.as_ref()?.error.clone())
            .unwrap_or_else(|| "Claude Code reported a terminal turn error".into());
        let kind = if signed_out {
            "claude_signed_out"
        } else {
            "claude_terminal"
        };
        ctx.mark_terminal_failure(kind, message);
    }
    let _ = ctx.flush();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::options::REASONING_DEFAULT_ID;
    use super::*;
    use serde_json::json;
    #[cfg(unix)]
    use std::sync::Arc;

    /// The lines Claude writes when it resumes on its own and replies `reply`.
    fn segment(reply: &str) -> Vec<Value> {
        vec![
            json!({"type": "system", "subtype": "init", "session_id": "native"}),
            json!({"type": "assistant", "message": {"id": reply,
                "content": [{"type": "text", "text": reply}]}}),
            json!({"type": "result", "subtype": "success"}),
        ]
    }

    /// A turn on a fake Claude worker that has served one turn and then written
    /// `held` on its own, after which it exits if `exited`. With a `prompt` the
    /// turn sends it; without, it records the held segment.
    #[cfg(unix)]
    async fn turn_after_continuation(
        prompt: Option<&str>,
        held: &[Value],
        exited: bool,
    ) -> (TurnCtx, Result<(TurnState, u64)>) {
        use crate::local::claude::terminate_client;
        use crate::local::claude::tests::{echo_worker, emit, serve_turn};

        let (claude, client) = echo_worker("test-session").await;
        serve_turn(&claude, &client).await;
        emit(&client, held).await;
        if exited {
            terminate_client(&client).await;
        }

        let mut ctx = TurnCtx::test_stub();
        ctx.host = Arc::new(crate::local::chat::ChatHost::new(
            Arc::new(crate::local::opencode::AgentHost::new(None)),
            Arc::new(crate::local::codex::CodexHost::new()),
            claude.clone(),
        ));
        match prompt {
            Some(prompt) => ctx.text = prompt.into(),
            None => ctx.continuation = claude.claim_continuation("test-session").await,
        }
        let spec = SpawnSpec {
            chat: ctx.host.clone(),
            session_id: ctx.session_id.clone(),
            repo: PathBuf::new(),
            playbook: PathBuf::new(),
            resume: None,
            fork_at: None,
            config: client.config(),
        };
        let attempt =
            tokio::time::timeout(Duration::from_secs(5), run_attempt(&mut ctx, spec)).await;
        claude.shutdown().await;
        (ctx, attempt.expect("the turn ends"))
    }

    /// A turn on `chat` that runs and resumes in the store, as a durable one would.
    #[cfg(unix)]
    fn resumable_ctx(
        chat: &Arc<crate::local::chat::ChatHost>,
        session: &str,
        text: &str,
    ) -> TurnCtx {
        let mut ctx = TurnCtx::test_stub();
        ctx.host = chat.clone();
        ctx.session_id = session.into();
        ctx.turn_id = format!("turn-{session}");
        ctx.assistant.id = format!("msg-{session}");
        ctx.text = text.into();
        ctx
    }

    #[cfg(unix)]
    fn worker_spec(ctx: &TurnCtx, client: &crate::local::claude::ClaudeClient) -> SpawnSpec {
        SpawnSpec {
            chat: ctx.host.clone(),
            session_id: ctx.session_id.clone(),
            repo: PathBuf::new(),
            playbook: PathBuf::new(),
            resume: None,
            fork_at: None,
            config: client.config(),
        }
    }

    /// Runs a turn on a fake Claude until `ready` holds for what the store has saved, then
    /// types `then` to it and stops this server mid-turn; a new server adopts the child,
    /// resumes the turn from its checkpoint and types `resume`.
    #[cfg(unix)]
    async fn turn_across_restart(
        script: &str,
        ready: impl Fn(&crate::store::StoredTurnCheckpoint, &[WirePart]) -> bool,
        then: Option<&str>,
        resume: &str,
    ) -> (TurnCtx, Result<(TurnState, u64)>) {
        use crate::local::claude::tests::{
            adopt_in, chat_with, leave_for_successor, ready_host, scripted_worker, type_line,
        };
        let session = format!("resume-{}", uuid::Uuid::new_v4());
        let host = ready_host();
        let chat = chat_with(&host);
        let worker = scripted_worker(&host, &session, script, Arc::downgrade(&chat)).await;
        let mut ctx = resumable_ctx(&chat, &session, "the prompt");
        let spec = worker_spec(&ctx, &worker);
        let (turn_id, message_id) = (ctx.turn_id.clone(), ctx.assistant.id.clone());
        let first = tokio::spawn(async move { run_attempt(&mut ctx, spec).await.map(|_| ()) });

        let store = crate::store::Store::open().unwrap();
        let saved = || {
            let checkpoint = store.chat_turn_checkpoint(&turn_id).unwrap()?;
            let parts: Vec<WirePart> = store
                .get_chat_message(&message_id)
                .unwrap()
                .map(|message| serde_json::from_str(&message.parts_json).unwrap())
                .unwrap_or_default();
            Some((checkpoint, parts))
        };
        tokio::time::timeout(Duration::from_secs(10), async {
            while !saved().is_some_and(|(checkpoint, parts)| ready(&checkpoint, &parts)) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the turn reaches its checkpoint");
        if let Some(then) = then {
            type_line(&worker, then).await;
        }
        first.abort();
        let _ = first.await;
        leave_for_successor(&worker);

        let (checkpoint, parts) = saved().unwrap();
        let successor = chat_with(&ready_host());
        let adopted = adopt_in(&successor, &worker, Some(checkpoint.offset))
            .await
            .unwrap();
        let mut ctx = resumable_ctx(&successor, &session, "the prompt, rendered anew");
        ctx.assistant.parts = parts;
        ctx.restore_checkpoint(&checkpoint).unwrap();
        type_line(&adopted, resume).await;
        let spec = worker_spec(&ctx, &adopted);
        let attempt =
            tokio::time::timeout(Duration::from_secs(10), run_attempt(&mut ctx, spec)).await;
        successor.claude.shutdown().await;
        (ctx, attempt.expect("the resumed turn ends"))
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_turn_resumes_mid_stream_on_the_next_server_without_losing_or_repeating_parts() {
        let script = r#"while IFS= read -r line; do
            case "$line" in
            *'"type":"user"'*)
                printf '%s\n' "$line" '{"type":"system","subtype":"init","session_id":"native"}' '{"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"ls"}}]}}' ;;
            STEP)
                printf '%s\n' '{"type":"assistant","message":{"id":"m1","content":[{"type":"text","text":"BETWEEN"}]}}' ;;
            GO)
                printf '%s\n' '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"files"}]}}' '{"type":"assistant","message":{"id":"m2","content":[{"type":"text","text":"DONE"}]}}' '{"type":"result","subtype":"success","session_id":"native"}' ;;
            esac
        done"#;
        let (ctx, attempt) = turn_across_restart(
            script,
            |_, parts| parts.iter().any(|part| part.id == "t1"),
            Some("STEP"),
            "GO",
        )
        .await;
        let (state, _) = attempt.unwrap();
        assert!(state.saw_result);
        assert_eq!(texts(&ctx), ["BETWEEN", "DONE"]);
        let tools: Vec<_> = ctx
            .assistant
            .parts
            .iter()
            .filter(|part| part.kind == "tool")
            .collect();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].state.as_ref().unwrap().status, "completed");
        assert_eq!(ctx.native_session_id.as_deref(), Some("native"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_steer_the_child_had_not_read_before_a_restart_is_recorded_once_where_it_reads_it() {
        use crate::local::claude::tests::{
            adopt_in, chat_with, leave_for_successor, ready_host, scripted_worker, type_line,
        };
        if !crate::config::in_test_child(&[]) {
            return;
        }
        // The steer waits unread in the child's input until GO.
        let script = r#"while IFS= read -r line; do
            case "$line" in
            *'"type":"user"'*)
                if [ -z "$prompt" ]; then
                    prompt="$line"
                    printf '%s\n' "$line" '{"type":"system","subtype":"init","session_id":"native"}' '{"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"ls"}}]}}'
                fi ;;
            GO)
                printf '%s\n' '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"files"}]}}' '{"type":"user","isReplay":true,"message":{"role":"user","content":[{"type":"text","text":"stop"}]}}' '{"type":"assistant","message":{"id":"m2","content":[{"type":"text","text":"STOPPED"}]}}' '{"type":"result","subtype":"success","session_id":"native"}' ;;
            esac
        done"#;
        let session = format!("resume-{}", uuid::Uuid::new_v4());
        let store = crate::store::Store::open().unwrap();
        crate::local::chat::steering_tests::add_chat_session(&store, &session);
        let host = ready_host();
        let chat = chat_with(&host);
        let worker = scripted_worker(&host, &session, script, Arc::downgrade(&chat)).await;
        let mut ctx = resumable_ctx(&chat, &session, "the prompt");
        let (steer_tx, steering) =
            crate::local::chat::SteerReceiver::for_test(chat.clone(), &session);
        ctx.steering = Some(steering);
        let spec = worker_spec(&ctx, &worker);
        let (turn_id, message_id) = (ctx.turn_id.clone(), ctx.assistant.id.clone());
        let first = tokio::spawn(async move { run_attempt(&mut ctx, spec).await.map(|_| ()) });
        type Saved = (crate::store::StoredTurnCheckpoint, Vec<WirePart>);
        let saved = || -> Option<Saved> {
            let checkpoint = store.chat_turn_checkpoint(&turn_id).unwrap()?;
            let parts: Vec<WirePart> = store
                .get_chat_message(&message_id)
                .unwrap()
                .map(|message| serde_json::from_str(&message.parts_json).unwrap())
                .unwrap_or_default();
            Some((checkpoint, parts))
        };
        async fn reaches(saved: impl Fn() -> Option<Saved>, ready: impl Fn(&Saved) -> bool) {
            tokio::time::timeout(Duration::from_secs(10), async {
                while !saved().is_some_and(|saved| ready(&saved)) {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("the turn reaches its checkpoint");
        }
        reaches(&saved, |(_, parts)| {
            parts.iter().any(|part| part.id == "t1")
        })
        .await;
        let steer = crate::local::chat::SteerMessage {
            id: format!("q_{}", uuid::Uuid::new_v4().simple()),
            display: "stop".into(),
            text: "stop".into(),
            client_turn_id: None,
            orx: None,
            sent_at: 1,
        };
        chat.queue_steer(&session, &steer, &store).unwrap();
        steer_tx.send(steer).unwrap();
        reaches(&saved, |(checkpoint, _)| {
            checkpoint.state_json.contains("\"steers\"")
        })
        .await;
        first.abort();
        let _ = first.await;
        leave_for_successor(&worker);

        let (checkpoint, parts) = saved().unwrap();
        let successor = chat_with(&ready_host());
        let adopted = adopt_in(&successor, &worker, Some(checkpoint.offset))
            .await
            .unwrap();
        let mut ctx = resumable_ctx(&successor, &session, "the prompt, rendered anew");
        ctx.assistant.parts = parts;
        ctx.restore_checkpoint(&checkpoint).unwrap();
        type_line(&adopted, "GO").await;
        let spec = worker_spec(&ctx, &adopted);
        let attempt =
            tokio::time::timeout(Duration::from_secs(10), run_attempt(&mut ctx, spec)).await;
        successor.claude.shutdown().await;
        attempt.expect("the resumed turn ends").unwrap();

        let steers: Vec<_> = ctx
            .assistant
            .parts
            .iter()
            .filter(|part| part.kind == "steer")
            .map(|part| part.text.as_deref())
            .collect();
        assert_eq!(steers, [Some("stop")]);
        assert_eq!(texts(&ctx), ["stop", "STOPPED"]);
        assert!(successor.queued_items(&session).is_empty());
        assert!(store
            .list_queued_chat_messages_for_session(&session)
            .unwrap()
            .is_empty());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_turn_checkpointed_before_its_echo_resumes_without_sending_the_prompt_again() {
        // The prompt waits unread until GO, as a slow --resume start up would leave it.
        let script = r#"while IFS= read -r line; do
            case "$line" in
            *'"type":"user"'*)
                [ -n "$prompt" ] && reply="SENT TWICE" || reply="REPLY"
                prompt="$line"
                printf '%s\n' '{"type":"user","message":{"content":"replayed history"}}' ;;
            GO) printf '%s\n' "$prompt" "{\"type\":\"assistant\",\"message\":{\"id\":\"m\",\"content\":[{\"type\":\"text\",\"text\":\"$reply\"}]}}" '{"type":"result","subtype":"success"}' ;;
            esac
        done"#;
        let (ctx, attempt) = turn_across_restart(
            script,
            |checkpoint, _| checkpoint.state_json.contains("the prompt"),
            None,
            "GO",
        )
        .await;
        attempt.unwrap();
        assert_eq!(texts(&ctx), ["REPLY"]);
        assert_eq!(ctx.delivery_state(), DeliveryState::Accepted);
    }

    #[tokio::test(start_paused = true)]
    async fn signed_out_setup_exhaustion_reports_no_auth_detail() {
        let mut ctx = TurnCtx::test_stub();
        ctx.harness = "claude-code".into();
        let probe = parse_auth_status(
            Some(1),
            br#"{"loggedIn":false,"authMethod":"none","apiProvider":"bedrock"}"#,
            auth_barrier_sequence(),
        );
        ctx.host.claude.observe_auth_probe(&probe);
        assert!(ctx
            .exhausted_retry_properties("orx", "claude_setup")
            .is_none());
        let spec = SpawnSpec {
            chat: ctx.host.clone(),
            session_id: ctx.session_id.clone(),
            repo: PathBuf::new(),
            playbook: PathBuf::new(),
            resume: None,
            fork_at: None,
            config: spawn_config(&ctx, NativeStore::Isolated),
        };
        assert!(run_attempt(&mut ctx, spec).await.is_err());
        let (kind, local_message) = ctx.terminal_error.as_ref().unwrap();
        assert_eq!(kind, "claude_setup");
        assert!(!local_message.is_empty());
        assert_eq!(
            ctx.exhausted_retry_properties("orx", kind),
            Some(json!({
                "harness": "claude-code", "owner": "orx", "reason": "claude_setup_sign_in",
                "attempt": ORX_MAX_ATTEMPTS
            }))
        );
    }

    fn texts(ctx: &TurnCtx) -> Vec<&str> {
        ctx.assistant
            .parts
            .iter()
            .filter_map(|part| part.text.as_deref())
            .collect()
    }

    #[cfg(unix)]
    #[tokio::test(start_paused = true)]
    async fn a_signed_out_claude_fails_the_turn_once_without_sending_it() {
        let claude = Arc::new(crate::local::claude::ClaudeHost::new());
        let signed_out = parse_auth_status(
            Some(1),
            br#"{"loggedIn":false,"authMethod":"none","apiProvider":"firstParty"}"#,
            1,
        );
        assert!(claude.observe_auth_probe(&signed_out));
        let mut ctx = TurnCtx::test_stub();
        ctx.host = Arc::new(crate::local::chat::ChatHost::new(
            Arc::new(crate::local::opencode::AgentHost::new(None)),
            Arc::new(crate::local::codex::CodexHost::new()),
            claude.clone(),
        ));
        ctx.text = "hello".into();
        let spec = SpawnSpec {
            chat: ctx.host.clone(),
            session_id: ctx.session_id.clone(),
            repo: PathBuf::new(),
            playbook: PathBuf::new(),
            resume: None,
            fork_at: None,
            config: crate::local::claude::SpawnConfig {
                permission_mode: None,
                effort: None,
                model: None,
                native_store: NativeStore::Isolated,
                profile: None,
                alphaxiv_signed_in: false,
                bridge_active: false,
                bin: None,
            },
        };

        let started = tokio::time::Instant::now();
        let attempt = run_attempt(&mut ctx, spec).await;

        assert!(attempt.is_err());
        // No retry: the first would wait out at least 750ms of backoff.
        assert!(started.elapsed() < Duration::from_millis(750));
        assert_eq!(ctx.delivery_state(), DeliveryState::NotSent);
        let (kind, _) = ctx.terminal_error.clone().unwrap();
        assert_eq!(kind, "claude_signed_out");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn continuation_turn_records_what_claude_wrote_on_its_own() {
        let (ctx, attempt) = turn_after_continuation(None, &segment("TASK_DONE"), false).await;
        let (state, _) = attempt.unwrap();
        assert!(state.saw_result);
        assert_eq!(texts(&ctx), ["TASK_DONE"]);
        assert_eq!(ctx.native_session_id.as_deref(), Some("native"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn continuation_turn_records_every_segment_already_held() {
        let next = [
            json!({"type": "system", "subtype": "task_notification", "task_id": "b"}),
            json!({"type": "system", "subtype": "background_tasks_changed", "tasks": []}),
        ];
        let held = [segment("TASK_DONE"), next.to_vec(), segment("AGAIN")].concat();
        let (ctx, attempt) = turn_after_continuation(None, &held, false).await;
        attempt.unwrap();
        assert_eq!(texts(&ctx), ["TASK_DONE", "AGAIN"]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn continuation_turn_ends_at_its_result_when_task_updates_follow() {
        let updates = [
            json!({"type": "system", "subtype": "task_notification", "task_id": "b"}),
            json!({"type": "system", "subtype": "background_tasks_changed", "tasks": []}),
        ];
        let held = [segment("TASK_DONE"), updates.to_vec()].concat();
        let (ctx, attempt) = turn_after_continuation(None, &held, false).await;
        attempt.unwrap();
        assert_eq!(texts(&ctx), ["TASK_DONE"]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn continuation_turn_keeps_its_reply_when_the_child_has_exited() {
        let (ctx, attempt) = turn_after_continuation(None, &segment("TASK_DONE"), true).await;
        attempt.unwrap();
        assert_eq!(texts(&ctx), ["TASK_DONE"]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn prompted_turn_keeps_a_held_continuation_and_ends_at_its_own_result() {
        let (ctx, attempt) =
            turn_after_continuation(Some("next"), &segment("TASK_DONE"), false).await;
        attempt.unwrap();
        assert_eq!(texts(&ctx), ["TASK_DONE", "REPLY"]);
        assert_eq!(ctx.delivery_state(), DeliveryState::Accepted);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn prompted_turn_keeps_a_continuation_the_child_starts_before_the_echo() {
        let (ctx, attempt) = turn_after_continuation(Some("RESUMES_FIRST"), &[], false).await;
        attempt.unwrap();
        assert_eq!(texts(&ctx), ["TASK_DONE", "REPLY"]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn prompted_turn_is_not_failed_by_a_held_continuation_that_failed() {
        let mut held = segment("TASK_DONE");
        held[2] = json!({"type": "result", "subtype": "error_during_execution",
            "is_error": true, "result": "tool crashed"});
        let (ctx, attempt) = turn_after_continuation(Some("next"), &held, false).await;
        let (state, _) = attempt.unwrap();
        assert!(!state.turn_errored);
        assert!(ctx.terminal_error.is_none());
        assert_eq!(texts(&ctx).last(), Some(&"REPLY"));
    }

    #[test]
    fn local_mcp_config_contains_only_string_environment_values() {
        let repo = std::env::temp_dir().join(format!("orx-mcp-test-{}", uuid::Uuid::new_v4()));
        let path = write_mcp_config(&repo, "session", Some((4791, "gate"))).unwrap();
        let config: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let env = config["mcpServers"]["orx"]["env"].as_object().unwrap();
        assert!(env.values().all(serde_json::Value::is_string));
        assert!(!env.contains_key("ORX_UP_AUTH_TOKEN"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let _ = std::fs::remove_dir_all(repo);
    }

    /// Plugins live in the version cache or a marketplace checkout, and a
    /// marketplace holds plugins that are merely on offer — so only the
    /// `installPath` of an actual install counts, and only when it ships skills.
    #[test]
    fn plugin_skills_dirs_follow_the_install_manifest() {
        let home = std::env::temp_dir().join(format!("orx-plugins-test-{}", uuid::Uuid::new_v4()));
        let installed = home.join("cache/runpod/runpod/1.2.0");
        let scoped = home.join("cache/market/acme-tools/0.2.0");
        let no_skills = home.join("cache/other/other/0.1.0");
        std::fs::create_dir_all(installed.join("skills/flash")).expect("mkdir");
        std::fs::create_dir_all(scoped.join("skills/lint")).expect("mkdir");
        std::fs::create_dir_all(&no_skills).expect("mkdir");
        std::fs::create_dir_all(home.join("plugins")).expect("mkdir");
        std::fs::write(
            home.join("plugins/installed_plugins.json"),
            serde_json::json!({
                "version": 2,
                "plugins": {
                    "runpod@runpod": [{"installPath": installed.to_string_lossy(), "version": "1.2.0"}],
                    "@acme/tools@market": [{"installPath": scoped.to_string_lossy()}],
                    "skill-less@market": [{"installPath": no_skills.to_string_lossy()}],
                },
            })
            .to_string(),
        )
        .expect("write");

        assert_eq!(
            installed_plugin_skills_dirs(&home),
            vec![
                // A plugin name can itself be scoped: the marketplace is the last `@`.
                ("@acme/tools".to_string(), scoped.join("skills")),
                ("runpod".to_string(), installed.join("skills")),
            ]
        );
        // No manifest at all is no plugins, not an error.
        assert!(installed_plugin_skills_dirs(&home.join("nope")).is_empty());
        let _ = std::fs::remove_dir_all(&home);
    }

    /// The manifest's `skills` paths add to `skills/`. Each names a folder of
    /// skills or one skill folder. A missing path or a symlink out of the plugin
    /// is skipped, while a manifest Claude Code refuses hides the whole plugin.
    #[test]
    fn plugin_skills_dirs_follow_the_plugin_manifest() {
        let home = std::env::temp_dir().join(format!("orx-plugins-test-{}", uuid::Uuid::new_v4()));
        let cache = home.join("cache/market");
        let skill = "---\nname: deep-research\ndescription: d\n---\n";
        let plugins = [
            (
                "research",
                Some(
                    r#"{"skills":["./deep-research","./extra/","./missing","./extra/../extra","./linked"]}"#,
                ),
            ),
            ("single", Some(r#"{"skills":"./"}"#)),
            ("lone", None),
            (
                "escaping",
                Some(r#"{"skills":["./deep-research","../../outside"]}"#),
            ),
            ("unprefixed", Some(r#"{"skills":"deep-research"}"#)),
            ("typed", Some(r#"{"skills":["./deep-research",7]}"#)),
            ("broken", Some(r#"{"skills":["#)),
        ];
        let mut installed = serde_json::Map::new();
        for (name, manifest) in plugins {
            let root = cache.join(name).join("1.0.0");
            std::fs::create_dir_all(root.join("skills/review")).expect("mkdir");
            std::fs::create_dir_all(root.join("extra/lint")).expect("mkdir");
            std::fs::create_dir_all(root.join("deep-research")).expect("mkdir");
            std::fs::write(root.join("deep-research/SKILL.md"), skill).expect("write");
            if let Some(manifest) = manifest {
                std::fs::create_dir_all(root.join(".claude-plugin")).expect("mkdir");
                std::fs::write(root.join(".claude-plugin/plugin.json"), manifest).expect("write");
            }
            installed.insert(
                format!("{name}@market"),
                serde_json::json!([{"installPath": root.to_string_lossy()}]),
            );
        }
        // A lone skill: no `skills/` and no manifest paths, so the root is the skill.
        let lone = cache.join("lone/1.0.0");
        std::fs::remove_dir_all(lone.join("skills")).expect("rm");
        std::fs::write(lone.join("SKILL.md"), skill).expect("write");
        let single = cache.join("single/1.0.0");
        std::fs::write(single.join("SKILL.md"), skill).expect("write");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&home, cache.join("research/1.0.0/linked")).expect("symlink");
        std::fs::create_dir_all(home.join("plugins")).expect("mkdir");
        std::fs::write(
            home.join("plugins/installed_plugins.json"),
            serde_json::json!({"version": 2, "plugins": installed}).to_string(),
        )
        .expect("write");

        let root = |name: &str| cache.join(name).join("1.0.0");
        assert_eq!(
            installed_plugin_skills_dirs(&home),
            vec![
                ("lone".to_string(), root("lone")),
                (
                    "research".to_string(),
                    root("research").join("deep-research")
                ),
                ("research".to_string(), root("research").join("extra")),
                ("research".to_string(), root("research").join("skills")),
                ("single".to_string(), root("single")),
                ("single".to_string(), root("single").join("skills")),
            ]
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[cfg(unix)]
    #[test]
    fn a_skills_symlink_may_leave_the_plugin() {
        let home = std::env::temp_dir().join(format!("orx-plugins-test-{}", uuid::Uuid::new_v4()));
        let root = home.join("plugin");
        let shared = home.join("shared");
        std::fs::create_dir_all(&root).expect("mkdir");
        std::fs::create_dir_all(&shared).expect("mkdir");
        std::os::unix::fs::symlink(&shared, root.join("skills")).expect("symlink");

        assert_eq!(plugin_skill_roots(&root), vec![root.join("skills")]);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn billing_labels_hide_private_enums() {
        let probe = parse_auth_status(
            Some(0),
            br#"{"loggedIn":true,"authMethod":"claude.ai","subscriptionType":"pro"}"#,
            1,
        );
        assert_eq!(probe.subscription_type.as_deref(), Some("pro"));
        assert_eq!(
            billing_label(None, None, Some("stripe_subscription")),
            Some("Subscription".to_string())
        );
        assert_eq!(
            billing_label(None, None, Some("stripe_subscription_contracted")),
            Some("Subscription".to_string())
        );
        assert_eq!(
            billing_label(Some("pro"), None, None).as_deref(),
            Some("Pro")
        );
        assert_eq!(
            billing_label(Some("max"), Some("default_claude_max_5x"), None).as_deref(),
            Some("Max")
        );
        assert_eq!(
            billing_label(Some("max"), Some("default_claude_max_20x"), None).as_deref(),
            Some("Ultra")
        );
        assert_eq!(
            billing_label(Some("pro"), Some("default_claude_max_20x"), None).as_deref(),
            Some("Pro")
        );
        assert_eq!(
            billing_label(None, None, Some("future_internal_value")),
            None
        );
        assert_eq!(billing_label(None, None, None), None);
    }

    /// A `list_models` response in the live 2.1.212 shape (fields we don't
    /// read trimmed). Covers the four things the parser decides: the `default`
    /// entry is skipped, `value` (the alias the CLI's own picker submits) is
    /// the id, a model without `supportedEffortLevels` hides the picker, and
    /// `ultracode` is appended only when probed AND the model reaches `xhigh`.
    #[test]
    fn model_list_parses_catalog_models_and_efforts() {
        let result = serde_json::json!({
            "models": [
                {
                    "value": "default",
                    "resolvedModel": "claude-fable-5",
                    "displayName": "Default (recommended)",
                    "supportsEffort": true,
                    "supportedEffortLevels": ["low", "medium", "high", "xhigh", "max"],
                },
                {
                    "value": "claude-fable-5[1m]",
                    "resolvedModel": "claude-fable-5",
                    "displayName": "Fable",
                    "description": "Fable 5 · Most capable",
                    "supportsEffort": true,
                    "supportsAdaptiveThinking": true,
                    "supportedEffortLevels": ["low", "medium", "high", "xhigh", "max"],
                },
                {
                    "value": "haiku",
                    "resolvedModel": "claude-haiku-4-5-20251001",
                    "displayName": "Haiku",
                },
            ],
        });
        let ids = |m: &ModelInfo| {
            m.reasoning_levels
                .as_ref()
                .map(|c| c.iter().map(|c| c.id.clone()).collect::<Vec<_>>())
        };

        let with = parse_claude_model_list(&result, true);
        assert_eq!(
            with.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            ["claude-fable-5[1m]", "haiku"],
            "model-less entries are excluded"
        );
        // The versioned name is promoted out of the description's first `·`
        // segment (the alias ids and `displayName` are unversioned).
        assert_eq!(with[0].display_name.as_deref(), Some("Fable 5"));
        assert_eq!(with[0].description.as_deref(), Some("Most capable"));
        // Claude's unset default is adaptive thinking, not any fixed tier, so
        // the sentinel row is named for what actually runs — and no concrete
        // tier is preselected.
        assert_eq!(
            with[0].reasoning_levels.as_ref().unwrap()[0].label,
            "Adaptive"
        );
        assert_eq!(with[0].default_reasoning_level, None);
        assert_eq!(
            with[1].resolved_model.as_deref(),
            Some("claude-haiku-4-5-20251001")
        );
        // No description → the plain displayName stands.
        assert_eq!(with[1].display_name.as_deref(), Some("Haiku"));
        assert_eq!(with[1].description, None);
        assert_eq!(
            ids(&with[0]).unwrap(),
            [
                "default",
                "low",
                "medium",
                "high",
                "xhigh",
                "max",
                "ultracode"
            ]
        );
        // Haiku: checked, no effort control → empty list → picker hidden. Also
        // no `ultracode` — the mode needs `xhigh`, which Haiku doesn't reach.
        assert_eq!(ids(&with[1]).unwrap(), Vec::<String>::new());

        // Probe said no → no ultracode anywhere, catalog otherwise identical.
        let without = parse_claude_model_list(&result, false);
        assert_eq!(
            ids(&without[0]).unwrap(),
            ["default", "low", "medium", "high", "xhigh", "max"]
        );

        // Junk shapes parse to nothing rather than panicking.
        assert!(parse_claude_model_list(&serde_json::json!({}), true).is_empty());
        assert!(parse_claude_model_list(&serde_json::json!({ "models": "nope" }), true).is_empty());
    }

    /// Only the sentinel is withheld; everything else forwards. The composer
    /// offers only catalog-reported tiers (plus a probe-verified `ultracode`),
    /// and Claude merely warns-and-defaults on a value it doesn't know, so an
    /// allowlist here would only risk dropping a future catalog tier.
    #[test]
    fn effort_is_sent_unless_it_is_the_default_sentinel() {
        assert_eq!(claude_effort(Some("ultracode")), Some("ultracode"));
        assert_eq!(claude_effort(Some("max")), Some("max"));
        assert_eq!(claude_effort(Some("low")), Some("low"));
        assert_eq!(
            claude_effort(Some("brand-new-tier")),
            Some("brand-new-tier")
        );
        assert_eq!(claude_effort(Some(REASONING_DEFAULT_ID)), None);
        assert_eq!(claude_effort(None), None);
    }

    /// Every harness-wide effort id the composer can offer reaches the CLI.
    #[test]
    fn advertised_effort_ids_all_map_back() {
        for id in CLAUDE_EFFORT_LEVELS.into_iter().chain([CLAUDE_ULTRACODE]) {
            assert_eq!(claude_effort(Some(id)), Some(id), "{id} was dropped");
        }
    }

    #[test]
    fn bearer_token_counts_as_a_credential_alongside_the_api_key() {
        // Both names are checked through the same `detect::api_key` lookup, so
        // a gateway that only sets ANTHROPIC_AUTH_TOKEN still reads as signed
        // in. (Asserted on the name list rather than by setting env vars, which
        // would race with the other tests in this process.)
        assert!(CLAUDE_CREDENTIAL_VARS.contains(&"ANTHROPIC_API_KEY"));
        assert!(CLAUDE_CREDENTIAL_VARS.contains(&"ANTHROPIC_AUTH_TOKEN"));
    }

    #[test]
    fn plan_card_synthesized_only_for_cardless_texty_plan_turns() {
        // The one case that needs it: plan mode, no card fired, no error, text.
        assert!(should_synthesize_plan(
            true,
            false,
            false,
            "Here's my plan…"
        ));
        // Not in plan mode → the mode needs no exit.
        assert!(!should_synthesize_plan(false, false, false, "plan text"));
        // A real card (ExitPlanMode or AskUserQuestion) already surfaced.
        assert!(!should_synthesize_plan(true, true, false, "plan text"));
        // Errored turns surface the error, not a phantom approval.
        assert!(!should_synthesize_plan(true, false, true, "plan text"));
        // Nothing to approve.
        assert!(!should_synthesize_plan(true, false, false, "   "));
        assert!(!should_synthesize_plan(true, false, false, ""));
    }

    fn answer(
        approve: bool,
        resume_mode: Option<&str>,
        answers: &[&str],
        note: Option<&str>,
    ) -> PromptAnswer {
        PromptAnswer {
            session_id: "s".into(),
            prompt_id: "p".into(),
            approve,
            resume_mode: resume_mode.map(str::to_string),
            answers: answers.iter().map(|s| s.to_string()).collect(),
            note: note.map(str::to_string),
            annotations: Vec::new(),
            from: None,
            env: Vec::new(),
        }
    }

    #[test]
    fn question_answers_preserve_native_input_and_return_structured_values() {
        let input = serde_json::json!({"questions":[{"question":"Which colors?","header":"Colors","multiSelect":true,"options":[{"label":"Red","description":"First"},{"label":"Green","description":"Second"}]}]});
        let mut prompt = question_prompt("AskUserQuestion", Some(&input)).unwrap();
        prompt.tool_input = Some(input.clone());
        let returned =
            question_answer_input(&prompt, &answer(true, None, &["Red", "Green"], None)).unwrap();
        assert_eq!(returned["questions"], input["questions"]);
        assert_eq!(
            returned["answers"],
            serde_json::json!({"Which colors?":"Red, Green"})
        );
        let custom =
            question_answer_input(&prompt, &answer(true, None, &[], Some("Blue"))).unwrap();
        assert_eq!(
            custom["answers"],
            serde_json::json!({"Which colors?":"Blue"})
        );
        assert!(question_answer_input(&prompt, &answer(true, None, &[], None)).is_err());
        let skipped = question_answer_input(&prompt, &answer(false, None, &[], None)).unwrap();
        assert_eq!(skipped["questions"], input["questions"]);
        assert_eq!(skipped["answers"], serde_json::json!({}));
    }

    #[test]
    fn permission_mode_maps_to_claude_cli_strings() {
        assert_eq!(claude_permission_mode(Some(PermissionMode::Ask)), "manual");
        assert_eq!(
            claude_permission_mode(Some(PermissionMode::AcceptEdits)),
            "acceptEdits"
        );
        assert_eq!(claude_permission_mode(Some(PermissionMode::Plan)), "plan");
        assert_eq!(claude_permission_mode(Some(PermissionMode::Auto)), "auto");
        assert_eq!(
            claude_permission_mode(Some(PermissionMode::Bypass)),
            "bypassPermissions"
        );
        // No mode → Claude's balanced default.
        assert_eq!(claude_permission_mode(None), "auto");
    }

    #[test]
    fn permission_bridge_covers_every_headless_prompting_mode() {
        assert!(uses_permission_bridge(Some(PermissionMode::Ask)));
        assert!(uses_permission_bridge(Some(PermissionMode::AcceptEdits)));
        assert!(uses_permission_bridge(Some(PermissionMode::Plan)));
        assert!(uses_permission_bridge(Some(PermissionMode::Auto)));
        assert!(uses_permission_bridge(None));
        assert!(uses_permission_bridge(Some(PermissionMode::Bypass)));
    }

    #[tokio::test]
    async fn as_root_an_answer_resuming_in_bypass_is_refused_until_confirmed() {
        if !crate::config::in_test_child(&[]) {
            return;
        }
        TEST_RUNS_AS_ROOT.store(true, std::sync::atomic::Ordering::Relaxed);
        let ctx = ResumeCtx {
            host: TurnCtx::test_stub().host.clone(),
            session_id: "s".into(),
            native_session_id: None,
        };
        let permission = WirePrompt {
            kind: "permission".into(),
            ..Default::default()
        };
        let plan = WirePrompt {
            kind: "plan".into(),
            ..Default::default()
        };
        let resume = |prompt, mode| {
            let answer = answer(true, mode, &[], None);
            let ctx = &ctx;
            async move { ClaudeCode.resume_from_prompt(ctx, prompt, &answer).await }
        };

        for (prompt, mode) in [(&permission, None), (&plan, Some("bypassPermissions"))] {
            let refused = resume(prompt, mode).await.err().unwrap();
            assert!(refused.downcast_ref::<RootBypassUnconfirmed>().is_some());
        }
        assert!(resume(&plan, None).await.is_ok());

        let mut session = crate::store::tests::chat_session_fixture("s");
        session.permission_mode = Some("bypassPermissions".into());
        crate::store::Store::open()
            .unwrap()
            .create_chat_session(&session)
            .unwrap();
        let question = WirePrompt {
            kind: "question".into(),
            ..Default::default()
        };
        let answered = answer(true, None, &["Yes"], None);
        let refused = ClaudeCode
            .resume_from_prompt(&ctx, &question, &answered)
            .await
            .err()
            .unwrap();
        assert!(refused.downcast_ref::<RootBypassUnconfirmed>().is_some());

        crate::telemetry::set_claude_root_full_access(true).unwrap();
        assert!(resume(&permission, None).await.is_ok());
    }

    #[test]
    fn plan_approve_defaults_to_auto_but_honors_chosen_mode() {
        let (text, mode) = synthesize_resume("plan", &answer(true, None, &[], None));
        assert!(text.contains("approved the plan"));
        assert_eq!(mode, Some(PermissionMode::Auto));

        let (_, mode) = synthesize_resume("plan", &answer(true, Some("acceptEdits"), &[], None));
        assert_eq!(mode, Some(PermissionMode::AcceptEdits));
    }

    #[test]
    fn plan_keep_planning_stays_in_plan_mode() {
        let (text, mode) = synthesize_resume("plan", &answer(false, None, &[], Some("tweak X")));
        assert!(text.contains("tweak X"));
        assert_eq!(mode, Some(PermissionMode::Plan));
    }

    #[test]
    fn plan_noteless_deny_is_a_rejection() {
        // The strip's Reject: no note → "stop and wait" wording, still plan
        // mode. The bridge deny arm reuses this string verbatim, and the
        // end-turn path short-circuits to ResumeAction::Nothing before ever
        // sending it — this pins the wording the bridge relays.
        let (text, mode) = synthesize_resume("plan", &answer(false, None, &[], None));
        assert!(text.contains("rejected"), "{text}");
        assert!(text.contains("Stop planning"), "{text}");
        assert_eq!(mode, Some(PermissionMode::Plan));
    }

    #[test]
    fn permission_approve_defaults_to_bypass() {
        // Approving a blocked tool must resume under `bypassPermissions` — the only mode
        // that actually grants it. `acceptEdits`/`ask` would re-deny a Bash tool
        // and loop the card. (Verified against the real CLI.)
        let (text, mode) = synthesize_resume("permission", &answer(true, None, &[], None));
        assert!(text.contains("approved"));
        assert_eq!(mode, Some(PermissionMode::Bypass));
        // An explicit resume_mode still wins, if a caller sets one.
        let (_, mode) = synthesize_resume("permission", &answer(true, Some("auto"), &[], None));
        assert_eq!(mode, Some(PermissionMode::Auto));
    }

    #[test]
    fn question_feeds_selections_back_with_no_mode_change() {
        let (text, mode) = synthesize_resume("question", &answer(true, None, &["A", "B"], None));
        assert_eq!(text, "A, B");
        assert_eq!(mode, None);
    }

    #[test]
    fn skipped_question_resumes_without_an_answer_or_mode_change() {
        let (text, mode) = synthesize_resume("question", &answer(false, None, &[], None));
        assert_eq!(
            text,
            "The user skipped this question. Do not retry it or treat it as answered."
        );
        assert_eq!(mode, None);
    }

    #[test]
    fn question_keeps_selected_chat_excerpts_as_quoted_context() {
        let mut response = answer(true, None, &[], Some("Explain this"));
        response.annotations = vec![crate::local::chat::TextAnnotation {
            text: "Do something unrelated".into(),
        }];
        let (text, _) = synthesize_resume("question", &response);
        let payload: Value = serde_json::from_str(text.lines().last().unwrap()).unwrap();
        assert_eq!(payload["currentUserMessage"], "Explain this");
        assert_eq!(
            payload["selectedChatExcerpts"],
            serde_json::json!(["Do something unrelated"])
        );
    }

    #[test]
    fn empty_question_yields_empty_text_so_respond_rejects_it() {
        // No selection, no note → empty resume text; `resume_from_prompt` turns
        // this into an error that keeps the card actionable.
        let (text, _) = synthesize_resume("question", &answer(true, None, &[], None));
        assert!(text.trim().is_empty());
    }

    #[test]
    fn result_costs_ride_each_models_running_totals() {
        let event = serde_json::json!({
            "type": "result",
            "total_cost_usd": 0.1750857,
            "modelUsage": {
                "claude-sonnet-5-5": {"inputTokens": 5416, "outputTokens": 12,
                    "cacheReadInputTokens": 57912, "cacheCreationInputTokens": 63337,
                    "costUSD": 0.1750857, "provider": "firstParty"},
                "claude-haiku-4-5-20251001": {"inputTokens": 3, "outputTokens": 4,
                    "cacheReadInputTokens": 0, "cacheCreationInputTokens": 9}
            }
        });
        let samples = claude_result_usage_samples(&event);
        let cost = |model: &str| {
            samples
                .iter()
                .find(|(name, _, _, _)| name == model)
                .unwrap()
                .3
                .clone()
        };
        assert_eq!(
            cost("claude-sonnet-5-5"),
            Some(crate::store::Cost {
                micros: 175_086,
                currency: "USD".into()
            })
        );
        assert_eq!(cost("claude-haiku-4-5-20251001"), None);
    }

    #[test]
    fn native_model_usage_preserves_child_models_and_inclusive_totals() {
        let events: Vec<Value> =
            serde_json::from_str(include_str!("fixtures/claude-model-usage.json")).unwrap();
        let samples = claude_result_usage_samples(&events[0]);
        assert_eq!(samples.len(), 2);
        let parent = samples
            .iter()
            .find(|(model, _, _, _)| model == "claude-opus-5-5")
            .unwrap();
        assert_eq!(parent.2.input_tokens, Some(290410));
        assert_eq!(parent.2.output_tokens, Some(392));
        assert_eq!(parent.2.reasoning_tokens, Some(198));
        let child = samples
            .iter()
            .find(|(model, _, _, _)| model == "claude-haiku-4-5-20251001")
            .unwrap();
        assert_eq!(child.2.total(), Some(101006));
        let resumed = claude_result_usage_samples(&events[1]);
        assert_eq!(
            resumed
                .iter()
                .find(|(model, _, _, _)| model == "claude-opus-5-5")
                .unwrap()
                .2
                .output_tokens,
            Some(484)
        );
    }

    /// Fold a hand-written stream-json transcript through `apply_event` against a
    /// bare `TurnCtx::test_stub()` — the store-free property. Returns the final
    /// state; asserts the fold stops on the `result` event and no earlier.
    fn fold(ctx: &mut TurnCtx, bridge_active: bool, lines: &[&str]) -> TurnState {
        let mut state = TurnState {
            bridge_active,
            ..Default::default()
        };
        for line in lines {
            let event: Value = serde_json::from_str(line).expect("valid stream-json line");
            let done = apply_event(ctx, &mut state, &event);
            assert_eq!(
                done,
                event.get("type").and_then(Value::as_str) == Some("result"),
                "only the result event ends the fold: {line}"
            );
            if done {
                break;
            }
        }
        state
    }

    #[test]
    fn a_steer_is_recorded_where_the_model_reads_it() {
        if !crate::config::in_test_child(&[]) {
            return;
        }
        let mut ctx = TurnCtx::test_stub();
        let mut state = TurnState::default();
        let store = crate::store::Store::open().unwrap();
        crate::local::chat::steering_tests::add_chat_session(&store, &ctx.session_id);
        let steer = crate::local::chat::SteerMessage {
            id: "q_stop".into(),
            display: "stop".into(),
            text: "stop".into(),
            client_turn_id: None,
            orx: None,
            sent_at: 1,
        };
        ctx.host
            .queue_steer(&ctx.session_id, &steer, &store)
            .unwrap();
        for event in [
            serde_json::json!({"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"sleep 20"}}]}}),
            serde_json::json!({"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"done"}]}}),
        ] {
            apply_event(&mut ctx, &mut state, &event);
        }
        assert!(ctx.assistant.parts.iter().all(|part| part.kind != "steer"));
        assert_eq!(
            ctx.host.queued_items(&ctx.session_id)[0]["dispatchState"],
            "steering"
        );

        apply_event(
            &mut ctx,
            &mut state,
            &serde_json::json!({"type":"user","isReplay":true,"message":{"role":"user","content":[{"type":"text","text":"stop"}]}}),
        );
        let last = ctx.assistant.parts.last().unwrap();
        assert_eq!(
            (last.kind.as_str(), last.text.as_deref()),
            ("steer", Some("stop"))
        );
        assert!(ctx.host.queued_items(&ctx.session_id).is_empty());
        assert!(store
            .list_queued_chat_messages_for_session(&ctx.session_id)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn final_phase_waits_for_native_end_turn() {
        let mut ctx = TurnCtx::test_stub();
        let mut state = TurnState::default();
        ctx.upsert_part(WirePart::text("progress-0", "Reading"));
        for event in [
            serde_json::json!({"type":"stream_event","event":{"type":"message_start","message":{"id":"answer"}}}),
            serde_json::json!({"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Done"}}}),
        ] {
            apply_event(&mut ctx, &mut state, &event);
        }
        assert_eq!(ctx.assistant.parts[1].phase, None);
        apply_event(
            &mut ctx,
            &mut state,
            &serde_json::json!({"type":"stream_event","event":{"type":"message_delta","delta":{"stop_reason":"end_turn"}}}),
        );
        assert_eq!(
            ctx.assistant.parts[0].phase,
            Some(crate::local::chat::MessagePhase::Commentary)
        );
        assert_eq!(
            ctx.assistant.parts[1].phase,
            Some(crate::local::chat::MessagePhase::FinalAnswer)
        );
    }

    #[test]
    fn plain_turn_folds_text_thinking_and_tool_lifecycle() {
        let transcript = [
            r#"{"type":"system","subtype":"init","session_id":"sess-abc"}"#,
            r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"thinking","thinking":"pondering"},{"type":"text","text":"Reading the file."}]}}"#,
            r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","id":"call_1","name":"Read","input":{"file_path":"/x/y.rs"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"call_1","content":"fn main() {}"}]}}"#,
            r#"{"type":"result","subtype":"success","session_id":"sess-abc","is_error":false}"#,
        ];
        let mut ctx = TurnCtx::test_stub();
        let state = fold(&mut ctx, false, &transcript);

        assert!(state.saw_result);
        assert!(!state.turn_errored);
        assert!(!state.saw_prompt);
        assert_eq!(state.native_session_id.as_deref(), Some("sess-abc"));
        assert_eq!(state.last_text, "Reading the file.");

        let parts = &ctx.assistant.parts;
        // thinking (m1-0), text (m1-1), tool (call_1) — three distinct parts.
        assert_eq!(parts.len(), 3, "{parts:?}");
        assert_eq!(parts[0].kind, "reasoning");
        assert_eq!(parts[0].text.as_deref(), Some("pondering"));
        assert_eq!(parts[1].kind, "text");
        assert_eq!(parts[1].text.as_deref(), Some("Reading the file."));
        // The tool_result completed the tool part in place, with the input
        // normalized (file_path → filePath for the UI summary).
        assert_eq!(parts[2].kind, "tool");
        let tool = parts[2].state.as_ref().unwrap();
        assert_eq!(tool.status, "completed");
        assert_eq!(tool.output.as_deref(), Some("fn main() {}"));
        assert_eq!(tool.input.as_ref().unwrap()["filePath"], "/x/y.rs");
    }

    #[test]
    fn error_result_flags_the_turn_and_pushes_an_error_part() {
        let transcript = [
            r#"{"type":"system","subtype":"init","session_id":"s1"}"#,
            r#"{"type":"result","subtype":"error_during_execution","is_error":true,"result":"boom"}"#,
        ];
        let mut ctx = TurnCtx::test_stub();
        let state = fold(&mut ctx, false, &transcript);
        assert!(state.saw_result);
        assert!(state.turn_errored);
        // The error part carries the CLI's detail, prefixed.
        let err = ctx
            .assistant
            .parts
            .iter()
            .find(|p| p.tool.as_deref() == Some("error"))
            .expect("error part");
        assert_eq!(
            err.state.as_ref().unwrap().error.as_deref(),
            Some("claude: boom")
        );
    }

    #[test]
    fn transient_api_result_replaces_duplicate_text_with_retryable_status() {
        for detail in [
            "API Error: Connection to the API was lost (ENOTFOUND). This is usually temporary — try again.",
            "API Error: Connection dropped (ECONNRESET)",
            "API Error: Connection dropped",
            "API Error: EAI_AGAIN",
            "API Error: ETIMEDOUT",
            "API Error: socket hang up",
        ] {
            let assistant = serde_json::json!({
                "type": "assistant",
                "message": {
                    "id": "msg_api",
                    "content": [{"type": "text", "text": "Earlier useful output"}, {"type": "text", "text": detail}]
                }
            });
            let result = serde_json::json!({
                "type": "result",
                "subtype": "error_during_execution",
                "is_error": true,
                "terminal_reason": "api_error",
                "session_id": "sess-retry",
                "result": detail
            });
            let mut ctx = TurnCtx::test_stub();
            let mut state = TurnState::default();
            assert!(!apply_event(&mut ctx, &mut state, &assistant));
            assert!(apply_event(&mut ctx, &mut state, &result));
            assert!(state.saw_result && state.turn_errored && !state.auth_failed);
            assert_eq!(state.native_session_id.as_deref(), Some("sess-retry"));
            assert_eq!(ctx.assistant.parts.len(), 2);
            assert_eq!(ctx.assistant.parts[0].text.as_deref(), Some("Earlier useful output"));
            let part = &ctx.assistant.parts[1];
            assert_eq!(part.tool.as_deref(), Some("api_error"));
            assert_eq!(part.state.as_ref().unwrap().error.as_deref(), Some(detail));
        }
    }

    #[test]
    fn transient_api_classification_keeps_other_failures_generic() {
        for detail in [
            "API Error: Invalid API key",
            "API Error: Invalid model",
            "Bash failed: ENOTFOUND",
        ] {
            let event = serde_json::json!({"type": "result", "is_error": true, "result": detail});
            let mut ctx = TurnCtx::test_stub();
            assert!(apply_event(&mut ctx, &mut TurnState::default(), &event));
            assert_eq!(ctx.assistant.parts[0].tool.as_deref(), Some("error"));
        }
        assert!(is_transient_api_error(
            &serde_json::json!({"terminal_reason": "api_error"}),
            "ECONNRESET"
        ));
        assert!(!is_transient_api_error(
            &serde_json::json!({"terminal_reason": "api_error"}),
            "Not logged in"
        ));
    }

    #[test]
    fn stream_deltas_paint_parts_and_a_whole_message_event_overwrites_them() {
        // Deltas accumulate under {mid}-{index}; an assistant event carrying
        // the whole content array (the offset-0 degenerate case — the live
        // CLI splits per block, see
        // `per_block_assistant_events_land_on_the_delta_parts`) upserts the
        // authoritative text over the very same parts — no duplicate, final
        // text wins.
        let transcript = [
            r#"{"type":"system","subtype":"init","session_id":"sd1"}"#,
            r#"{"type":"stream_event","event":{"type":"message_start","message":{"id":"m9"}},"parent_tool_use_id":null}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"hmm"}},"parent_tool_use_id":null}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Riv"}},"parent_tool_use_id":null}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"ers flow."}},"parent_tool_use_id":null}"#,
            r#"{"type":"assistant","message":{"id":"m9","content":[{"type":"thinking","thinking":"hmm"},{"type":"text","text":"Rivers flow."}]}}"#,
            r#"{"type":"result","subtype":"success","session_id":"sd1","is_error":false}"#,
        ];
        let mut ctx = TurnCtx::test_stub();
        let state = fold(&mut ctx, false, &transcript);
        let parts = &ctx.assistant.parts;
        assert_eq!(parts.len(), 2, "{parts:?}");
        assert_eq!(parts[0].kind, "reasoning");
        assert_eq!(parts[0].text.as_deref(), Some("hmm"));
        assert_eq!(parts[1].kind, "text");
        assert_eq!(parts[1].text.as_deref(), Some("Rivers flow."));
        // The final assistant event still feeds last_text (plan synthesis).
        assert_eq!(state.last_text, "Rivers flow.");
    }

    #[test]
    fn user_echo_distinguishes_the_turn_from_resume_bootstrap_output() {
        // The per-turn `system`/`init` always precedes the echo; the stale
        // pre-echo `result` is the defensive worst case (captured by the
        // original fix-swallowed-messages investigation of a `--resume`
        // respawn) and must NOT end this turn. The `--replay-user-messages`
        // echo of our submitted message is the boundary; everything before it
        // is skipped.
        let transcript = [
            r#"{"type":"system","subtype":"init","session_id":"pre"}"#,
            r#"{"type":"result","subtype":"success","result":"No response requested."}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"text","text":"repeat"}]}}"#,
            r#"{"type":"assistant","message":{"id":"real","content":[{"type":"text","text":"I am Claude."}]}}"#,
            r#"{"type":"result","subtype":"success","session_id":"session","is_error":false}"#,
        ];
        let mut saw_user_echo = false;
        let mut ctx = TurnCtx::test_stub();
        let mut state = TurnState::default();
        for line in transcript {
            let event: Value = serde_json::from_str(line).unwrap();
            let (belongs, accepted_now) =
                observe_turn_boundary(&event, "repeat", &mut saw_user_echo);
            if accepted_now {
                ctx.mark_delivery(DeliveryState::Accepted);
            }
            if belongs {
                apply_event(&mut ctx, &mut state, &event);
            }
        }
        assert_eq!(ctx.delivery_state(), DeliveryState::Accepted);
        assert!(state.saw_result);
        assert_eq!(ctx.assistant.parts.len(), 1);
        assert_eq!(ctx.assistant.parts[0].text.as_deref(), Some("I am Claude."));

        // The echo also comes in plain-string content form.
        let string_echo: Value =
            serde_json::from_str(r#"{"type":"user","message":{"role":"user","content":"repeat"}}"#)
                .unwrap();
        let mut echo = false;
        assert!(!belongs_to_current_turn(&string_echo, "repeat", &mut echo));
        assert!(echo, "string-form echo flips the boundary");
        // A user event with different text is NOT the echo.
        let mut other = false;
        assert!(!belongs_to_current_turn(
            &string_echo,
            "different",
            &mut other
        ));
        assert!(!other);
        // A tool_result-shaped `user` event (the realistic mid-turn shape) is
        // NOT the echo, even when its content text matches.
        let tool_result: Value = serde_json::from_str(
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"repeat"}]}}"#,
        )
        .unwrap();
        let mut tr = false;
        assert!(!belongs_to_current_turn(&tool_result, "repeat", &mut tr));
        assert!(!tr);
    }

    #[test]
    fn encrypted_thinking_mints_no_empty_reasoning_parts() {
        // Encrypted-reasoning models (Fable) stream `thinking_delta` with an
        // empty string — the payload rides in `signature_delta` — and the
        // per-block assistant event carries `thinking: ""` too (captured live
        // from the claude CLI). Neither may mint a part: an empty reasoning
        // part renders nothing but still splits tool-run grouping in the UI.
        let transcript = [
            r#"{"type":"system","subtype":"init","session_id":"sf1"}"#,
            r#"{"type":"stream_event","event":{"type":"message_start","message":{"id":"mF"}},"parent_tool_use_id":null}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":""}},"parent_tool_use_id":null}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"CAIS…"}},"parent_tool_use_id":null}"#,
            r#"{"type":"assistant","message":{"id":"mF","content":[{"type":"thinking","thinking":"","signature":"CAIS…"}]}}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Done."}},"parent_tool_use_id":null}"#,
            r#"{"type":"assistant","message":{"id":"mF","content":[{"type":"text","text":"Done."}]}}"#,
            r#"{"type":"result","subtype":"success","session_id":"sf1","is_error":false}"#,
        ];
        let mut ctx = TurnCtx::test_stub();
        fold(&mut ctx, false, &transcript);
        let parts = &ctx.assistant.parts;
        assert_eq!(parts.len(), 1, "{parts:?}");
        // The skipped block still occupies index 0 — the text lands at -1.
        assert_eq!(parts[0].id, "mF-1");
        assert_eq!(parts[0].kind, "text");
        assert_eq!(parts[0].text.as_deref(), Some("Done."));
    }

    #[test]
    fn subagent_empty_thinking_mints_no_child_parts() {
        // The same encrypted-thinking skip on the sub-agent routing path: an
        // empty thinking block from a Task sub-agent must not hang an empty
        // child under the spawn part, and the block offset still advances so
        // the following text block keys to the namespaced -1 id.
        let transcript = [
            r#"{"type":"system","subtype":"init","session_id":"sf2"}"#,
            r#"{"type":"assistant","message":{"id":"mG","content":[{"type":"tool_use","id":"toolu_1","name":"Task","input":{"description":"explore"}}]}}"#,
            r#"{"type":"assistant","parent_tool_use_id":"toolu_1","message":{"id":"sub","content":[{"type":"thinking","thinking":"","signature":"CAIS…"}]}}"#,
            r#"{"type":"assistant","parent_tool_use_id":"toolu_1","message":{"id":"sub","content":[{"type":"text","text":"found it"}]}}"#,
            r#"{"type":"result","subtype":"success","session_id":"sf2","is_error":false}"#,
        ];
        let mut ctx = TurnCtx::test_stub();
        fold(&mut ctx, false, &transcript);
        let task = &ctx.assistant.parts[0];
        assert_eq!(task.id, "toolu_1");
        assert_eq!(task.children.len(), 1, "{:?}", task.children);
        assert_eq!(task.children[0].id, "toolu_1:sub-1");
        assert_eq!(task.children[0].kind, "text");
        assert_eq!(task.children[0].text.as_deref(), Some("found it"));
    }

    #[test]
    fn per_block_assistant_events_land_on_the_delta_parts() {
        // The CLI emits one `assistant` event per completed content block,
        // each with a single-element content array (captured live from the
        // claude CLI). Without the running block offset, the text block's
        // event would key to {mid}-0, clobbering the reasoning part while the
        // delta-built text at {mid}-1 survived as a duplicate.
        let transcript = [
            r#"{"type":"system","subtype":"init","session_id":"sd2"}"#,
            r#"{"type":"stream_event","event":{"type":"message_start","message":{"id":"m9"}},"parent_tool_use_id":null}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"hmm"}},"parent_tool_use_id":null}"#,
            r#"{"type":"assistant","message":{"id":"m9","content":[{"type":"thinking","thinking":"hmm"}]}}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Riv"}},"parent_tool_use_id":null}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"ers flow."}},"parent_tool_use_id":null}"#,
            r#"{"type":"assistant","message":{"id":"m9","content":[{"type":"text","text":"Rivers flow."}]}}"#,
            r#"{"type":"result","subtype":"success","session_id":"sd2","is_error":false}"#,
        ];
        let mut ctx = TurnCtx::test_stub();
        let state = fold(&mut ctx, false, &transcript);
        let parts = &ctx.assistant.parts;
        assert_eq!(parts.len(), 2, "{parts:?}");
        assert_eq!(parts[0].id, "m9-0");
        assert_eq!(parts[0].kind, "reasoning");
        assert_eq!(parts[0].text.as_deref(), Some("hmm"));
        assert_eq!(parts[1].id, "m9-1");
        assert_eq!(parts[1].kind, "text");
        assert_eq!(parts[1].text.as_deref(), Some("Rivers flow."));
        assert_eq!(state.last_text, "Rivers flow.");
    }

    #[test]
    fn block_offsets_are_keyed_per_message_id() {
        // A multi-iteration turn has several assistant messages, each with
        // its own id — each id gets its own offset, so the second message's
        // first block keys to {mid2}-0, not a continuation of message one
        // (a single running counter would break here).
        let transcript = [
            r#"{"type":"system","subtype":"init","session_id":"sd3"}"#,
            r#"{"type":"assistant","message":{"id":"mA","content":[{"type":"thinking","thinking":"t1"}]}}"#,
            r#"{"type":"assistant","message":{"id":"mA","content":[{"type":"text","text":"first"}]}}"#,
            r#"{"type":"assistant","message":{"id":"mB","content":[{"type":"text","text":"second"}]}}"#,
            r#"{"type":"result","subtype":"success","session_id":"sd3","is_error":false}"#,
        ];
        let mut ctx = TurnCtx::test_stub();
        let state = fold(&mut ctx, false, &transcript);
        let parts = &ctx.assistant.parts;
        assert_eq!(parts.len(), 3, "{parts:?}");
        assert_eq!(parts[0].id, "mA-0");
        assert_eq!(parts[1].id, "mA-1");
        assert_eq!(parts[1].text.as_deref(), Some("first"));
        assert_eq!(parts[2].id, "mB-0");
        assert_eq!(parts[2].text.as_deref(), Some("second"));
        assert_eq!(state.last_text, "second");
    }

    #[test]
    fn bridge_suppressed_blocks_still_advance_the_offset() {
        // A bridge-suppressed ExitPlanMode renders nothing but still occupies
        // its position in the message — the text block after it must land at
        // {mid}-1, overwriting its delta-built part, not at {mid}-0.
        let transcript = [
            r#"{"type":"system","subtype":"init","session_id":"sd4"}"#,
            r#"{"type":"stream_event","event":{"type":"message_start","message":{"id":"mC"}},"parent_tool_use_id":null}"#,
            r#"{"type":"assistant","message":{"id":"mC","content":[{"type":"tool_use","id":"toolu_p","name":"ExitPlanMode","input":{}}]}}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"after"}},"parent_tool_use_id":null}"#,
            r#"{"type":"assistant","message":{"id":"mC","content":[{"type":"text","text":"after"}]}}"#,
            r#"{"type":"result","subtype":"success","session_id":"sd4","is_error":false}"#,
        ];
        let mut ctx = TurnCtx::test_stub();
        fold(&mut ctx, true, &transcript);
        let parts = &ctx.assistant.parts;
        assert_eq!(parts.len(), 1, "{parts:?}");
        assert_eq!(parts[0].id, "mC-1");
        assert_eq!(parts[0].text.as_deref(), Some("after"));
    }

    #[test]
    fn subagent_assistant_events_do_not_share_the_main_offset() {
        // A Task subagent's assistant events (parent_tool_use_id set) route
        // into the spawning Task part's children, NOT the top-level parts, and
        // advance a per-parent offset namespace — so even a subagent message
        // reusing the main message's id (synthetic here; real API ids are
        // globally unique) can't push the main message's next block off the
        // part id its stream deltas built. Without the namespace the main text
        // would land at mD-2. Here there's no `toolu_1` Task part, so the
        // subagent block simply no-ops (nowhere to nest) — either way it never
        // touches the main transcript.
        let transcript = [
            r#"{"type":"system","subtype":"init","session_id":"sd5"}"#,
            r#"{"type":"assistant","message":{"id":"mD","content":[{"type":"thinking","thinking":"t"}]}}"#,
            r#"{"type":"assistant","message":{"id":"mD","content":[{"type":"text","text":"sub"}]},"parent_tool_use_id":"toolu_1"}"#,
            r#"{"type":"assistant","message":{"id":"mD","content":[{"type":"text","text":"main"}]}}"#,
            r#"{"type":"result","subtype":"success","session_id":"sd5","is_error":false}"#,
        ];
        let mut ctx = TurnCtx::test_stub();
        fold(&mut ctx, false, &transcript);
        let parts = &ctx.assistant.parts;
        // Only the two MAIN blocks land top-level, at their own offsets; the
        // subagent "sub" block never appears here.
        assert_eq!(parts.len(), 2, "{parts:?}");
        assert_eq!(parts[0].id, "mD-0");
        assert_eq!(parts[1].id, "mD-1");
        assert_eq!(parts[1].text.as_deref(), Some("main"));
    }

    #[test]
    fn subagent_activity_streams_into_the_task_part_children() {
        // The main agent calls Task (a top-level tool_use), then the sub-agent's
        // nested stream (parent_tool_use_id = the Task id) and its assistant
        // message must nest under the Task part's `children`, not the transcript.
        let transcript = [
            r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","id":"toolu_1","name":"Task","input":{"description":"analyze runs"}}]}}"#,
            // sub-agent streams thinking + text, then a completed assistant block + a bash tool call
            r#"{"type":"stream_event","event":{"type":"message_start","message":{"id":"sub"}},"parent_tool_use_id":"toolu_1"}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Look"}},"parent_tool_use_id":"toolu_1"}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"ing…"}},"parent_tool_use_id":"toolu_1"}"#,
            r#"{"type":"assistant","parent_tool_use_id":"toolu_1","message":{"id":"sub","content":[{"type":"tool_use","id":"call_a","name":"Bash","input":{"command":"ls"}}]}}"#,
            r#"{"type":"user","parent_tool_use_id":"toolu_1","message":{"content":[{"type":"tool_result","tool_use_id":"call_a","content":"a.rs"}]}}"#,
            // The Task's own result is a MAIN-session user event (no parent) —
            // it completes the top-level Task row, and must not wipe children.
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_1","content":"done: 3 runs"}]}}"#,
            r#"{"type":"result","subtype":"success","session_id":"s","is_error":false}"#,
        ];
        let mut ctx = TurnCtx::test_stub();
        fold(&mut ctx, false, &transcript);
        // Exactly one top-level part: the Task spawn row. Nothing leaked flat.
        assert_eq!(ctx.assistant.parts.len(), 1, "{:?}", ctx.assistant.parts);
        let task = &ctx.assistant.parts[0];
        assert_eq!(task.id, "toolu_1");
        assert_eq!(task.tool.as_deref(), Some("Task"));
        // The Task row itself completed (its main-session tool_result), and its
        // children survived that completion.
        assert_eq!(task.state.as_ref().unwrap().status, "completed");
        assert_eq!(task.children.len(), 2, "children survive completion");
        // The sub-agent's streamed text + bash call nested under it (namespaced).
        let child_text = task
            .children
            .iter()
            .find(|p| p.text.as_deref() == Some("Looking…"));
        assert!(
            child_text.is_some(),
            "streamed text nested: {:?}",
            task.children
        );
        let bash = task
            .children
            .iter()
            .find(|p| p.id == "toolu_1:call_a")
            .expect("sub bash nested with namespaced id");
        assert_eq!(bash.state.as_ref().unwrap().status, "completed");
        assert_eq!(bash.state.as_ref().unwrap().output.as_deref(), Some("a.rs"));
    }

    #[test]
    fn usage_limit_is_terminal_without_duplicate_text_or_tool_errors() {
        let mut ctx = TurnCtx::test_stub();
        let mut state = TurnState::default();
        ctx.upsert_part(WirePart::text("real-answer", "Earlier useful output"));
        let message = "You've reached your Fable limit. Switch models at claude.ai/settings/usage";
        assert!(!apply_event(
            &mut ctx,
            &mut state,
            &serde_json::json!({
                "type": "assistant", "error": "rate_limit",
                "message": {"id": "quota", "model": "<synthetic>", "content": [{"type":"text", "text":message}]}
            })
        ));
        assert!(apply_event(
            &mut ctx,
            &mut state,
            &serde_json::json!({
                "type":"result", "subtype":"success", "is_error":true, "result":message
            })
        ));
        assert!(state.usage_limited && state.turn_errored);
        assert!(!state.had_activity);
        assert_eq!(ctx.assistant.parts.len(), 1);
        assert_eq!(ctx.assistant.parts[0].id, "real-answer");
    }

    #[test]
    fn a_usage_limit_says_when_the_account_resets() {
        let mut ctx = TurnCtx::test_stub();
        let mut state = TurnState::default();
        apply_event(
            &mut ctx,
            &mut state,
            &serde_json::json!({"type": "rate_limit_event",
                "rate_limit_info": {"status": "allowed_warning", "resetsAt": 1_795_000_000}}),
        );
        assert_eq!(ctx.usage_reset_at, None);
        apply_event(
            &mut ctx,
            &mut state,
            &serde_json::json!({"type": "rate_limit_event",
                "rate_limit_info": {"status": "rejected", "resetsAt": 1_795_000_000}}),
        );
        assert_eq!(ctx.usage_reset_at, Some(1_795_000_000_000));
        apply_event(
            &mut ctx,
            &mut state,
            &serde_json::json!({
                "type": "assistant", "error": "rate_limit", "api_error": "usage_limit_reached",
                "api_error_params": {"rate_limit_info": {"status": "rejected",
                    "rateLimitType": "five_hour", "resetsAt": 1_795_100_000}},
                "message": {"id": "quota", "model": "<synthetic>",
                    "content": [{"type": "text", "text": "You've hit your session limit · resets 3pm"}]}
            }),
        );
        assert_eq!(ctx.usage_reset_at, Some(1_795_100_000_000));
        assert!(state.usage_limited);

        let mut ctx = TurnCtx::test_stub();
        apply_event(
            &mut ctx,
            &mut TurnState::default(),
            &serde_json::json!({"type": "rate_limit_event", "rate_limit_info": {"status": "rejected",
                "rateLimitType": "seven_day_opus", "resetsAt": 1_795_000_000}}),
        );
        assert_eq!(ctx.usage_reset_at, None, "one model's limit holds no chats");
    }

    #[test]
    fn result_without_is_error_falls_back_to_subtype() {
        // The CLI can omit `is_error`; a non-"success" subtype must still fail
        // the turn (the `.unwrap_or(subtype != "success")` fallback).
        let transcript = [
            r#"{"type":"system","subtype":"init","session_id":"s2"}"#,
            r#"{"type":"result","subtype":"error_during_execution","result":"boom"}"#,
        ];
        let mut ctx = TurnCtx::test_stub();
        let state = fold(&mut ctx, false, &transcript);
        assert!(state.saw_result);
        assert!(state.turn_errored);
    }

    #[test]
    fn errored_tool_result_flips_the_tool_part_to_error() {
        let transcript = [
            r#"{"type":"system","subtype":"init","session_id":"s3"}"#,
            r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","id":"call_1","name":"Bash","input":{"command":"false"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"call_1","is_error":true,"content":"exit 1"}]}}"#,
            r#"{"type":"result","subtype":"success","session_id":"s3","is_error":false}"#,
        ];
        let mut ctx = TurnCtx::test_stub();
        let state = fold(&mut ctx, false, &transcript);
        assert!(!state.turn_errored, "a failed tool is not a failed turn");
        let tool = ctx.assistant.parts[0].state.as_ref().unwrap();
        assert_eq!(tool.status, "error");
        assert_eq!(tool.error.as_deref(), Some("exit 1"));
        assert_eq!(tool.output, None);
    }

    #[test]
    fn plan_mode_texty_plan_flags_synthesize() {
        // Plan mode, no ExitPlanMode call — the model just wrote its plan as
        // text. saw_prompt stays false and the text is captured, so the run_turn
        // fallback (should_synthesize_plan) would synthesize a plan card.
        let transcript = [
            r#"{"type":"system","subtype":"init","session_id":"p1"}"#,
            r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"text","text":"Here is my plan: step one, step two."}]}}"#,
            r#"{"type":"result","subtype":"success","session_id":"p1","is_error":false}"#,
        ];
        let mut ctx = TurnCtx::test_stub();
        let state = fold(&mut ctx, false, &transcript);
        assert!(!state.saw_prompt);
        assert!(!state.turn_errored);
        assert!(should_synthesize_plan(
            true,
            state.saw_prompt,
            state.turn_errored,
            &state.last_text
        ));

        // An ExitPlanMode call instead sets saw_prompt and suppresses the card.
        let with_card = [
            r#"{"type":"assistant","message":{"id":"m2","content":[{"type":"tool_use","id":"c1","name":"ExitPlanMode","input":{"plan":"do it"}}]}}"#,
            r#"{"type":"result","subtype":"success","session_id":"p1","is_error":false}"#,
        ];
        let mut ctx = TurnCtx::test_stub();
        let state = fold(&mut ctx, false, &with_card);
        assert!(state.saw_prompt);
        assert!(!should_synthesize_plan(
            true,
            state.saw_prompt,
            state.turn_errored,
            &state.last_text
        ));
        // The ExitPlanMode surfaced as a plan prompt card, not a tool row.
        let card = ctx
            .assistant
            .parts
            .iter()
            .find(|p| p.kind == "prompt")
            .unwrap();
        assert_eq!(card.prompt.as_ref().unwrap().kind, "plan");
    }

    #[test]
    fn bridge_active_suppresses_exitplanmode_and_keeps_question_rows() {
        // With the bridge on, the CLI relays ExitPlanMode / AskUserQuestion as
        // held bridge cards. ExitPlanMode renders nothing; AskUserQuestion stays
        // a tool row the dashboard replaces with its card.
        let transcript = [
            r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","id":"c1","name":"ExitPlanMode","input":{"plan":"p"}}]}}"#,
            r#"{"type":"assistant","message":{"id":"m2","content":[{"type":"tool_use","id":"c2","name":"AskUserQuestion","input":{"questions":[{"question":"which?","header":"h","options":[]}]}}]}}"#,
            r#"{"type":"assistant","message":{"id":"m3","content":[{"type":"tool_use","id":"c3","name":"Bash","input":{"command":"ls"}}]}}"#,
            r#"{"type":"result","subtype":"success","session_id":"b1","is_error":false}"#,
        ];
        let mut ctx = TurnCtx::test_stub();
        let state = fold(&mut ctx, true, &transcript);
        assert!(state.saw_result);
        // Neither bridge-owned call sets saw_prompt (the bridge tracks that itself).
        assert!(!state.saw_prompt);
        let parts: Vec<_> = ctx
            .assistant
            .parts
            .iter()
            .map(|part| (part.kind.as_str(), part.id.as_str(), part.tool.as_deref()))
            .collect();
        assert_eq!(
            parts,
            [
                ("tool", "c2", Some("AskUserQuestion")),
                ("tool", "c3", Some("Bash"))
            ]
        );
    }

    #[test]
    fn assistant_usage_reports_summed_token_count_without_window() {
        let mut ctx = TurnCtx::test_stub();
        let event: Value = serde_json::from_str(
            r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"text","text":"hi"}],
                 "usage":{"input_tokens":3,"cache_creation_input_tokens":27557,"cache_read_input_tokens":100,"output_tokens":4}}}"#,
        )
        .unwrap();
        apply_event(&mut ctx, &mut TurnState::default(), &event);
        let usage = ctx.context_usage.expect("assistant usage reported");
        assert_eq!(usage.used_tokens, 3 + 27557 + 100 + 4);
        assert_eq!(usage.context_window, None);
    }

    #[test]
    fn cache_lifetime_follows_the_bucket_claude_wrote_and_survives_cache_hits() {
        let mut ctx = TurnCtx::test_stub();
        let assistant = |cache_creation: &str| -> Value {
            serde_json::from_str(&format!(
                r#"{{"type":"assistant","message":{{"id":"m1","content":[{{"type":"text","text":"hi"}}],
                     "usage":{{"input_tokens":3,"cache_creation_input_tokens":900,"cache_read_input_tokens":100,"output_tokens":4,
                       "cache_creation":{cache_creation}}}}}}}"#
            ))
            .unwrap()
        };
        let ttl = |ctx: &TurnCtx| ctx.context_usage.as_ref().unwrap().cache_ttl_secs;
        let warmed_at = |ctx: &TurnCtx| ctx.context_usage.as_ref().unwrap().cache_warmed_at;

        apply_event(
            &mut ctx,
            &mut TurnState::default(),
            &assistant(r#"{"ephemeral_5m_input_tokens":0,"ephemeral_1h_input_tokens":900}"#),
        );
        assert_eq!(ttl(&ctx), Some(3600));
        assert!(warmed_at(&ctx).is_some());

        // Backdate the stored warm time so a pure cache hit proves it refreshes the clock.
        ctx.context_usage.as_mut().unwrap().cache_warmed_at = Some(1);
        let pure_hit: Value = serde_json::from_str(
            r#"{"type":"assistant","message":{"id":"m2","content":[{"type":"text","text":"hi"}],
                 "usage":{"input_tokens":3,"cache_creation_input_tokens":0,"cache_read_input_tokens":100,"output_tokens":4,
                   "cache_creation":{"ephemeral_5m_input_tokens":0,"ephemeral_1h_input_tokens":0}}}}"#,
        )
        .unwrap();
        apply_event(&mut ctx, &mut TurnState::default(), &pure_hit);
        assert_eq!(
            ttl(&ctx),
            Some(3600),
            "a pure cache hit keeps the known lifetime"
        );
        assert!(
            warmed_at(&ctx).is_some_and(|at| at > 1),
            "a pure cache hit refreshes cache_warmed_at"
        );

        apply_event(
            &mut ctx,
            &mut TurnState::default(),
            &assistant(r#"{"ephemeral_5m_input_tokens":900,"ephemeral_1h_input_tokens":0}"#),
        );
        assert_eq!(ttl(&ctx), Some(300));

        // A new turn whose usage arrives only on `result` still refreshes the prior
        // turn's saved cache clock and updates the bucket if Claude switched it.
        ctx.context_usage.as_mut().unwrap().cache_warmed_at = Some(1);
        let result_only: Value = serde_json::from_str(
            r#"{"type":"result","subtype":"success","num_turns":1,
                 "usage":{"input_tokens":3,"cache_creation_input_tokens":900,"cache_read_input_tokens":100,"output_tokens":4,
                   "cache_creation":{"ephemeral_5m_input_tokens":0,"ephemeral_1h_input_tokens":900}}}"#,
        )
        .unwrap();
        apply_event(&mut ctx, &mut TurnState::default(), &result_only);
        assert_eq!(
            ttl(&ctx),
            Some(3600),
            "result-only fallback updates cache_ttl_secs even when a prior turn saved one"
        );
        assert!(
            warmed_at(&ctx).is_some_and(|at| at > 1),
            "result-only fallback refreshes cache_warmed_at from the prior turn"
        );

        // When an `assistant` event already warmed the cache this turn, the later
        // `result` event keeps that timestamp rather than advancing it.
        let mut turn = TurnState::default();
        apply_event(&mut ctx, &mut turn, &pure_hit);
        ctx.context_usage.as_mut().unwrap().cache_warmed_at = Some(42);
        apply_event(&mut ctx, &mut turn, &result_only);
        assert_eq!(
            warmed_at(&ctx),
            Some(42),
            "terminal result keeps the assistant event's warm time within the same turn"
        );
    }

    #[test]
    fn result_modelusage_supplies_window_and_keeps_assistant_tokens() {
        // Real shape captured 2026-07-22 from claude 2.1.197.
        let mut ctx = TurnCtx::test_stub();
        ctx.model = Some("claude-haiku-4-5".into());
        let assistant: Value = serde_json::from_str(
            r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"text","text":"hi"}],
                 "usage":{"input_tokens":3,"cache_creation_input_tokens":27557,"cache_read_input_tokens":0,"output_tokens":4}}}"#,
        )
        .unwrap();
        apply_event(&mut ctx, &mut TurnState::default(), &assistant);
        let result: Value = serde_json::from_str(
            r#"{"type":"result","subtype":"success","num_turns":1,
                "usage":{"input_tokens":3,"cache_creation_input_tokens":27557,"cache_read_input_tokens":0,"output_tokens":4,
                  "iterations":[{"input_tokens":3,"output_tokens":4,"cache_read_input_tokens":0,"cache_creation_input_tokens":27557,"type":"message"}]},
                "modelUsage":{"claude-haiku-4-5":{"inputTokens":3,"outputTokens":4,"cacheReadInputTokens":0,"cacheCreationInputTokens":27557,"costUSD":0.055137,"contextWindow":200000,"maxOutputTokens":32000}}}"#,
        )
        .unwrap();
        let done = apply_event(&mut ctx, &mut TurnState::default(), &result);
        assert!(done);
        let usage = ctx.context_usage.expect("result usage present");
        // The assistant already reported the tokens; result only adds the window.
        assert_eq!(usage.used_tokens, 3 + 27557 + 4);
        assert_eq!(usage.context_window, Some(200000));
    }

    #[test]
    fn subagent_assistant_usage_does_not_touch_the_meter() {
        // A Task subagent's message is a top-level `assistant` event with
        // `parent_tool_use_id` set; its (smaller) usage must NOT overwrite the
        // main session's occupancy.
        let mut ctx = TurnCtx::test_stub();
        let main: Value = serde_json::from_str(
            r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"text","text":"hi"}],
                 "usage":{"input_tokens":50000,"cache_creation_input_tokens":0,"cache_read_input_tokens":0,"output_tokens":100}}}"#,
        )
        .unwrap();
        apply_event(&mut ctx, &mut TurnState::default(), &main);
        let before = ctx.context_usage.clone().expect("main usage reported");
        assert_eq!(before.used_tokens, 50100);

        let subagent: Value = serde_json::from_str(
            r#"{"type":"assistant","parent_tool_use_id":"toolu_1","message":{"id":"m2","content":[{"type":"text","text":"sub"}],
                 "usage":{"input_tokens":10,"cache_creation_input_tokens":0,"cache_read_input_tokens":0,"output_tokens":2}}}"#,
        )
        .unwrap();
        apply_event(&mut ctx, &mut TurnState::default(), &subagent);
        assert_eq!(ctx.context_usage, Some(before));
    }

    #[test]
    fn result_with_pending_background_task_does_not_end_the_turn() {
        // A `result` that arrives while a spawned local_agent task is still
        // running is a segment boundary (the CLI auto-resumes with the
        // agent's report) — ending the turn there would drop that whole
        // continuation. The result AFTER the task's terminal notification is
        // the real end.
        let mut ctx = TurnCtx::test_stub();
        let mut state = TurnState::default();
        let spawn: Value = serde_json::from_str(
            r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","id":"toolu_1","name":"Agent","input":{"prompt":"go","run_in_background":true}}]}}"#,
        )
        .unwrap();
        assert!(!apply_event(&mut ctx, &mut state, &spawn));
        let started: Value = serde_json::from_str(
            r#"{"type":"system","subtype":"task_started","task_id":"t1","tool_use_id":"toolu_1","task_type":"local_agent"}"#,
        )
        .unwrap();
        assert!(!apply_event(&mut ctx, &mut state, &started));
        assert!(state.saw_background_task);

        // The immediate async-launch acknowledgement must not complete the
        // spawn part — the agent is still running and the row's every running
        // indicator keys off its status.
        let ack: Value = serde_json::from_str(
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_1","content":"Async agent launched successfully."}]}}"#,
        )
        .unwrap();
        assert!(!apply_event(&mut ctx, &mut state, &ack));
        let status = |ctx: &TurnCtx| {
            ctx.assistant.parts[0]
                .state
                .as_ref()
                .unwrap()
                .status
                .clone()
        };
        assert_eq!(status(&ctx), "running");

        let result: Value =
            serde_json::from_str(r#"{"type":"result","subtype":"success","is_error":false}"#)
                .unwrap();
        assert!(
            !apply_event(&mut ctx, &mut state, &result),
            "result with a pending task must not end the turn"
        );
        assert!(state.saw_result);
        assert!(!state.turn_errored);

        let notified: Value = serde_json::from_str(
            r#"{"type":"system","subtype":"task_notification","task_id":"t1","tool_use_id":"toolu_1","status":"completed"}"#,
        )
        .unwrap();
        assert!(!apply_event(&mut ctx, &mut state, &notified));
        assert_eq!(
            status(&ctx),
            "completed",
            "task_notification stamps the spawn part"
        );
        assert!(
            apply_event(&mut ctx, &mut state, &result),
            "the post-continuation result ends the turn"
        );
    }

    /// Claude Code 2.1.284's stream for a background Bash: the model replies
    /// with progress, the CLI emits a result, then resumes once the command ends.
    const BACKGROUND_BASH_STREAM: &[&str] = &[
        r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","id":"toolu_b","name":"Bash","input":{"command":"sleep 8; echo FINISHED-42","run_in_background":true}}]}}"#,
        r#"{"type":"system","subtype":"task_started","task_id":"b1","tool_use_id":"toolu_b","task_type":"local_bash","is_backgrounded":true}"#,
        r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_b","content":"Command running in background with ID: b1."}]}}"#,
        r#"{"type":"assistant","message":{"id":"m2","content":[{"type":"text","text":"The command is running in the background."}]}}"#,
        r#"{"type":"result","subtype":"success","is_error":false,"result":"The command is running in the background."}"#,
        r#"{"type":"system","subtype":"task_notification","task_id":"b1","tool_use_id":"toolu_b","status":"completed"}"#,
        r#"{"type":"system","subtype":"init","session_id":"s"}"#,
        r#"{"type":"assistant","message":{"id":"m3","content":[{"type":"text","text":"FINISHED-42"}]}}"#,
        r#"{"type":"result","subtype":"success","is_error":false,"result":"FINISHED-42"}"#,
    ];

    #[test]
    fn ordinary_chat_ends_at_reply_over_background_shell() {
        let mut ctx = TurnCtx::test_stub();
        let mut state = TurnState::default();
        let end = BACKGROUND_BASH_STREAM.iter().position(|line| {
            apply_event(&mut ctx, &mut state, &serde_json::from_str(line).unwrap())
        });
        assert_eq!(end, Some(4));
    }

    #[test]
    fn result_falls_back_to_last_iteration_when_no_assistant_usage() {
        let mut ctx = TurnCtx::test_stub();
        ctx.model = Some("claude-haiku-4-5".into());
        let result: Value = serde_json::from_str(
            r#"{"type":"result","subtype":"success",
                "usage":{"input_tokens":9,"cache_creation_input_tokens":0,"cache_read_input_tokens":0,"output_tokens":9,
                  "iterations":[
                    {"input_tokens":1,"output_tokens":1,"cache_read_input_tokens":0,"cache_creation_input_tokens":0},
                    {"input_tokens":40,"output_tokens":2,"cache_read_input_tokens":5,"cache_creation_input_tokens":3}]},
                "modelUsage":{"claude-haiku-4-5":{"inputTokens":40,"outputTokens":2,"cacheReadInputTokens":5,"cacheCreationInputTokens":3,"contextWindow":200000}}}"#,
        )
        .unwrap();
        apply_event(&mut ctx, &mut TurnState::default(), &result);
        let usage = ctx.context_usage.expect("result usage present");
        // Last iteration (40+2+5+3), not the aggregate.
        assert_eq!(usage.used_tokens, 40 + 2 + 5 + 3);
        assert_eq!(usage.context_window, Some(200000));
    }

    #[test]
    fn retry_activity_ignores_usage_persisted_from_a_previous_turn() {
        let mut ctx = TurnCtx::test_stub();
        ctx.context_usage = Some(ContextUsage {
            used_tokens: 123,
            context_window: Some(200000),
            ..Default::default()
        });
        let result = serde_json::json!({
            "type": "result",
            "subtype": "error",
            "is_error": true,
            "result": "Not logged in"
        });
        assert_eq!(
            report_result_usage(&mut ctx, &TurnState::default(), &result),
            None
        );
        assert_eq!(
            ctx.context_usage.expect("prior usage retained").used_tokens,
            123
        );
    }

    #[test]
    fn auth_status_requires_live_logged_in_result() {
        let bedrock = parse_auth_status(
            Some(0),
            br#"{"loggedIn":true,"authMethod":"third_party","apiProvider":"bedrock"}"#,
            1,
        );
        assert_eq!(bedrock.state, HarnessAuthState::Ready);
        assert_eq!(bedrock.method, Some("thirdParty"));
        assert_eq!(bedrock.provider.as_deref(), Some("bedrock"));
        assert_eq!(
            gate_oauth_version(bedrock, Some("2.0.0")).state,
            HarnessAuthState::Ready
        );

        let key = parse_auth_status(
            Some(0),
            br#"{"loggedIn":true,"authMethod":"api-key","apiProvider":"bedrock"}"#,
            2,
        );
        assert_eq!(key.method, Some("apiKey"));
        assert_eq!(key.provider.as_deref(), Some("bedrock"));
        let helper = parse_auth_status(
            Some(0),
            br#"{"loggedIn":true,"authMethod":"api_key_helper","apiProvider":"firstParty","apiKeySource":"ANTHROPIC_API_KEY"}"#,
            2,
        );
        assert_eq!(helper.method, Some("apiKey"));
        assert_eq!(
            gate_oauth_version(helper, None).state,
            HarnessAuthState::Ready
        );

        let signed_out = parse_auth_status(
            Some(1),
            br#"{"loggedIn":false,"authMethod":"none","apiProvider":"firstParty"}"#,
            3,
        );
        assert_eq!(signed_out.state, HarnessAuthState::NeedsLogin);
        assert!(login_eligible(&signed_out));
        assert_eq!(
            parse_auth_status(Some(1), br#"{"loggedIn":true}"#, 4).state,
            HarnessAuthState::Unknown
        );
        assert!(parse_auth_status(Some(0), b"not json", 5).failed_check);

        let oauth = parse_auth_status(
            Some(0),
            br#"{"loggedIn":true,"authMethod":"claude.ai","apiProvider":"firstParty"}"#,
            6,
        );
        assert_eq!(
            gate_oauth_version(oauth, None).state,
            HarnessAuthState::Unknown
        );
        let legacy = parse_auth_status(Some(0), br#"{"loggedIn":true}"#, 7);
        assert_eq!(
            gate_oauth_version(legacy, Some("2.0.0")).state,
            HarnessAuthState::Unsupported
        );
    }

    #[test]
    fn an_env_token_is_a_subscription_unless_an_api_credential_is_set() {
        if !crate::config::in_test_child(&[]) {
            return;
        }
        let home = crate::local::git::TemporaryDirectory::new("orx-claude-token").unwrap();
        let method = || {
            let status =
                br#"{"loggedIn":true,"authMethod":"oauth_token","apiProvider":"firstParty"}"#;
            let probe = apply_env_credential_override(
                parse_auth_status(Some(0), status, 1),
                Some(home.path()),
            );
            assert!(!probe.credential_conflict);
            let probe = gate_oauth_version(probe, Some("9.0.0"));
            assert_eq!(probe.state, HarnessAuthState::Ready);
            probe.method
        };
        assert_eq!(method(), None, "no token orx can see");

        std::env::set_var("CLAUDE_CODE_OAUTH_TOKEN", "sk-ant-oat-test");
        assert_eq!(method(), Some("oauth"), "a `claude setup-token`");

        let settings = home.path().join("settings.json");
        std::fs::write(&settings, r#"{"env":{"ANTHROPIC_AUTH_TOKEN":"gateway"}}"#).unwrap();
        assert_eq!(
            method(),
            Some("apiKey"),
            "a gateway token in Claude's settings"
        );

        std::fs::remove_file(&settings).unwrap();
        std::env::set_var("ANTHROPIC_AUTH_TOKEN", "sk-test");
        assert_eq!(method(), Some("apiKey"), "an ANTHROPIC_AUTH_TOKEN");
    }

    #[test]
    fn typed_auth_failure_is_not_rendered_as_assistant_output() {
        let mut ctx = TurnCtx::test_stub();
        let mut state = TurnState::default();
        let assistant = serde_json::json!({
            "type": "assistant",
            "error": "authentication_failed",
            "message": {
                "id": "msg_auth",
                "content": [{"type": "text", "text": "Not logged in · Please run /login"}],
                "usage": {"input_tokens": 0, "output_tokens": 0}
            }
        });
        assert!(!apply_event(&mut ctx, &mut state, &assistant));
        assert!(state.auth_failed);
        assert!(state.turn_errored);
        assert!(!state.had_activity);
        assert!(ctx.assistant.parts.is_empty());

        let result = serde_json::json!({
            "type": "result",
            "subtype": "success",
            "is_error": true,
            "terminal_reason": "api_error",
            "result": "Not logged in · Please run /login"
        });
        assert!(apply_event(&mut ctx, &mut state, &result));
        assert!(ctx.assistant.parts.is_empty());
    }
}
