use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::{json, Value};
use tokio::process::Command;

use super::account::{apply_claude_models, claude_models_response, populate_account};
use super::{CLAUDE_CREDENTIAL_VARS, CLAUDE_ULTRACODE};
use crate::claude::host::AuthSnapshot;
use crate::detect::{
    bin_version, nonempty_str, parse_version, read_json, HarnessAuthState, HarnessInfo,
};
use crate::native_store::{self, NativeStore};
use crate::prepare_env;
use system::shell_env::installs;

pub(super) const MIN_CLAUDE_VERSION: (u64, u64, u64) = (2, 1, 211);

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

pub(super) fn launch_settings(profile: bool) -> Value {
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

pub(super) fn probe_command(bin: &Path, home: Option<&Path>) -> Command {
    let mut cmd = system::process::tokio_command(bin);
    prepare_env(&mut cmd);
    if let Some(home) = home {
        cmd.args(profile_args())
            .env("CLAUDE_CONFIG_DIR", home)
            .env("CLAUDE_SECURESTORAGE_CONFIG_DIR", home);
    }
    cmd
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

pub(super) fn configured_model(home: &Path) -> Option<String> {
    system::shell_env::var("ANTHROPIC_MODEL")
        .and_then(|model| model.into_string().ok())
        .or_else(|| {
            read_json(home.join("settings.json"))
                .and_then(|settings| settings["model"].as_str().map(str::to_owned))
        })
        .filter(|model| crate::concrete_model(model))
}

fn has_api_credential() -> bool {
    CLAUDE_CREDENTIAL_VARS
        .iter()
        .any(|key| crate::detect::api_key(key).is_some())
}

pub(crate) fn claude_candidates() -> Vec<PathBuf> {
    let own = system::config::home_dir().map(|home| home.join(".claude").join("local"));
    installs("claude", own)
}

pub fn find_claude() -> Option<PathBuf> {
    crate::detect::selected_bin("claude-code", claude_candidates())
}

pub(super) async fn find_claude_working() -> Option<(PathBuf, crate::detect::BinProbe)> {
    crate::detect::select_working("claude-code", claude_candidates(), Some(MIN_CLAUDE_VERSION))
        .await
}
