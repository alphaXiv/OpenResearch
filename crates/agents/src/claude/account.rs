use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, BufReader};

use super::config::{
    claude_candidates, configured_model, find_claude, find_claude_working, probe_command,
    CLAUDE_CREDENTIAL_VARS, MIN_CLAUDE_VERSION,
};
use super::CLAUDE_ULTRACODE;
use crate::claude::host::AuthSnapshot;
use crate::detect::{
    bin_version, nonempty_str, parse_version, read_json, HarnessAuthState, HarnessInfo, ModelInfo,
};
use crate::native_store::{self, NativeStore};
use crate::usage::{remaining_percent, PlanExtraUsage, PlanWindow, Read, Snapshot, Unanswered};

pub(super) fn populate_account(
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

pub(super) fn apply_claude_models(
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

pub(super) async fn claude_models_response(bin: PathBuf, home: Option<PathBuf>) -> Option<Value> {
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
        let permit = crate::detect::detect_spawn_permit().await;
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
            tokio::time::timeout_at(deadline, crate::detect::spawn_with_permit(cmd, permit)).await;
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

const AUTH_STATUS_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthProbe {
    pub state: HarnessAuthState,
    pub method: Option<&'static str>,
    pub provider: Option<String>,
    pub(super) subscription_type: Option<String>,
    pub sequence: u64,
    pub failed_check: bool,
    reported_method_present: bool,
    pub(super) token: bool,
    pub credential_conflict: bool,
}

pub(super) fn next_auth_sequence() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
}

pub fn auth_barrier_sequence() -> u64 {
    next_auth_sequence()
}

impl AuthProbe {
    pub(super) fn unknown(sequence: u64) -> Self {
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
    match crate::detect::detect_spawn_output_timed(cmd, AUTH_STATUS_TIMEOUT).await {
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

pub(super) fn auth_failure_note(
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
        crate::detect::api_key(key).is_some()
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

pub(super) fn gate_oauth_version(mut probe: AuthProbe, version: Option<&str>) -> AuthProbe {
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
    let out = match crate::detect::detect_spawn_output_timed(cmd, AUTH_STATUS_TIMEOUT).await {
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

pub(super) async fn claude_spec_probes(
    bin: PathBuf,
    sequence: u64,
) -> (AuthProbe, bool, Option<Value>) {
    let login_evidence = has_oauth_credentials() || has_api_credential();
    let models = login_evidence.then(|| {
        tokio::spawn(crate::detect::timed_probe(
            "claude-code",
            "models",
            claude_models_response(bin.clone(), None),
        ))
    });
    let (auth, ultracode) = crate::detect::timed_probe(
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
            crate::detect::timed_probe("claude-code", "models", claude_models_response(bin, None))
                .await
        }
        None => None,
    };
    (auth, ultracode, models)
}

fn has_api_credential() -> bool {
    CLAUDE_CREDENTIAL_VARS
        .iter()
        .any(|key| crate::detect::api_key(key).is_some())
}

pub(super) async fn detect_at(mut info: HarnessInfo, snapshot: bool) -> Option<HarnessInfo> {
    let mut spec_probes = None;
    if snapshot {
        crate::detect::record_selected(
            &mut info,
            true,
            "claude-code",
            find_claude,
            find_claude_working(),
        )
        .await;
    } else {
        let sequence = next_auth_sequence();
        let (selected, probes) = crate::detect::select_and_speculate(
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
