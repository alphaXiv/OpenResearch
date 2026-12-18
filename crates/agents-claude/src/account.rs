pub(super) mod chats;

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, BufReader};

use super::process::auth::{
    apply_env_credential_override, auth_recovery_note, gate_oauth_version, has_api_credential,
    login_eligible_state, next_auth_sequence, parse_auth_status, probe_auth_at, probe_command,
    token_method, AuthProbe, AUTH_STATUS_TIMEOUT,
};
use super::process::host::AuthSnapshot;
use crate::process::native::{
    claude_candidates, configured_model, find_claude, CLAUDE_ULTRACODE, MIN_CLAUDE_VERSION,
};
use agents_contract::usage::{PlanExtraUsage, PlanWindow, Read, Snapshot};
use agents_contract::{HarnessAuthState, HarnessInfo, ModelInfo};
use agents_shared::accounts::usage::{remaining_percent, Unanswered};
use agents_shared::detect::{nonempty_str, read_json};
use agents_shared::native_store::NativeStore;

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
        let permit = agents_shared::detect::detect_spawn_permit().await;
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
        let spawned = tokio::time::timeout_at(
            deadline,
            agents_shared::detect::spawn_with_permit(cmd, permit),
        )
        .await;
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
            if !agents_shared::models::selection::concrete_model(value) {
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

pub fn login_eligible(probe: &AuthProbe) -> bool {
    login_eligible_state(
        probe.state,
        probe.method,
        probe.provider.as_deref(),
        probe.credential_conflict,
    )
}

pub(super) fn sign_in_sources(
    profile: Option<&str>,
) -> system::error::Result<(Vec<PathBuf>, Vec<String>)> {
    Ok(match profile {
        None => (
            vec![
                crate::process::native::claude_home(NativeStore::Legacy).join(".credentials.json"),
                crate::process::native::claude_config_file(),
            ],
            crate::process::native::CLAUDE_CREDENTIAL_VARS
                .map(String::from)
                .into(),
        ),
        Some(id) => {
            let home = super::process::home::profile_home(id)?;
            (
                vec![home.join(".credentials.json"), home.join(".claude.json")],
                Vec::new(),
            )
        }
    })
}

pub(super) fn profile_snapshot(info: &mut HarnessInfo, profile: &str, pending: bool) {
    info.await_catalog(pending);
    if info.auth_state != HarnessAuthState::Unknown {
        return;
    }
    match super::process::home::profile_home(profile) {
        Ok(home) => apply_local_identity(info, home.join(".claude.json"), Some(&home)),
        Err(error) if agents_shared::accounts::profiles::invalid_home(&error) => {
            info.catalog_pending = false;
            info.needs_config_repair = true;
            info.agent_note = Some(error.to_string());
        }
        Err(_) => {}
    }
}

fn apply_local_identity(info: &mut HarnessInfo, config_file: PathBuf, home: Option<&Path>) {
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
    identity: agents_contract::ProfileIdentity,
) -> HarnessInfo {
    let mut info = base.profile_base(identity);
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
        agents_shared::models::selection::resolve_model(
            &crate::process::native::SPEC.caps,
            &mut info,
            configured.as_deref(),
        );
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

pub fn observe_detection(info: &HarnessInfo) {
    let probe = info.auth_observation.as_deref();
    if let Some(probe) = probe.and_then(|probe| probe.downcast_ref::<AuthProbe>()) {
        super::process::host::host().observe_auth_probe(probe);
    }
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

fn has_oauth_credentials() -> bool {
    let path = crate::process::native::claude_home(NativeStore::Legacy).join(".credentials.json");
    read_json(path).is_some_and(|creds| creds.get("claudeAiOauth").is_some())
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
    let out = match agents_shared::detect::detect_spawn_output_timed(cmd, AUTH_STATUS_TIMEOUT).await
    {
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
        tokio::spawn(agents_shared::detect::timed_probe(
            "claude-code",
            "models",
            claude_models_response(bin.clone(), None),
        ))
    });
    let (auth, ultracode) = agents_shared::detect::timed_probe(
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
            agents_shared::detect::timed_probe(
                "claude-code",
                "models",
                claude_models_response(bin, None),
            )
            .await
        }
        None => None,
    };
    (auth, ultracode, models)
}

pub(super) async fn detect_at(mut info: HarnessInfo, snapshot: bool) -> Option<HarnessInfo> {
    let mut spec_probes = None;
    if snapshot {
        agents_shared::detect::record_selected(
            &mut info,
            true,
            &crate::process::native::COPY,
            find_claude,
            async {
                agents_shared::detect::select_working(
                    &crate::process::native::COPY,
                    claude_candidates(),
                    Some(MIN_CLAUDE_VERSION),
                )
                .await
            },
        )
        .await;
    } else {
        let sequence = next_auth_sequence();
        let (selected, probes) = agents_shared::detect::select_and_speculate(
            &crate::process::native::COPY,
            claude_candidates(),
            Some(MIN_CLAUDE_VERSION),
            |bin| claude_spec_probes(bin, sequence),
        )
        .await;
        if let Some((bin, probe)) = selected {
            agents_shared::detect::record_bin(
                &mut info,
                &crate::process::native::COPY,
                &bin,
                probe,
            );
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
        info.auth_observation = (!snapshot).then(|| std::sync::Arc::new(probe.clone()) as _);
        info.login_eligible = login_eligible(&probe);
        info.auth_check_failed = probe.failed_check;
        info.needs_config_repair = probe.credential_conflict;
        if info.auth_state == HarnessAuthState::Ready {
            info.authenticated = true;
            if probe.method == Some("oauth") {
                populate_account(
                    &mut info,
                    &probe,
                    crate::process::native::claude_config_file(),
                    (!cfg!(target_os = "macos")).then(|| {
                        crate::process::native::claude_home(NativeStore::Legacy)
                            .join(".credentials.json")
                    }),
                );
            }
        } else if info.auth_state == HarnessAuthState::Unknown && !probe.token {
            apply_local_identity(
                &mut info,
                crate::process::native::claude_config_file(),
                None,
            );
        }
    }

    info.agent_ready = info.ready();
    if info.agent_ready {
        info.supports_steering = true;
        let home = crate::process::native::claude_home(NativeStore::Legacy);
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
