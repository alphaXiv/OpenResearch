use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use serde_json::Value;
use tokio::process::Command;

use crate::claude::spec::{find_claude, profile_args, CLAUDE_CREDENTIAL_VARS, MIN_CLAUDE_VERSION};
use crate::contract::HarnessAuthState;
use crate::native_store::NativeStore;
use crate::shared::detect::{bin_version, nonempty_str, parse_version, read_json};
use crate::shared::prepare_env;

pub(in crate::claude) const AUTH_STATUS_TIMEOUT: Duration = Duration::from_secs(10);

pub(in crate::claude) fn probe_command(bin: &Path, home: Option<&Path>) -> Command {
    let mut cmd = system::process::tokio_command(bin);
    prepare_env(&mut cmd);
    if let Some(home) = home {
        cmd.args(profile_args())
            .env("CLAUDE_CONFIG_DIR", home)
            .env("CLAUDE_SECURESTORAGE_CONFIG_DIR", home);
    }
    cmd
}

pub(in crate::claude) fn next_auth_sequence() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
}

pub fn auth_barrier_sequence() -> u64 {
    next_auth_sequence()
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

pub(in crate::claude) async fn probe_auth_at(
    bin: &Path,
    sequence: u64,
    home: Option<&Path>,
) -> AuthProbe {
    let mut cmd = probe_command(bin, home);
    cmd.args(["auth", "status", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    match crate::shared::detect::detect_spawn_output_timed(cmd, AUTH_STATUS_TIMEOUT).await {
        Some(Ok(out)) => parse_auth_status(out.status.code(), &out.stdout, sequence),
        _ => AuthProbe::unknown(sequence),
    }
}

pub(in crate::claude) fn apply_env_credential_override(mut probe: AuthProbe) -> AuthProbe {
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

pub(in crate::claude) fn token_method() -> Option<&'static str> {
    let home = super::super::spec::claude_home(NativeStore::Legacy);
    let settings = read_json(home.join("settings.json"));
    let set = |key: &str| {
        crate::shared::detect::api_key(key).is_some()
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

pub(in crate::claude) fn gate_oauth_version(
    mut probe: AuthProbe,
    version: Option<&str>,
) -> AuthProbe {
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
            let version = bin_version(&bin, &crate::claude::spec::COPY).await;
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

pub(in crate::claude) fn has_api_credential() -> bool {
    CLAUDE_CREDENTIAL_VARS
        .iter()
        .any(|key| crate::shared::detect::api_key(key).is_some())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthProbe {
    pub state: HarnessAuthState,
    pub method: Option<&'static str>,
    pub provider: Option<String>,
    pub(in crate::claude) subscription_type: Option<String>,
    pub sequence: u64,
    pub failed_check: bool,
    pub(in crate::claude) reported_method_present: bool,
    pub(in crate::claude) token: bool,
    pub credential_conflict: bool,
}

impl AuthProbe {
    pub(in crate::claude) fn unknown(sequence: u64) -> Self {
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
