pub mod host;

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
use super::prepare_env;
use super::Adoption;
use super::{
    CompactOutcome, Harness, OneShot, OneShotQuality, OneShotReply, OneShotUsage, ResumeAction,
    TurnFailure, TurnOutcome, TurnResult, Waited, ORX_MAX_ATTEMPTS,
};
use crate::api::{
    find_part_mut, next_steer, upsert_preserving_children, Agent, AgentCaps, AgentSpec,
    BackgroundTasks, CompactInput, ContextUsage, DeliveryState, DetectInput, EndReason, FlushDue,
    HeldReply, HostEvents, InterruptOutcome, MessagePhase, OrxTools, PermissionDecision,
    PromptAnswer, SessionEvents, SessionRef, SteerMessage, Steering, TokenCounts, TurnInput,
    TurnSink, UsageSample, WirePart, WirePrompt, WireQuestionOption, WireToolState,
};
pub use crate::claude::host::{host, AuthSnapshot};
use crate::claude::host::{
    started_command, starts_segment, steer_uuid, SpawnConfig, SpawnSpec, TurnEvent,
};
use crate::native_store::{self, NativeStore};
use crate::usage::{remaining_percent, PlanExtraUsage, PlanWindow, Read, Snapshot, Unanswered};
use remote::keep::KeptHandle;
use std::sync::Arc;
use system::error::{anyhow, Result};
use system::shell_env::installs;

const CLAUDE_EFFORT_LEVELS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

const CLAUDE_ULTRACODE: &str = "ultracode";

const MIN_CLAUDE_VERSION: (u64, u64, u64) = (2, 1, 211);

const AUTH_STATUS_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthProbe {
    pub state: HarnessAuthState,
    pub method: Option<&'static str>,
    pub provider: Option<String>,
    subscription_type: Option<String>,
    pub sequence: u64,
    pub failed_check: bool,
    reported_method_present: bool,
    token: bool,
    pub credential_conflict: bool,
}

fn next_auth_sequence() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
}

pub fn auth_barrier_sequence() -> u64 {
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

pub fn login_eligible(probe: &AuthProbe) -> bool {
    login_eligible_state(
        probe.state,
        probe.method,
        probe.provider.as_deref(),
        probe.credential_conflict,
    )
}

pub fn login_eligible_state(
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

pub fn parse_auth_status(exit_code: Option<i32>, stdout: &[u8], sequence: u64) -> AuthProbe {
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

async fn probe_auth_at(bin: &Path, sequence: u64, home: Option<&Path>) -> AuthProbe {
    let mut cmd = probe_command(bin, home);
    cmd.args(["auth", "status", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    match super::detect::detect_spawn_output_timed(cmd, AUTH_STATUS_TIMEOUT).await {
        Some(Ok(out)) => parse_auth_status(out.status.code(), &out.stdout, sequence),
        _ => AuthProbe::unknown(sequence),
    }
}

pub(crate) fn apply_local_identity(
    info: &mut HarnessInfo,
    config_file: PathBuf,
    home: Option<&Path>,
) {
    let local_method = if home.is_some() { None } else { token_method() };
    if info.auth_method.is_none() {
        info.auth_method = local_method;
    }
    if info.account.is_none()
        && info.auth_method.is_none_or(|method| method == "oauth")
        && local_method.is_none_or(|method| method == "oauth")
    {
        info.account = read_json(config_file)
            .and_then(|config| config.get("oauthAccount").cloned())
            .and_then(|acct| nonempty_str(&acct, "emailAddress"));
    }
}

fn populate_account(
    info: &mut HarnessInfo,
    probe: &AuthProbe,
    config_file: PathBuf,
    creds_file: Option<PathBuf>,
) {
    if probe.token {
        return;
    }
    let tier = creds_file.and_then(|path| {
        read_json(path).and_then(|c| {
            c.get("claudeAiOauth")
                .and_then(|o| nonempty_str(o, "rateLimitTier"))
        })
    });
    let acct = read_json(config_file).and_then(|c| c.get("oauthAccount").cloned());
    if let Some(acct) = acct.as_ref() {
        info.account = nonempty_str(acct, "emailAddress");
        info.account_name =
            nonempty_str(acct, "displayName").or_else(|| nonempty_str(acct, "fullName"));
        info.org = nonempty_str(acct, "organizationName");
    }
    let acct_tier = acct
        .as_ref()
        .and_then(|a| a.get("organizationRateLimitTier")?.as_str());
    let billing_type = acct.as_ref().and_then(|a| nonempty_str(a, "billingType"));
    info.plan = billing_label(
        probe.subscription_type.as_deref(),
        tier.as_deref().or(acct_tier),
        billing_type.as_deref(),
    );
}

fn apply_claude_models(
    info: &mut HarnessInfo,
    home: &Path,
    catalog: Option<&Value>,
    ultracode: bool,
    snapshot: bool,
) {
    info.configured_model =
        configured_model(home).or_else(|| catalog.and_then(claude_default_model));
    let valid_catalog = catalog
        .and_then(|resp| resp.get("models"))
        .and_then(Value::as_array)
        .is_some();
    info.models = catalog
        .map(|resp| parse_claude_model_list(resp, ultracode))
        .unwrap_or_default();
    if !snapshot && !valid_catalog {
        info.models_failed = true;
        info.agent_note = Some(
            "Could not load Claude Code models. Re-check this agent or update Claude Code."
                .to_string(),
        );
    } else if !snapshot && info.models.is_empty() {
        info.catalog_empty = true;
    }
}

pub async fn detect_profile(
    base: &HarnessInfo,
    home: &Path,
    identity: crate::profiles::ProfileIdentity,
) -> HarnessInfo {
    let mut info = crate::profiles::profile_base(base, identity);
    if !info.installed || info.install_broken {
        return info;
    }
    let bin = info.bin_path.as_deref().map(Path::new);
    let (probe, ultracode) = match bin {
        Some(bin) => {
            let (probe, ultracode) =
                probe_auth_and_ultracode(bin, next_auth_sequence(), Some(home)).await;
            (
                gate_oauth_version(probe, info.version.as_deref()),
                ultracode,
            )
        }
        None => (AuthProbe::unknown(0), false),
    };
    let catalog = match bin {
        Some(bin) if probe.state == HarnessAuthState::Ready => {
            claude_models_response(bin.to_path_buf(), Some(home.to_path_buf())).await
        }
        _ => None,
    };
    info.authenticated = probe.state == HarnessAuthState::Ready;
    info.supports_steering = info.authenticated;
    info.auth_state = probe.state;
    info.auth_method = probe.method;
    info.auth_provider = probe.provider.clone();
    info.auth_check_failed = probe.failed_check;
    info.needs_config_repair = probe.credential_conflict;
    info.agent_ready = info.ready();
    if info.authenticated {
        populate_account(
            &mut info,
            &probe,
            home.join(".claude.json"),
            Some(home.join(".credentials.json")),
        );
        apply_claude_models(&mut info, home, catalog.as_ref(), ultracode, false);
        let configured = info.configured_model.take();
        crate::resolve_model(&mut info, configured.as_deref());
    } else if info.auth_state == HarnessAuthState::Unknown && !probe.token {
        apply_local_identity(&mut info, home.join(".claude.json"), Some(home));
    }
    info
}

fn auth_failure_note(
    state: HarnessAuthState,
    method: Option<&str>,
    provider: Option<&str>,
    conflict: bool,
    runtime_rejected: bool,
) -> String {
    match state {
        _ if conflict && state != HarnessAuthState::Unknown => "Claude Code reports a subscription login while an Anthropic environment credential is set. Fix or unset that credential, then re-check this agent.",
        _ if runtime_rejected => auth_recovery_note(method, provider),
        HarnessAuthState::Unsupported => "Update Claude Code to 2.1.211 or newer, then re-check this agent.",
        HarnessAuthState::Unknown if conflict => "Claude Code could not verify the effective `ANTHROPIC_API_KEY` or `ANTHROPIC_AUTH_TOKEN`. Fix or unset it, then re-check this agent.",
        HarnessAuthState::Unknown => "Open a terminal and run `claude auth status`, then re-check this agent.",
        HarnessAuthState::NeedsLogin | HarnessAuthState::Ready => auth_recovery_note(method, provider),
    }
    .into()
}

pub fn overlay_auth(info: &mut HarnessInfo, snapshot: &AuthSnapshot) {
    if !info.installed || info.install_broken || info.catalog_pending {
        return;
    }
    if !snapshot.runtime_rejected
        && (snapshot.sequence == 0
            || snapshot.state == info.auth_state
            || (snapshot.state == HarnessAuthState::Ready
                && snapshot.auth_check_failed
                && info.auth_state != HarnessAuthState::Ready)
            || (snapshot.state == HarnessAuthState::Unknown && !snapshot.credential_conflict))
    {
        return;
    }
    let ready = snapshot.state == HarnessAuthState::Ready && !snapshot.runtime_rejected;
    info.auth_state = snapshot.state;
    info.auth_method = snapshot.method;
    info.auth_provider = snapshot.provider.clone();
    info.needs_config_repair = snapshot.credential_conflict;
    info.authenticated = ready;
    info.agent_ready = ready;
    info.auth_check_failed = !ready && snapshot.auth_check_failed;
    info.login_eligible = !snapshot.auth_check_failed
        && !snapshot.runtime_rejected
        && login_eligible_state(
            snapshot.state,
            snapshot.method,
            snapshot.provider.as_deref(),
            snapshot.credential_conflict,
        );
    info.account = None;
    info.account_name = None;
    info.org = None;
    info.plan = None;
    if ready {
        info.agent_note = None;
        return;
    }
    info.models.clear();
    info.default_model = None;
    info.agent_note = Some(auth_failure_note(
        snapshot.state,
        snapshot.method,
        snapshot.provider.as_deref(),
        snapshot.credential_conflict,
        snapshot.runtime_rejected,
    ));
}

fn apply_env_credential_override(mut probe: AuthProbe) -> AuthProbe {
    if probe.token {
        probe.method = token_method();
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

fn token_method() -> Option<&'static str> {
    let home = native_store::claude_home(NativeStore::Legacy);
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
    apply_env_credential_override(probe_auth_at(bin, sequence, None).await)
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

pub async fn current_auth_state() -> AuthProbe {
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

pub fn auth_recovery_note(method: Option<&str>, provider: Option<&str>) -> &'static str {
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

fn external_provider(method: Option<&str>, provider: Option<&str>) -> bool {
    method == Some("thirdParty") || provider.is_some_and(|provider| provider != "firstParty")
}

async fn probe_auth_and_ultracode(
    bin: &Path,
    sequence: u64,
    home: Option<&Path>,
) -> (AuthProbe, bool) {
    let mut cmd = probe_command(bin, home);
    cmd.args(["--effort", CLAUDE_ULTRACODE, "auth", "status", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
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
        probe = probe_auth_at(bin, sequence, home).await;
    }
    if home.is_none() {
        probe = apply_env_credential_override(probe);
    }
    (probe, ultracode)
}

fn launch_settings(profile: bool) -> Value {
    if !profile {
        return json!({});
    }

    let mut settings = json!({"apiKeyHelper": "", "env": {}});
    for key in CLAUDE_CREDENTIAL_VARS.into_iter().chain([
        "ANTHROPIC_BASE_URL",
        "ANTHROPIC_CUSTOM_HEADERS",
        "CLAUDE_CODE_OAUTH_TOKEN",
        "CLAUDE_CODE_USE_BEDROCK",
        "CLAUDE_CODE_USE_VERTEX",
        "CLAUDE_CODE_USE_FOUNDRY",
    ]) {
        settings["env"][key] = json!("");
    }
    settings
}

pub fn profile_args() -> [String; 2] {
    ["--settings".into(), launch_settings(true).to_string()]
}

fn probe_command(bin: &Path, home: Option<&Path>) -> Command {
    let mut cmd = system::process::tokio_command(bin);
    prepare_env(&mut cmd);
    if let Some(home) = home {
        cmd.args(profile_args())
            .env("CLAUDE_CONFIG_DIR", home)
            .env("CLAUDE_SECURESTORAGE_CONFIG_DIR", home);
    }
    cmd
}

async fn claude_models_response(bin: PathBuf, home: Option<PathBuf>) -> Option<Value> {
    claude_control(bin, home, json!({ "subtype": "list_models" }))
        .await
        .ok()?
        .ok()
}

async fn claude_control(
    bin: PathBuf,
    home: Option<PathBuf>,
    request: Value,
) -> std::result::Result<std::result::Result<Value, Value>, Unanswered> {
    let (answered, answer) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let permit = super::detect::detect_spawn_permit().await;
        if answered.is_closed() {
            return;
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        let mut cmd = probe_command(&bin, home.as_deref());
        cmd.args([
            "--print",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
        ]);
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
        system::process::let_probe_exit(child, lines.into_inner()).await;
        drop(permit);
    });
    answer.await.unwrap_or(Err(Unanswered::Closed))
}

pub async fn read_plan(bin: PathBuf, home: Option<PathBuf>, subscription: bool) -> Read {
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

async fn claude_spec_probes(bin: PathBuf, sequence: u64) -> (AuthProbe, bool, Option<Value>) {
    let login_evidence = has_oauth_credentials() || has_api_credential();
    let models = login_evidence.then(|| {
        tokio::spawn(super::detect::timed_probe(
            "claude-code",
            "models",
            claude_models_response(bin.clone(), None),
        ))
    });
    let (auth, ultracode) = super::detect::timed_probe(
        "claude-code",
        "auth+ultracode",
        probe_auth_and_ultracode(&bin, sequence, None),
    )
    .await;
    let models = match models {
        Some(task) if auth.state == HarnessAuthState::Ready => task.await.ok().flatten(),
        Some(task) => {
            task.abort();
            let _ = task.await;
            None
        }
        None if auth.state == HarnessAuthState::Ready => {
            super::detect::timed_probe("claude-code", "models", claude_models_response(bin, None))
                .await
        }
        None => None,
    };
    (auth, ultracode, models)
}

fn configured_model(home: &Path) -> Option<String> {
    system::shell_env::var("ANTHROPIC_MODEL")
        .and_then(|model| model.into_string().ok())
        .or_else(|| {
            read_json(home.join("settings.json"))
                .and_then(|settings| settings["model"].as_str().map(str::to_owned))
        })
        .filter(|model| super::concrete_model(model))
}

pub fn claude_default_model(result: &Value) -> Option<String> {
    result["models"]
        .as_array()?
        .iter()
        .find(|m| m["value"] == "default")?["resolvedModel"]
        .as_str()
        .map(str::to_owned)
}

fn parse_claude_model_list(result: &Value, ultracode: bool) -> Vec<ModelInfo> {
    let Some(models) = result.get("models").and_then(Value::as_array) else {
        return Vec::new();
    };
    models
        .iter()
        .filter_map(|m| {
            let value = m.get("value").and_then(Value::as_str)?;
            if !crate::concrete_model(value) {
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

pub const CLAUDE_ENTRYPOINT: &str = "openresearch";

pub(super) const CLAUDE_CREDENTIAL_VARS: [&str; 2] = ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"];

fn has_api_credential() -> bool {
    CLAUDE_CREDENTIAL_VARS
        .iter()
        .any(|key| super::detect::api_key(key).is_some())
}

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

async fn claude_one_shot(bin: &Path, request: OneShot<'_>) -> Result<String> {
    let out = claude_one_shot_output(bin, request, &[]).await?;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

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
    let mut settings = launch_settings(request.profile.is_some());
    settings["disableAllHooks"] = json!(true);

    let mut cmd = system::process::tokio_command(bin);
    cmd.args([
        "-p",
        request.prompt,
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
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .kill_on_drop(true)
    .current_dir(std::env::temp_dir());
    prepare_env(&mut cmd);
    cmd.env("CLAUDE_CODE_ENTRYPOINT", CLAUDE_ENTRYPOINT);
    let (home, name) = if let Some(profile) = request.profile {
        crate::profiles::home(profile, "claude-code")?;
        let env = crate::profiles::login_env(profile)?;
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
    cmd.env(
        "CLAUDE_CONFIG_DIR",
        native_store::prepare_claude_one_shot(&home, name)?,
    );
    cmd.env("NO_COLOR", "1");
    let deadline = tokio::time::Instant::now() + request.timeout;
    let out = system::process::agent_output_by(cmd.spawn()?, deadline)
        .await
        .ok_or_else(|| anyhow!("timed out after {}s", request.timeout.as_secs()))??;
    if !out.status.success() {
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

pub(super) fn claude_candidates() -> Vec<PathBuf> {
    let own = system::config::home_dir().map(|home| home.join(".claude").join("local"));
    installs("claude", own)
}

pub fn find_claude() -> Option<PathBuf> {
    super::detect::selected_bin("claude-code", claude_candidates())
}

pub(super) async fn find_claude_working() -> Option<(PathBuf, super::detect::BinProbe)> {
    super::detect::select_working("claude-code", claude_candidates(), Some(MIN_CLAUDE_VERSION))
        .await
}

impl ClaudeCode {
    async fn detect_at(&self, snapshot: bool) -> Option<HarnessInfo> {
        let mut info = HarnessInfo::new(self.id(), self.name());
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
                if probe.method == Some("oauth") {
                    populate_account(
                        &mut info,
                        &probe,
                        native_store::claude_config_file(),
                        (!cfg!(target_os = "macos")).then(|| {
                            native_store::claude_home(NativeStore::Legacy).join(".credentials.json")
                        }),
                    );
                }
            } else if info.auth_state == HarnessAuthState::Unknown && !probe.token {
                apply_local_identity(&mut info, native_store::claude_config_file(), None);
            }
        }

        info.agent_ready = info.ready();
        if info.agent_ready {
            info.supports_steering = true;
            let home = crate::native_store::claude_home(crate::native_store::NativeStore::Legacy);
            apply_claude_models(&mut info, &home, spec_models.as_ref(), ultracode, snapshot);
        } else if info.install_broken {
            info.agent_note = Some(info.broken_note("Reinstall it"));
        } else if info.installed {
            info.agent_note = Some(auth_failure_note(
                info.auth_state,
                info.auth_method,
                info.auth_provider.as_deref(),
                info.needs_config_repair,
                false,
            ));
        } else {
            info.agent_note =
                Some("Install Claude Code, then sign in with `claude auth login`.".to_string());
        }
        Some(info)
    }
}

const CLAUDE_COMPACT_TIMEOUT: Duration = Duration::from_secs(180);

static SPEC: AgentSpec = AgentSpec {
    id: std::borrow::Cow::Borrowed("claude-code"),
    name: std::borrow::Cow::Borrowed("Claude Code"),
    caps: AgentCaps {
        steering: true,
        resume: true,
        compaction: true,
        one_shot_without_tools: true,
        forks_at_message: true,
        fresh_branches: false,
        requires_model: false,
    },
};

#[async_trait]
impl Agent for ClaudeCode {
    fn spec(&self) -> &AgentSpec {
        &SPEC
    }

    async fn detect(&self, input: &DetectInput) -> Option<HarnessInfo> {
        self.detect_at(input.snapshot).await
    }

    async fn run_turn(&self, input: TurnInput, sink: &mut dyn TurnSink) -> TurnResult {
        let steering = sink.take_steering();
        let mut ctx = Turn {
            input,
            sink,
            steering,
        };
        run_turn(&mut ctx)
            .await
            .map(|()| TurnOutcome::Completed)
            .map_err(|error| TurnFailure::adapter(error, ctx.delivery_state()))
    }

    async fn answer(
        &self,
        session: &SessionRef,
        prompt: &WirePrompt,
        answer: &PromptAnswer,
    ) -> Result<ResumeAction> {
        let events = &session.events;
        if let Some(native_id) = &prompt.native_id {
            if !events.is_busy().await {
                events.resolve_zombie_prompt(&answer.prompt_id);
                return Err(anyhow!("this approval is no longer pending"));
            }
            let note = answer.note.as_deref().filter(|s| !s.trim().is_empty());
            return match (prompt.kind.as_str(), answer.approve) {
                ("permission", true) => {
                    events.settle_permission(
                        native_id,
                        PermissionDecision::Allow {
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
                    events.settle_permission(native_id, PermissionDecision::Deny { message })?;
                    Ok(ResumeAction::Handled { plan_mode: None })
                }
                ("plan", false) => {
                    let (message, _) = synthesize_resume("plan", answer);
                    events.settle_permission(native_id, PermissionDecision::Deny { message })?;
                    Ok(ResumeAction::Handled { plan_mode: None })
                }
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
                    events.settle_permission(
                        native_id,
                        PermissionDecision::Allow {
                            updated_input: Some(input),
                        },
                    )?;
                    Ok(ResumeAction::Handled { plan_mode: None })
                }
                _ => Err(anyhow!("unsupported prompt kind for a bridge card")),
            };
        }

        if prompt.kind == "permission" && !answer.approve {
            return Ok(ResumeAction::Nothing);
        }
        if prompt.kind == "plan"
            && !answer.approve
            && answer.note.as_deref().is_none_or(|s| s.trim().is_empty())
        {
            return Ok(ResumeAction::Nothing);
        }
        let (text, mode) = synthesize_resume(&prompt.kind, answer);
        check_full_access(match mode {
            Some(mode) => Some(mode),
            None => events.permission_mode()?,
        })?;
        if text.trim().is_empty() {
            return Err(anyhow!("no answer provided"));
        }
        Ok(ResumeAction::SendMessage {
            text,
            mode,
            plan_mode: None,
        })
    }

    async fn interrupt(
        &self,
        session_id: &str,
        _native_session_id: Option<&str>,
        _steers: &[String],
    ) -> InterruptOutcome {
        host().interrupt_session(session_id).await;
        InterruptOutcome::default()
    }

    async fn adopt(&self, adoption: Adoption, events: Arc<dyn SessionEvents>) -> Result<()> {
        host().adopt(adoption, events).await
    }

    async fn compact(
        &self,
        input: CompactInput,
        events: Arc<dyn SessionEvents>,
    ) -> Result<CompactOutcome> {
        let Some(native_id) = input.native_session_id.clone() else {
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
        if input.profile.is_some() && native_session.store == NativeStore::Legacy {
            return Ok(CompactOutcome::Fallback);
        }
        let (skills, (repo, playbook)) = session_files(events.as_ref()).await?;
        let spec = SpawnSpec {
            session_id: input.session_id.clone(),
            repo,
            playbook,
            resume: Some(native_id),
            fork_at: None,
            config: SpawnConfig {
                permission_mode: input.permission_mode,
                effort: claude_effort(input.reasoning_level.as_deref()).map(str::to_string),
                model: input.model.clone(),
                native_store: native_session.store,
                profile: input.profile.clone(),
                alphaxiv_signed_in: account::alphaxiv::signed_in(),
                bridge_active: uses_permission_bridge(input.permission_mode)
                    && events.up_port().is_some(),
                bin: find_claude(),
            },
            skills,
            tools: input.tools,
            events,
        };
        host().compact_session(spec, CLAUDE_COMPACT_TIMEOUT).await?;
        Ok(CompactOutcome::Native)
    }

    async fn one_shot(&self, request: OneShot<'_>, tools: bool) -> Result<OneShotReply> {
        let bin = find_claude().ok_or_else(|| anyhow!("{} is not installed", SPEC.name))?;
        if tools {
            let text = claude_one_shot(&bin, request).await?;
            Ok(OneShotReply { text, usage: None })
        } else {
            claude_one_shot_reply(&bin, request).await
        }
    }

    async fn end_session(&self, session_id: &str, why: EndReason) {
        match why {
            EndReason::Deleted => host().forget_session(session_id).await,
            EndReason::Ended | EndReason::Moved => host().kill_session(session_id).await,
        }
    }

    async fn shutdown(&self) {
        host().shutdown().await;
    }

    fn start(&self, events: Arc<dyn HostEvents>) {
        let claude = host().clone();
        claude.start_reaper();
        tokio::spawn(async move {
            let mut delay = std::time::Duration::from_secs(5);
            let mut observed_generation = claude.auth_snapshot().generation;
            loop {
                tokio::time::sleep(delay).await;
                let before = claude.auth_snapshot();
                if before.generation != observed_generation {
                    observed_generation = before.generation;
                    if claude.claim_auth_announcement(before.generation) {
                        events.auth_changed(&SPEC.id, before.state);
                    }
                }
                if events.catalog_filling()
                    || before.runtime_rejected
                    || matches!(
                        before.state,
                        HarnessAuthState::Ready | HarnessAuthState::Unsupported
                    ) && !before.auth_check_failed
                {
                    delay = std::time::Duration::from_secs(5);
                    continue;
                }
                let probe = current_auth_state().await;
                let changed = claude.observe_auth_probe(&probe);
                let after = claude.auth_snapshot();
                if after.generation != observed_generation {
                    observed_generation = after.generation;
                    if claude.claim_auth_announcement(after.generation) {
                        events.auth_changed(&SPEC.id, after.state);
                    }
                } else if changed {
                    events.catalog_changed();
                }
                delay = if after.auth_check_failed {
                    (delay * 2).min(std::time::Duration::from_secs(60))
                } else {
                    std::time::Duration::from_secs(5)
                };
            }
        });
    }

    fn check_mode(&self, mode: PermissionMode) -> Result<()> {
        check_full_access(Some(mode))
    }

    async fn stop_idle(&self, session_id: &str) -> Result<()> {
        host().stop_idle(session_id).await
    }

    async fn held_reply(&self, session_id: &str) -> Option<Arc<dyn HeldReply>> {
        let live = host().live(session_id).await?;
        Some(live)
    }

    async fn background_tasks(&self) -> Vec<BackgroundTasks> {
        host().background_tasks().await
    }

    async fn stop_background(&self, session_id: &str, task_id: &str) -> Result<bool> {
        host().stop_task(session_id, task_id).await
    }

    async fn interrupt_background(&self, session_id: &str) -> bool {
        host().interrupt_background(session_id).await
    }
}

#[async_trait]
impl Harness for ClaudeCode {
    fn id(&self) -> &'static str {
        &SPEC.id
    }

    fn name(&self) -> &'static str {
        &SPEC.name
    }

    fn supports_chat(&self) -> bool {
        true
    }

    fn agent(&self) -> Option<&dyn Agent> {
        Some(self)
    }

    fn supports_compaction(&self) -> bool {
        SPEC.caps.compaction
    }

    fn supports_resume(&self) -> bool {
        SPEC.caps.resume
    }

    fn supports_steering(&self) -> bool {
        SPEC.caps.steering
    }

    async fn run_one_shot(&self, request: OneShot<'_>) -> Result<String> {
        Ok(Agent::one_shot(self, request, true).await?.text)
    }

    fn one_shot_honours_model(&self) -> bool {
        false
    }

    fn runs_without_tools(&self) -> bool {
        SPEC.caps.one_shot_without_tools
    }

    async fn one_shot_without_tools(&self, request: OneShot<'_>) -> Result<OneShotReply> {
        Agent::one_shot(self, request, false).await
    }

    fn options(&self) -> HarnessOptions {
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
            .with_reasoning_levels(&CLAUDE_EFFORT_LEVELS)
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

async fn session_files(events: &dyn SessionEvents) -> Result<(Option<u64>, (PathBuf, PathBuf))> {
    let skills = tokio::task::spawn_blocking(|| crate::hooks::hooks().skills_fingerprint(&SPEC.id))
        .await
        .map_err(|error| anyhow!("playbook task failed: {error}"))?;
    let files = events
        .playbook_file(ClaudeCode.session_skills_dir())
        .await?;
    Ok((skills, files))
}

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
        let label = key.rsplit_once('@').map_or(key.as_str(), |(name, _)| name);
        let Some(installs) = installs.as_array() else {
            continue;
        };
        for install in installs {
            let Some(path) = install.get("installPath").and_then(|v| v.as_str()) else {
                continue;
            };
            let root = PathBuf::from(path);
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

fn plugin_skill_roots(root: &Path) -> Vec<PathBuf> {
    let Ok(real_root) = root.canonicalize() else {
        return Vec::new();
    };
    let manifest = root.join(".claude-plugin/plugin.json");
    let declared = if manifest.exists() {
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
    let skills = root.join("skills");
    if skills.is_dir() {
        dirs.push(skills);
    }
    for dir in declared.into_iter().map(|path| root.join(path)) {
        let inside = dir
            .canonicalize()
            .is_ok_and(|real| real.starts_with(&real_root));
        if inside && dir.is_dir() && !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    dirs
}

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

pub fn claude_permission_mode(mode: Option<PermissionMode>) -> &'static str {
    match mode.unwrap_or(PermissionMode::Auto) {
        PermissionMode::Ask => "manual",
        PermissionMode::AcceptEdits => "acceptEdits",
        PermissionMode::Plan => "plan",
        PermissionMode::Auto => "auto",
        PermissionMode::Bypass => "bypassPermissions",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FullAccess {
    Allowed,
    NeedsRootConsent,
    RootConsented,
}

pub fn full_access() -> FullAccess {
    if !runs_as_root() {
        FullAccess::Allowed
    } else if system::settings::claude_root_full_access() {
        FullAccess::RootConsented
    } else {
        FullAccess::NeedsRootConsent
    }
}

#[derive(Debug)]
pub struct RootBypassUnconfirmed;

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

pub fn check_full_access(mode: Option<PermissionMode>) -> Result<()> {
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

pub fn uses_permission_bridge(mode: Option<PermissionMode>) -> bool {
    matches!(
        mode.unwrap_or(PermissionMode::Auto),
        PermissionMode::Ask
            | PermissionMode::AcceptEdits
            | PermissionMode::Plan
            | PermissionMode::Auto
            | PermissionMode::Bypass
    )
}

const MCP_CONFIG_DIR_REL: &str = ".openresearch/agent";

const UNRENDERED_SKILLS: &[&str] = &[
    "artifact-design",
    "artifact-diagramming",
    "artifact-capabilities",
    "anthropic-skills:morning",
];

fn chat_settings(plan: bool, tools: &OrxTools, profile: bool) -> Result<String> {
    let orx = system::paths::spawnable_exe()
        .map_err(|e| anyhow!("cannot resolve orx binary path for native hooks: {e}"))?;
    let hook = serde_json::json!([{
        "type": "command",
        "command": format!(
            "{} plan-gate",
            remote::ssh::sh_quote(&orx.to_string_lossy())
        ),
    }]);
    let mut hooks = Vec::new();
    if plan {
        hooks.push(serde_json::json!({"matcher":"Bash","hooks":hook}));
        hooks.push(serde_json::json!({"matcher":"ExitPlanMode","hooks":hook}));
    }
    let allow: Vec<_> = tools
        .alphaxiv_read_tools
        .iter()
        .map(|name| format!("mcp__alphaxiv__{name}"))
        .collect();
    let ask: Vec<_> = tools
        .alphaxiv_write_tools
        .iter()
        .map(|name| format!("mcp__alphaxiv__{name}"))
        .collect();
    let mut settings = launch_settings(profile);
    settings["hooks"] = json!({"PreToolUse": hooks});
    settings["permissions"] = json!({"allow": allow, "ask": ask});
    settings["skillOverrides"] = UNRENDERED_SKILLS
        .iter()
        .map(|name| ((*name).to_owned(), json!("off")))
        .collect::<serde_json::Map<_, _>>()
        .into();
    if cfg!(debug_assertions) {
        if let Ok(checkout) =
            system::paths::canonicalize(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        {
            let checkout = checkout.to_string_lossy();
            settings["claudeMdExcludes"] =
                serde_json::json!([format!("{checkout}/*"), format!("{checkout}/.claude/**")]);
        }
    }
    Ok(settings.to_string())
}

pub fn write_mcp_config(
    repo: &std::path::Path,
    session_id: &str,
    agent_token: &str,
    gate: Option<(u16, &str)>,
) -> Result<PathBuf> {
    let orx = system::paths::spawnable_exe()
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
            "alwaysLoad": true,
            "env": {
                "ORX_UP_PORT": up_port.to_string(),
                "ORX_SESSION_ID": session_id,
                "ORX_GATE_TOKEN": token,
                "ORX_AGENT_TOKEN": agent_token,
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
    system::atomic_write_with_mode(
        &path,
        &serde_json::to_vec_pretty(&config).unwrap(),
        Some(0o600),
    )
    .map_err(|e| anyhow!("cannot protect {}: {e}", path.display()))?;
    Ok(path)
}

fn claude_effort(level: Option<&str>) -> Option<&str> {
    level.filter(|l| *l != REASONING_DEFAULT_ID)
}

pub fn synthesize_resume(kind: &str, req: &PromptAnswer) -> (String, Option<PermissionMode>) {
    let note = req.note.as_deref().filter(|s| !s.trim().is_empty());
    let chosen = req.resume_mode.as_deref().and_then(PermissionMode::from_id);
    match kind {
        "plan" if req.approve => {
            let mut text = "The user approved the plan. Proceed with implementing it.".to_string();
            if let Some(note) = note {
                text.push_str(&format!("\n\nAdditional guidance: {note}"));
            }
            (text, chosen.or(Some(PermissionMode::Auto)))
        }
        "plan" => {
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
        _ => (req.contextualized_answer(req.plain_answer_text()), None),
    }
}

pub fn should_synthesize_plan(
    plan_mode: bool,
    saw_prompt: bool,
    errored: bool,
    final_text: &str,
) -> bool {
    plan_mode && !saw_prompt && !errored && !final_text.trim().is_empty()
}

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

pub const SKIPPED_QUESTION_MESSAGE: &str =
    "The user skipped this question. Do not retry it or treat it as answered.";

fn question_answer_input(prompt: &WirePrompt, answer: &PromptAnswer) -> Result<Value> {
    let mut input = prompt
        .tool_input
        .clone()
        .ok_or_else(|| anyhow!("question input is missing"))?;
    if !answer.approve {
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

pub fn question_prompt(name: &str, input: Option<&Value>) -> Option<WirePrompt> {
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

fn normalize_input(input: &Value) -> Value {
    let mut input = input.clone();
    if let Some(obj) = input.as_object_mut() {
        if let Some(fp) = obj.get("file_path").cloned() {
            obj.entry("filePath").or_insert(fp);
        }
    }
    input
}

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

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct TurnState {
    bridge_active: bool,
    saw_result: bool,
    saw_prompt: bool,
    turn_errored: bool,
    auth_failed: bool,
    usage_limited: bool,
    model_limited: bool,
    had_activity: bool,
    cache_warmed_this_turn: bool,
    cache_ttl_seen_this_turn: bool,
    #[serde(skip)]
    last_text: String,
    native_session_id: Option<String>,
    native_message_id: Option<String>,
    stream_mid: Option<String>,
    sub_stream_mid: std::collections::HashMap<String, String>,
    assistant_blocks_seen: HashMap<String, usize>,
    pending_tasks: HashMap<String, PendingTask>,
    saw_background_task: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PendingTask {
    tool_use_id: Option<String>,
}

struct Turn<'a> {
    input: TurnInput,
    sink: &'a mut dyn TurnSink,
    steering: Option<Steering>,
}

impl std::ops::Deref for Turn<'_> {
    type Target = TurnInput;

    fn deref(&self) -> &TurnInput {
        &self.input
    }
}

impl std::ops::DerefMut for Turn<'_> {
    fn deref_mut(&mut self) -> &mut TurnInput {
        &mut self.input
    }
}

impl Turn<'_> {
    fn parts(&mut self) -> &mut Vec<WirePart> {
        self.sink.parts()
    }

    fn flush_at(&mut self, keeper: &KeptHandle, offset: u64, state: &impl Serialize) -> Result<()> {
        let state = serde_json::to_value(state)?;
        self.sink.checkpoint(keeper, offset, &state)
    }

    fn maybe_flush_at(&mut self, keeper: &KeptHandle, offset: u64, state: &impl Serialize) {
        match serde_json::to_value(state) {
            Ok(state) => self.sink.maybe_checkpoint(keeper, offset, &state),
            Err(error) => eprintln!("orx up: could not save turn {}: {error:#}", self.turn_id),
        }
    }

    fn delivery_state(&self) -> DeliveryState {
        self.sink.delivery()
    }

    fn mark_terminal_failure(&mut self, kind: &str, message: impl Into<String>) {
        self.sink.fail(kind, message.into());
    }

    fn mark_setup_failure(&mut self, kind: &'static str, error: &system::error::Error) {
        self.sink.fail_setup(kind, error);
    }

    fn mark_delivery(&mut self, delivery: DeliveryState) {
        self.sink.mark_delivery(delivery);
    }

    fn persist_delivery(&mut self, delivery: DeliveryState) -> Result<()> {
        self.sink.persist_delivery(delivery)
    }

    fn flush_due(&self) -> FlushDue {
        self.sink.flush_due()
    }

    fn push_error(&mut self, message: String) {
        self.sink.push_error(message);
    }

    fn report_usage(&mut self, usage: ContextUsage) {
        self.sink.context_usage(usage);
    }

    fn pending_steer(&self, sent: impl Fn(&SteerMessage) -> bool) -> Option<SteerMessage> {
        self.sink.pending_steer(&sent)
    }

    fn record_steer(&mut self, steer: &SteerMessage) {
        self.sink.record_steer(steer);
    }

    fn schedule_orx_retry(&mut self, explicit: Option<Duration>) -> Option<(u32, Duration)> {
        self.sink.schedule_retry(explicit)
    }

    fn orx_retry_remaining(&self) -> Option<Duration> {
        self.sink.retry_remaining()
    }

    fn show_retry_status(
        &mut self,
        owner: &str,
        reason: &str,
        attempt: i64,
        max_attempts: Option<i64>,
        next_retry_at: Option<i64>,
    ) {
        self.sink
            .show_retry(owner, reason, attempt, max_attempts, next_retry_at);
    }

    fn clear_retry_status(&mut self) {
        self.sink.clear_retry();
    }

    fn upsert_part(&mut self, part: WirePart) {
        self.sink.upsert(part);
    }

    fn append_part_text(&mut self, part_id: &str, delta: &str) {
        self.sink.append(part_id, delta);
    }

    fn upsert_child(&mut self, parent_id: &str, part: WirePart) {
        self.sink.clear_retry();
        if let Some(parent) = find_part_mut(self.parts(), parent_id) {
            upsert_preserving_children(&mut parent.children, part);
        }
    }

    fn append_child_text(
        &mut self,
        parent_id: &str,
        child_id: &str,
        delta: &str,
        make: impl FnOnce() -> WirePart,
    ) {
        self.sink.clear_retry();
        let Some(parent) = find_part_mut(self.parts(), parent_id) else {
            return;
        };
        if !parent.children.iter().any(|p| p.id == child_id) {
            parent.children.push(make());
        }
        if let Some(child) = parent.children.iter_mut().find(|p| p.id == child_id) {
            child.text.get_or_insert_with(String::new).push_str(delta);
        }
    }

    fn mark_final_text(&mut self, matches: impl Fn(&WirePart) -> bool) {
        for part in self.parts() {
            if part.kind == "text" {
                part.phase = Some(if matches(part) {
                    MessagePhase::FinalAnswer
                } else {
                    MessagePhase::Commentary
                });
            }
        }
    }

    fn set_native_session_id(&mut self, native_id: &str) {
        self.input.native_session_id = Some(native_id.to_string());
        self.input.native_fork_at = None;
        self.sink.native_session(Some(native_id));
    }

    fn usage_prefix(&self) -> String {
        format!("claude-{}:", self.sink.usage_attempt())
    }
}

fn subagent_parent(event: &Value) -> Option<&str> {
    event.get("parent_tool_use_id").and_then(Value::as_str)
}

fn apply_subagent_blocks(
    ctx: &mut Turn<'_>,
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

fn apply_event(ctx: &mut Turn<'_>, state: &mut TurnState, event: &Value) -> bool {
    let kind = event.get("type").and_then(Value::as_str);
    if matches!(kind, Some("user" | "assistant")) && subagent_parent(event).is_none() {
        if let Some(uuid) = event.get("uuid").and_then(Value::as_str) {
            state.native_message_id = Some(uuid.to_string());
        }
    }
    match kind {
        Some("stream_event") => {
            let parent = subagent_parent(event);
            let inner = event.get("event").unwrap_or(&Value::Null);
            match inner.get("type").and_then(Value::as_str) {
                Some("message_start") => {
                    if let Some(message) = inner.get("message") {
                        record_message(ctx, message);
                    }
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
                    if text.is_empty() {
                        return false;
                    }
                    state.had_activity = true;
                    match parent {
                        Some(p) => {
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
                            if !ctx.parts().iter().any(|p| p.id == id) {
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
            Some("task_notification") => {
                if let Some(id) = event.get("task_id").and_then(Value::as_str) {
                    let task = state.pending_tasks.remove(id);
                    if let Some(part) = task
                        .and_then(|task| task.tool_use_id)
                        .and_then(|tid| find_part_mut(ctx.parts(), &tid))
                    {
                        if let Some(part_state) = part.state.as_mut() {
                            if part_state.status == "running" {
                                let status = event.get("status").and_then(Value::as_str);
                                let ok = status == Some("completed");
                                part_state.status = if ok { "completed" } else { "error" }.into();
                                if !ok {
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
                if matches!(
                    event.get("api_error").and_then(Value::as_str),
                    Some("model_requires_usage_credits" | "long_context_credits_required")
                ) {
                    state.model_limited = true;
                    *ctx.sink.usage_resets() = Default::default();
                } else if let Some(info) = event.pointer("/api_error_params/rate_limit_info") {
                    record_limit(ctx, info);
                }
                state.usage_limited = true;
                state.turn_errored = true;
                let kind = if state.model_limited {
                    "claude_model_credits"
                } else if ctx.sink.usage_resets().model.is_some() {
                    "claude_model_limit"
                } else {
                    "claude_usage_limit"
                };
                ctx.mark_terminal_failure(kind, detail);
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
                            ctx.upsert_part(WirePart {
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
            state
                .assistant_blocks_seen
                .insert(offset_key, offset + blocks.len());
            let usage = event.pointer("/message/usage");
            if let Some(used) = claude_used_tokens(usage) {
                state.had_activity |= used > 0;
                let cache_ttl_secs = claude_cache_ttl_secs(usage);
                let cache_warmed_at =
                    (cache_ttl_secs.is_some() || claude_cache_touched(usage)).then(system::now_ms);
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
        Some("command_lifecycle") => {
            if let Some(command) = started_command(event) {
                if let Some(steer) = ctx.pending_steer(|steer| steer_uuid(steer) == command) {
                    ctx.record_steer(&steer);
                }
            }
        }
        Some("user") => {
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
                let launch_ack = parent.is_none()
                    && !is_error
                    && state
                        .pending_tasks
                        .values()
                        .any(|task| task.tool_use_id.as_deref() == Some(part_id.as_str()));
                if launch_ack {
                    continue;
                }
                if let Some(part) = find_part_mut(ctx.parts(), &part_id) {
                    if let Some(state) = part.state.as_mut() {
                        state.status = if is_error { "error" } else { "completed" }.into();
                        if is_error {
                            state.error = Some(text);
                        } else {
                            state.output = Some(text);
                        }
                    }
                }
            }
        }
        Some("rate_limit_event") => {
            let info = &event["rate_limit_info"];
            if info["status"] == "rejected" && !state.model_limited {
                record_limit(ctx, info);
            }
            ctx.sink.plan_limits_changed();
        }
        Some("result") => {
            if let Some(scope) = event.get("session_id").and_then(Value::as_str) {
                let samples = claude_result_usage_samples(event);
                let prefix = ctx.usage_prefix();
                ctx.sink.usage_samples(&prefix, scope, samples);
            }
            state.saw_result = true;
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
                        ctx.parts().retain(|part| {
                            part.kind != "text"
                                || part
                                    .text
                                    .as_deref()
                                    .is_none_or(|text| text.trim() != detail)
                        });
                        let mut part = WirePart::tool(
                            format!("api-error-{}", ctx.parts().len()),
                            "api_error",
                            "error",
                            Some(detail.to_string()),
                        );
                        if let Some(state) = part.state.as_mut() {
                            state.title = Some("Temporary API error".into());
                        }
                        ctx.parts().push(part);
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

fn record_limit(ctx: &mut Turn<'_>, info: &Value) {
    let reset = |window: &Value| window.get("resetsAt")?.as_i64()?.checked_mul(1000);
    let windows = &info["unifiedWindows"];
    let shared = ["five_hour", "seven_day"]
        .into_iter()
        .map(|name| &windows[name])
        .filter(|window| window["status"] == "rejected")
        .filter_map(reset)
        .max();

    let claimed = &info["usageScopes"]["claimed"];
    let mut model = claimed["resets_at"]
        .as_i64()
        .filter(|_| claimed["at_limit"] == true)
        .and_then(|seconds| seconds.checked_mul(1000));
    let selected = ctx.model.as_deref().unwrap_or_default();
    for (family, name) in [
        ("opus", "seven_day_opus"),
        ("sonnet", "seven_day_sonnet"),
        ("fable", "seven_day_overage_included"),
    ] {
        if info["rateLimitType"] == name {
            model = model.max(reset(info));
        }
        if selected.contains(family) && windows[name]["status"] == "rejected" {
            model = model.max(reset(&windows[name]));
        }
    }
    let account = shared.max(reset(info).filter(|_| model.is_none()));
    let resets = ctx.sink.usage_resets();
    resets.account = resets.account.max(account);
    resets.model = resets.model.max(model);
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

fn mark_stream_final(ctx: &mut Turn<'_>, state: &TurnState) {
    if let Some(mid) = state.stream_mid.as_deref() {
        let prefix = format!("{mid}-");
        ctx.mark_final_text(|part| part.id.starts_with(&prefix));
    }
}

fn record_message(ctx: &mut Turn<'_>, message: &Value) {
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
    let id = format!("{}{id}", ctx.usage_prefix());
    ctx.sink.usage_sample(UsageSample {
        id,
        model: model.map(str::to_string),
        provider: None,
        tokens: TokenCounts {
            input_tokens: field("input_tokens")
                .and_then(|input| input.checked_add(field("cache_read_input_tokens")?))
                .and_then(|input| input.checked_add(field("cache_creation_input_tokens")?)),
            output_tokens: field("output_tokens"),
            cache_read_tokens: field("cache_read_input_tokens"),
            cache_write_tokens: field("cache_creation_input_tokens"),
            reasoning_tokens: None,
        },
        cost_usd: None,
    });
}

fn claude_result_usage_samples(event: &Value) -> Vec<UsageSample> {
    event
        .get("modelUsage")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(|models| models.iter())
        .map(|(model, usage)| {
            let field = |name| usage.get(name).and_then(Value::as_u64);
            UsageSample {
                id: model.clone(),
                model: Some(model.clone()),
                provider: usage
                    .get("provider")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                tokens: TokenCounts {
                    input_tokens: field("inputTokens")
                        .and_then(|input| input.checked_add(field("cacheReadInputTokens")?))
                        .and_then(|input| input.checked_add(field("cacheCreationInputTokens")?)),
                    output_tokens: field("outputTokens"),
                    cache_read_tokens: field("cacheReadInputTokens"),
                    cache_write_tokens: field("cacheCreationInputTokens"),
                    reasoning_tokens: field("thinkingTokens"),
                },
                cost_usd: usage.get("costUSD").and_then(Value::as_f64),
            }
        })
        .collect()
}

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

fn claude_cache_ttl_secs(usage: Option<&Value>) -> Option<u64> {
    let written = |bucket: &str| {
        usage
            .and_then(|usage| usage.pointer(&format!("/cache_creation/{bucket}")))
            .and_then(Value::as_u64)
            .is_some_and(|tokens| tokens > 0)
    };
    if written("ephemeral_5m_input_tokens") {
        Some(5 * 60)
    } else if written("ephemeral_1h_input_tokens") {
        Some(60 * 60)
    } else {
        None
    }
}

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

fn report_result_usage(ctx: &mut Turn<'_>, state: &TurnState, event: &Value) -> Option<u64> {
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
    let last_usage = event
        .pointer("/usage/iterations")
        .and_then(Value::as_array)
        .and_then(|it| it.last())
        .filter(|last| claude_used_tokens(Some(last)).is_some())
        .or_else(|| event.get("usage"));
    let event_used = last_usage.and_then(|usage| claude_used_tokens(Some(usage)));
    let used = ctx
        .sink
        .current_context_usage()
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
        .then(system::now_ms);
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

fn commit_attempt_session(ctx: &mut Turn<'_>, state: &TurnState) {
    if !state.auth_failed || state.had_activity {
        if let Some(sid) = state.native_session_id.as_deref() {
            ctx.set_native_session_id(sid);
        }
        if state.native_message_id.is_some() {
            if let Some(id) = state.native_message_id.as_deref() {
                ctx.sink.native_message(id);
            }
        }
    }
}

fn spawn_config(ctx: &mut Turn<'_>, native_store: NativeStore) -> SpawnConfig {
    SpawnConfig {
        permission_mode: ctx.permission_mode,
        effort: claude_effort(ctx.reasoning_level.as_deref()).map(str::to_string),
        model: ctx.model.clone(),
        native_store,
        profile: ctx.profile.clone(),
        alphaxiv_signed_in: account::alphaxiv::signed_in(),
        bridge_active: uses_permission_bridge(ctx.permission_mode)
            && ctx.events.up_port().is_some(),
        bin: find_claude(),
    }
}

const FIRST_EVENT_TIMEOUT: Duration = Duration::from_secs(120);

const BACKGROUND_RESUME_GRACE: Duration = Duration::from_secs(3);

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Progress {
    turn: TurnState,
    #[serde(rename = "sawUserEcho")]
    accepted: bool,
    saw_event: bool,
    #[serde(rename = "foldsBeforeEcho")]
    folds_before_start: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt_uuid: Option<String>,
    finishing: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    steers: Vec<SteerMessage>,
}

fn checkpoint(
    ctx: &mut Turn<'_>,
    keeper: &remote::keep::KeptHandle,
    applied: u64,
    progress: &Progress,
) {
    if let Err(error) = ctx.flush_at(keeper, applied, progress) {
        eprintln!("orx up: could not save turn {}: {error:#}", ctx.turn_id);
    }
}

async fn run_attempt(ctx: &mut Turn<'_>, spec: SpawnSpec) -> Result<(TurnState, u64)> {
    let resume = ctx.input.resume.take();
    let resumed_alone = ctx.continuation;
    let forking = spec.fork_at.is_some();
    let (route, mut rx, progress) = match resume {
        Some(resume) => {
            let mut progress: Progress = serde_json::from_value(resume.state).map_err(|error| {
                anyhow!("Claude Code's checkpoint for this turn is unreadable: {error}")
            })?;
            progress.accepted |= progress.prompt_uuid.is_none();
            progress.turn.last_text = ctx
                .parts()
                .iter()
                .rev()
                .filter(|part| part.kind == "text")
                .find_map(|part| part.text.clone().filter(|text| !text.trim().is_empty()))
                .unwrap_or_default();
            let (route, rx) = host()
                .resume_turn(&ctx.session_id, &resume.keep_id)
                .await
                .ok_or_else(|| anyhow!("Claude Code stopped before this turn could resume"))?;
            let sent = std::mem::take(&mut progress.steers);
            match ctx.sink.hold_steers(sent) {
                Ok(held) => progress.steers = held,
                Err(error) => eprintln!(
                    "orx up: could not hold the steers turn {} sent before the restart: {error:#}",
                    ctx.turn_id
                ),
            }
            route.client().hold_steers(&progress.steers);
            (route, rx, Some(progress))
        }
        None if resumed_alone => {
            let (route, rx) = host()
                .take_continuation(&ctx.session_id)
                .await
                .ok_or_else(|| {
                    anyhow!("Claude Code stopped before what it wrote on its own could be recorded")
                })?;
            (route, rx, None)
        }
        None => loop {
            let settling = std::time::Instant::now();
            host().settle_auth(&spec).await;
            ctx.sink.pause_retry_budget(settling.elapsed());
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            let acquire = host().acquire_turn(spec.clone(), tx);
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
                    host().kill_session(&ctx.session_id).await;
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
                        Some(system::now_ms() + delay.as_millis() as i64),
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
        accepted: resumed_alone,
        folds_before_start: route.served() && !resumed_alone,
        prompt_uuid: (!resumed_alone).then(|| uuid::Uuid::new_v4().to_string()),
        ..Default::default()
    });
    if !resumed {
        let prefix = ctx.usage_prefix();
        ctx.sink.begin_usage_attempt(&prefix)?;
    }
    if let Some(prompt_uuid) = progress.prompt_uuid.as_deref().filter(|_| !resumed) {
        ctx.persist_delivery(DeliveryState::Unknown)?;
        if let Err(e) = client.send_user_message(&ctx.text, prompt_uuid).await {
            host().kill_session(&ctx.session_id).await;
            let log = system::data_dir::data_dir().join("agent-claude.log");
            if forking {
                return Err(abandon_fork(ctx, &spec, &log));
            }
            return Err(anyhow!(
                "claude stdin write failed: {e}; see {}",
                log.display()
            ));
        }
        checkpoint(ctx, keeper, applied, &progress);
    }

    let mut deadline = tokio::time::Instant::now()
        + if progress.saw_event {
            super::TURN_WATCHDOG
        } else {
            FIRST_EVENT_TIMEOUT
        };
    let mut queued: Option<TurnEvent> = None;
    loop {
        if progress.finishing {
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
                        host().kill_session(&ctx.session_id).await;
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
        let waited = match queued.take() {
            Some(event) => Waited::Event(Ok(Some(event))),
            None => {
                let flush_due = ctx.flush_due();
                let steering = &mut ctx.steering;
                tokio::select! {
                    event = tokio::time::timeout_at(deadline, rx.recv()) => Waited::Event(event),
                    steer = next_steer(steering) => Waited::Steer(steer),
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
                if ctx.sink.steer_pending(&steer.id) {
                    progress
                        .steers
                        .retain(|sent| ctx.sink.steer_pending(&sent.id));
                    progress.steers.push(steer.clone());
                    checkpoint(ctx, keeper, applied, &progress);
                    if client.send_steer(&steer).await.is_err() {
                        ctx.sink.release_steer(&steer.id);
                        progress.steers.retain(|sent| sent.id != steer.id);
                    }
                }
                continue;
            }
            Waited::Event(Ok(event)) => {
                deadline = tokio::time::Instant::now() + super::TURN_WATCHDOG;
                event
            }
            Waited::Event(Err(_)) if ctx.sink.permission_pending() => {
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
                host().interrupt_session(&ctx.session_id).await;
                let _ = ctx.sink.save();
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
                    system::data_dir::data_dir()
                        .join("agent-claude.log")
                        .display()
                ));
            }
        };
        let Some(event) = event else {
            break;
        };
        match event {
            TurnEvent::Line(value, offset) => {
                let belongs = progress.accepted;
                let accepted_now = !progress.accepted
                    && progress
                        .prompt_uuid
                        .as_deref()
                        .is_some_and(|uuid| started_command(&value) == Some(uuid));
                if accepted_now {
                    progress.accepted = true;
                    ctx.mark_delivery(DeliveryState::Accepted);
                }
                if accepted_now && progress.folds_before_start {
                    progress.turn.turn_errored = false;
                    progress.turn.usage_limited = false;
                    progress.turn.model_limited = false;
                    *ctx.sink.usage_resets() = Default::default();
                    progress.turn.auth_failed = false;
                    ctx.sink.clear_failure();
                }
                let folded = progress.folds_before_start && !accepted_now;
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
                    apply_event(ctx, &mut progress.turn, &value) && progress.accepted;
                if progress.turn.had_activity {
                    commit_attempt_session(ctx, &progress.turn);
                }
                progress.turn.saw_prompt |= ctx.sink.prompted();
                ctx.maybe_flush_at(keeper, applied, &progress);
            }
            TurnEvent::Closed => {
                commit_attempt_session(ctx, &progress.turn);
                host().kill_session(&ctx.session_id).await;
                let _ = ctx.sink.save();
                let log = system::data_dir::data_dir().join("agent-claude.log");
                if forking && !progress.accepted {
                    return Err(abandon_fork(ctx, &spec, &log));
                }
                return Err(anyhow!("claude exited mid-turn; see {}", log.display()));
            }
        }
    }

    let state = progress.turn;
    if !state.saw_result {
        commit_attempt_session(ctx, &state);
        host().kill_session(&ctx.session_id).await;
        let _ = ctx.sink.save();
        return Err(anyhow!(
            "claude ended the turn without a result; see {}",
            system::data_dir::data_dir()
                .join("agent-claude.log")
                .display()
        ));
    }

    if state.auth_failed && !progress.accepted {
        ctx.mark_delivery(DeliveryState::Rejected);
    }
    commit_attempt_session(ctx, &state);
    if !state.turn_errored {
        report_compact_at(ctx, client).await;
    }
    Ok((state, auth_generation))
}

async fn report_compact_at(ctx: &mut Turn<'_>, client: &crate::claude::host::ClaudeClient) {
    let request = client.control_request(json!({ "subtype": "get_context_usage" }));
    let Ok(Ok(Ok(context))) = tokio::time::timeout(Duration::from_secs(2), request).await else {
        return;
    };
    if let Some(compact_at) = compact_at(&context) {
        ctx.sink.compact_at(compact_at);
    }
}

fn compact_at(context: &Value) -> Option<Option<u64>> {
    let enabled = context.get("isAutoCompactEnabled")?.as_bool()?;
    Some(
        enabled
            .then(|| context.get("autoCompactThreshold")?.as_u64())
            .flatten(),
    )
}

fn abandon_fork(ctx: &mut Turn<'_>, spec: &SpawnSpec, log: &Path) -> system::error::Error {
    eprintln!(
        "orx up: Claude could not branch session={} native={:?} at={:?}",
        ctx.session_id, spec.resume, spec.fork_at
    );
    ctx.sink.mark_delivery(DeliveryState::Rejected);
    ctx.input.native_session_id = None;
    ctx.input.native_fork_at = None;
    match ctx.sink.forget_native_session() {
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

async fn run_turn(ctx: &mut Turn<'_>) -> Result<()> {
    let (skills, (repo, playbook)) = session_files(ctx.events.as_ref()).await?;

    let plan_mode = ctx.permission_mode == Some(PermissionMode::Plan);
    let _ = ctx.sink.take_prompted();
    if ctx.resume.is_none() {
        let _ = ctx.sink.resolve_stale_prompts();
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
        if let Some(recovery) = ctx.sink.recovery_context("Claude Code")? {
            ctx.text = format!("{recovery}\n\n{}", ctx.text);
        }
    }
    let base_spec = SpawnSpec {
        events: ctx.events.clone(),
        session_id: ctx.session_id.clone(),
        repo,
        playbook,
        resume: resume.clone(),
        fork_at,
        config: spawn_config(ctx, native_store),
        skills,
        tools: ctx.tools.clone(),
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
        if let Some(profile) = ctx.profile.as_deref() {
            signed_out = true;
            ctx.events
                .auth_changed(Some(profile), HarnessAuthState::NeedsLogin);
            ctx.push_error(
                "Claude Code is signed out of this account. Sign in to it again, then retry this message."
                    .to_string(),
            );
            state = attempt;
            break;
        }

        let auth = if retry_count == 0 {
            host()
                .recover_auth_failure(&ctx.session_id, failed_generation)
                .await
        } else {
            host()
                .reject_auth_generation(&ctx.session_id, failed_generation)
                .await
        };
        let snapshot = host().auth_snapshot();
        if host().claim_auth_announcement(snapshot.generation) {
            ctx.events.auth_changed(None, snapshot.state);
        }
        if auth == HarnessAuthState::Ready
            && !attempt.had_activity
            && retry_count == 0
            && ctx.delivery_state() == DeliveryState::Rejected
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
                Some(system::now_ms() + delay.as_millis() as i64),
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

    let saw_prompt = state.saw_prompt || ctx.sink.take_prompted();
    if should_synthesize_plan(plan_mode, saw_prompt, state.turn_errored, &state.last_text) {
        ctx.upsert_part(WirePart::prompt(
            format!("plan-synth-{}", ctx.sink.message_id()),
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
            .parts()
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
    let _ = ctx.sink.save();
    Ok(())
}
