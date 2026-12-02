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
        let (skills, (repo, playbook)) = tokio::task::spawn_blocking(move || {
            let skills = crate::local::user_skills::fingerprint(ClaudeCode.id());
            ensure_playbook(&project, &session_id, skills_dir).map(|paths| (skills, paths))
        })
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
            skills,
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

fn runs_as_root() -> bool {
    // SAFETY: getuid has no failure mode. Claude checks the real uid too.
    #[cfg(unix)]
    return unsafe { libc::getuid() } == 0;
    #[cfg(not(unix))]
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
                if let Some(steer) = ctx.pending_steer_sent_as(text) {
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
    let (skills, (repo, playbook)) = tokio::task::spawn_blocking(move || {
        let skills = crate::local::user_skills::fingerprint(ClaudeCode.id());
        ensure_playbook(&project, &session_id, skills_dir).map(|paths| (skills, paths))
    })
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
        skills,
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
