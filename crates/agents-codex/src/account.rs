pub(super) mod chats;

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, BufReader};

use crate::process::native::{
    codex_candidates, codex_default_model, find_codex, parse_configured_effort,
    parse_custom_provider, CodexConfig, MIN_APP_SERVER_VERSION, SPEC,
};
use agents_contract::options::title_case;
use agents_contract::options::OptionChoice;
use agents_contract::usage::{PlanCredits, PlanResets, PlanWindow, Read, ResetCredit, Snapshot};
use agents_contract::{HarnessInfo, ModelInfo};
use agents_shared::accounts::usage::{remaining_percent, Unanswered};
use agents_shared::detect::{jwt_payload, nonempty_str, parse_version, read_json};
use agents_shared::native_store::NativeStore;
use system::error::{anyhow, Result};

pub(super) async fn codex_model_list(bin: &Path, home: Option<&Path>) -> Option<Value> {
    codex_rpc(bin, home, "model/list", json!({}))
        .await
        .ok()?
        .get("result")
        .cloned()
}

pub async fn codex_luna(profile: Option<&str>) -> Result<Option<(String, String)>> {
    let bin = find_codex().ok_or_else(|| anyhow!("Codex is not installed"))?;
    let home = super::process::home::prepare_login_folder(profile)?;
    let catalog = codex_model_list(&bin, home.as_deref())
        .await
        .ok_or_else(|| anyhow!("Codex did not list its models"))?;
    let mut lunas: Vec<_> = parse_model_list(&catalog, None)
        .into_iter()
        .filter(|model| {
            agents_shared::models::names::canonical(&model.id)
                .split('-')
                .any(|part| part == "luna")
        })
        .collect();
    lunas.sort_by(|a, b| b.id.cmp(&a.id));
    Ok(lunas.into_iter().next().map(|model| {
        let label = model
            .display_name
            .clone()
            .unwrap_or_else(|| model.id.clone());
        (model.id, label)
    }))
}

async fn codex_rpc(
    bin: &Path,
    home: Option<&Path>,
    method: &str,
    params: Value,
) -> std::result::Result<Value, Unanswered> {
    let (bin, home, method) = (
        bin.to_path_buf(),
        home.map(Path::to_path_buf),
        method.to_string(),
    );
    let (answered, answer) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let permit = agents_shared::detect::detect_spawn_permit().await;
        if answered.is_closed() {
            return;
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        let mut cmd = system::process::tokio_command(&bin);
        cmd.arg("app-server")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        agents_shared::prepare_env(&mut cmd);
        if let Some(home) = &home {
            cmd.env("CODEX_HOME", home);
        }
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

        use tokio::io::AsyncWriteExt;
        async fn send(
            stdin: &mut tokio::process::ChildStdin,
            v: Value,
        ) -> std::result::Result<(), Unanswered> {
            let mut line = v.to_string();
            line.push('\n');
            stdin
                .write_all(line.as_bytes())
                .await
                .map_err(|_| Unanswered::Closed)
        }
        async fn recv(
            lines: &mut tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
            id: u64,
        ) -> std::result::Result<Value, Unanswered> {
            while let Ok(Some(line)) = lines.next_line().await {
                if let Ok(v) = serde_json::from_str::<Value>(&line) {
                    if v.get("id").and_then(Value::as_u64) == Some(id) {
                        return Ok(v);
                    }
                }
            }
            Err(Unanswered::Closed)
        }

        let reply = tokio::time::timeout_at(deadline, async {
            let mut stdin = stdin;
            send(
                &mut stdin,
                serde_json::json!({
                    "id": 1,
                    "method": "initialize",
                    "params": {
                        "clientInfo": {
                            "name": "orx",
                            "title": "OpenResearch",
                            "version": env!("CARGO_PKG_VERSION"),
                        },
                        "capabilities": { "experimentalApi": true },
                    },
                }),
            )
            .await?;
            recv(&mut lines, 1).await?;
            send(&mut stdin, serde_json::json!({ "method": "initialized" })).await?;
            send(
                &mut stdin,
                serde_json::json!({ "id": 2, "method": method, "params": params }),
            )
            .await?;
            recv(&mut lines, 2).await
        })
        .await
        .unwrap_or(Err(Unanswered::TimedOut));
        let _ = answered.send(reply);
        system::process::let_probe_exit(child, lines.into_inner()).await;
        drop(permit);
    });
    answer.await.unwrap_or(Err(Unanswered::Closed))
}

const RATE_LIMITS: &str = "account/rateLimits/read";

#[derive(Debug, PartialEq)]
pub enum AccountError {
    Unsupported,
    Rejected(String),
    Unanswered(String),
}

/// One request about `profile`'s account, asked of a chat's live app-server
/// signed in to it when there is one, since two processes refreshing the same
/// single-use ChatGPT token can sign the user out; else of a throwaway one.
async fn account_request(
    codex: &super::process::host::CodexHost,
    profile: Option<&str>,
    bin: &Path,
    home: Option<&Path>,
    method: &str,
    params: Value,
) -> std::result::Result<Value, AccountError> {
    if let Some(client) = codex.live_client(profile).await {
        return match client
            .try_request_with_timeout(method, params, Duration::from_secs(15))
            .await
        {
            Ok(Ok(result)) => Ok(result),
            Ok(Err(error)) => Err(rpc_error(Some(error.code), &error.message)),
            Err(error) => Err(AccountError::Unanswered(format!(
                "Codex didn't answer: {error}."
            ))),
        };
    }
    let home = match home {
        Some(home) => Some(home.to_path_buf()),
        None => super::process::home::prepare_login_folder(None)
            .map_err(|error| AccountError::Unanswered(format!("{error:#}")))?,
    };
    match codex_rpc(bin, home.as_deref(), method, params).await {
        Ok(response) => response_result(&response),
        Err(unanswered) => Err(AccountError::Unanswered(unanswered.message("Codex", bin))),
    }
}

fn response_result(response: &Value) -> std::result::Result<Value, AccountError> {
    match response.get("error") {
        Some(error) => Err(rpc_error(
            error.get("code").and_then(Value::as_i64),
            error.get("message").and_then(Value::as_str).unwrap_or(""),
        )),
        None => Ok(response.get("result").cloned().unwrap_or(Value::Null)),
    }
}

fn rpc_error(code: Option<i64>, message: &str) -> AccountError {
    // Releases that predate a method reject it as an unknown variant of the
    // request enum rather than with method-not-found.
    if code == Some(-32601) || (code == Some(-32600) && message.contains("unknown variant")) {
        AccountError::Unsupported
    } else {
        AccountError::Rejected(message.to_string())
    }
}

pub async fn read_plan(
    codex: &super::process::host::CodexHost,
    profile: Option<&str>,
    bin: &Path,
    home: Option<&Path>,
) -> Read {
    plan_read(account_request(codex, profile, bin, home, RATE_LIMITS, Value::Null).await)
}

fn plan_read(answer: std::result::Result<Value, AccountError>) -> Read {
    match answer {
        Ok(result) => parse_plan(&result),
        Err(AccountError::Unsupported) => Read::Unsupported,
        Err(AccountError::Rejected(message)) => {
            Read::Failed(format!("Codex couldn't read this plan's limits: {message}"))
        }
        Err(AccountError::Unanswered(message)) => Read::Failed(message),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ResetOutcome {
    Reset,
    NothingToReset,
    NoCredit,
    AlreadyRedeemed,
}

pub async fn consume_reset(
    codex: &super::process::host::CodexHost,
    profile: Option<&str>,
    bin: &Path,
    home: Option<&Path>,
    credit: Option<&str>,
    attempt: &str,
) -> std::result::Result<ResetOutcome, AccountError> {
    let params = json!({ "idempotencyKey": attempt, "creditId": credit });
    let result = account_request(
        codex,
        profile,
        bin,
        home,
        "account/rateLimitResetCredit/consume",
        params,
    )
    .await?;
    let outcome = result.get("outcome").and_then(Value::as_str);
    match outcome {
        Some("reset") => Ok(ResetOutcome::Reset),
        Some("nothingToReset") => Ok(ResetOutcome::NothingToReset),
        Some("noCredit") => Ok(ResetOutcome::NoCredit),
        Some("alreadyRedeemed") => Ok(ResetOutcome::AlreadyRedeemed),
        _ => Err(AccountError::Rejected(format!(
            "it answered {result}, which this version of OpenResearch can't read"
        ))),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RateLimits {
    rate_limits: RateLimitBucket,
    rate_limits_by_limit_id: Option<std::collections::BTreeMap<String, RateLimitBucket>>,
    rate_limit_reset_credits: Option<ResetCredits>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RateLimitBucket {
    limit_id: Option<String>,
    limit_name: Option<String>,
    primary: Option<RateLimitWindow>,
    secondary: Option<RateLimitWindow>,
    credits: Option<Credits>,
    plan_type: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RateLimitWindow {
    used_percent: f64,
    window_duration_mins: Option<u64>,
    resets_at: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Credits {
    has_credits: Option<bool>,
    unlimited: Option<bool>,
    balance: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResetCredits {
    available_count: i64,
    credits: Option<Vec<ResetCreditEntry>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResetCreditEntry {
    id: String,
    status: Option<String>,
    title: Option<String>,
    description: Option<String>,
    expires_at: Option<i64>,
}

fn parse_plan(result: &Value) -> Read {
    let Ok(limits) = RateLimits::deserialize(result) else {
        return Read::Failed("Codex reported usage in a form orx can't read yet.".into());
    };
    let main = limits.rate_limits;
    let rfc3339 = |seconds: i64| system::iso8601_utc(seconds * 1000);

    let others = limits.rate_limits_by_limit_id.unwrap_or_default();
    let models = others
        .iter()
        .filter(|(id, _)| Some(*id) != main.limit_id.as_ref())
        .map(|(id, bucket)| (Some(bucket.limit_name.as_deref().unwrap_or(id)), bucket));
    let windows = std::iter::once((None, &main))
        .chain(models)
        .flat_map(|(model, bucket)| {
            let windows = [&bucket.primary, &bucket.secondary].into_iter().flatten();
            windows.map(move |window| PlanWindow {
                minutes: window.window_duration_mins,
                model: model.map(str::to_string),
                remaining_percent: remaining_percent(window.used_percent),
                resets_at: window.resets_at.map(rfc3339),
            })
        })
        .collect();

    let resets = limits
        .rate_limit_reset_credits
        .filter(|resets| resets.available_count > 0);
    let resets = resets.map(|resets| PlanResets {
        available: resets.available_count as u64,
        credits: resets.credits.map(|credits| {
            credits
                .into_iter()
                .filter(|credit| credit.status.as_deref() == Some("available"))
                .map(|credit| ResetCredit {
                    id: credit.id,
                    title: credit.title,
                    description: credit.description,
                    expires_at: credit.expires_at.map(rfc3339),
                })
                .collect()
        }),
    });
    let credits = main
        .credits
        .filter(|credits| credits.has_credits == Some(true) || credits.unlimited == Some(true));
    Read::Plan(Snapshot {
        plan: main.plan_type.as_deref().map(codex_plan_label),
        windows,
        credits: credits.map(|credits| PlanCredits {
            balance: credits.balance,
            unlimited: credits.unlimited == Some(true),
        }),
        extra_usage: None,
        resets,
    })
}

pub(super) fn parse_model_list(result: &Value, configured_effort: Option<&str>) -> Vec<ModelInfo> {
    let Some(data) = result.get("data").and_then(Value::as_array) else {
        return Vec::new();
    };
    data.iter()
        .filter(|m| !m.get("hidden").and_then(Value::as_bool).unwrap_or(false))
        .filter_map(|m| {
            let id = m
                .get("model")
                .or_else(|| m.get("id"))
                .and_then(Value::as_str)?;
            let efforts: Vec<&str> = m
                .get("supportedReasoningEfforts")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|e| e.get("reasoningEffort").and_then(Value::as_str))
                        .collect()
                })
                .unwrap_or_default();
            let catalog_default = m.get("defaultReasoningEffort").and_then(Value::as_str);
            let default = configured_effort
                .filter(|e| efforts.contains(e))
                .or(catalog_default);
            let mut info = ModelInfo::new(id).with_label(
                m.get("displayName").and_then(Value::as_str),
                m.get("description").and_then(Value::as_str),
            );
            info.context_window = m.get("contextWindow").and_then(Value::as_u64);
            let info = info.with_service_tiers(
                m.get("serviceTiers")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter(|tier| tier.get("id").and_then(Value::as_str) == Some("priority"))
                    .filter_map(|tier| {
                        Some(OptionChoice {
                            id: tier.get("id")?.as_str()?.to_string(),
                            label: tier.get("name")?.as_str()?.to_string(),
                            description: tier
                                .get("description")
                                .and_then(Value::as_str)
                                .map(str::to_string),
                        })
                    })
                    .collect(),
            );
            Some(match default {
                Some(default) => info.with_reasoning_default(&efforts, default),
                None => info.with_reasoning(&efforts),
            })
        })
        .collect()
}

pub(super) fn read_auth(home: &Path, info: &mut HarnessInfo) {
    if let Some(auth) = read_json(home.join("auth.json")) {
        if nonempty_str(&auth, "OPENAI_API_KEY").is_some() {
            info.authenticated = true;
            info.auth_method = Some("apiKey");
        }
        if let Some(claims) = auth
            .get("tokens")
            .and_then(|t| t.get("id_token"))
            .and_then(Value::as_str)
            .and_then(jwt_payload)
        {
            info.authenticated = true;
            info.auth_method = Some("oauth");
            info.account = nonempty_str(&claims, "email");
            info.account_name = nonempty_str(&claims, "name");
            if let Some(oa) = claims.get("https://api.openai.com/auth") {
                info.plan = nonempty_str(oa, "chatgpt_plan_type").map(|p| codex_plan_label(&p));
            }
        }
    }
}

pub(super) fn sign_in_sources(
    profile: Option<&str>,
) -> system::error::Result<(Vec<PathBuf>, Vec<String>)> {
    let home = super::process::home::login_folder(profile)?;
    let config = match profile {
        Some(_) => home.join("config.toml"),
        None => crate::process::native::config_home().join("config.toml"),
    };
    let mut vars = vec!["OPENAI_API_KEY".to_string(), "CODEX_API_KEY".to_string()];
    vars.extend(crate::process::native::provider_env_key(&config));
    Ok((vec![home.join("auth.json"), config], vars))
}

pub(super) fn profile_snapshot(info: &mut HarnessInfo, profile: &str, pending: bool) {
    match super::process::home::profile_home(profile) {
        Ok(home) => {
            read_profile_auth(&home, info);
            info.catalog_pending = info.auth_state != agents_contract::HarnessAuthState::NeedsLogin;
        }
        Err(error) if agents_shared::accounts::profiles::invalid_home(&error) => {
            info.needs_config_repair = true;
            info.agent_note = Some(error.to_string());
        }
        Err(_) => info.await_catalog(pending),
    }
}

fn read_profile_auth(home: &Path, info: &mut HarnessInfo) {
    read_auth(home, info);
    info.auth_state = if info.authenticated {
        agents_contract::HarnessAuthState::Ready
    } else if home.join("auth.json").exists() && read_json(home.join("auth.json")).is_none() {
        agents_contract::HarnessAuthState::Unknown
    } else {
        agents_contract::HarnessAuthState::NeedsLogin
    };
}

pub(super) fn apply_codex_catalog(
    info: &mut HarnessInfo,
    config_raw: Option<&str>,
    catalog: Option<&Value>,
    want_catalog: bool,
    snapshot: bool,
) {
    let effort = config_raw.and_then(parse_configured_effort);
    info.configured_model = codex_default_model(config_raw, catalog);
    let valid_catalog = catalog
        .and_then(|c| c.get("data"))
        .and_then(Value::as_array)
        .is_some();
    info.models = catalog
        .map(|c| parse_model_list(c, effort.as_deref()))
        .unwrap_or_default();
    if want_catalog && !valid_catalog {
        info.models_failed = true;
        info.agent_note =
            Some("Could not load Codex models. Re-check this agent or update Codex.".to_string());
    } else if want_catalog && info.models.is_empty() {
        info.catalog_empty = true;
    }
    let parsed = info.version.as_deref().and_then(parse_version);
    if parsed.is_some_and(|v| v < MIN_APP_SERVER_VERSION) {
        info.agent_ready = false;
        info.auth_state = agents_contract::HarnessAuthState::Unsupported;
        info.agent_note = Some(
            "OpenResearch needs Codex 0.144 or newer. Update Codex, then check it again."
                .to_string(),
        );
    } else {
        info.supports_steering =
            !snapshot && (catalog.is_some() || parsed.is_some_and(|v| v >= MIN_APP_SERVER_VERSION));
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
    read_profile_auth(home, &mut info);
    info.agent_ready = info.ready();
    if !info.agent_ready {
        return info;
    }
    let catalog = match info.bin_path.as_deref().map(Path::new) {
        Some(bin) => codex_model_list(bin, Some(home)).await,
        None => None,
    };
    let raw = std::fs::read_to_string(home.join("config.toml")).ok();
    apply_codex_catalog(&mut info, raw.as_deref(), catalog.as_ref(), true, false);
    let configured = info.configured_model.take();
    agents_shared::models::selection::resolve_model(&SPEC.caps, &mut info, configured.as_deref());
    info
}

pub(super) fn codex_plan_label(plan: &str) -> String {
    match plan {
        "prolite" => "Pro 100".into(),
        "pro" => "Pro 200".into(),
        "promax" => "Pro 500".into(),
        _ => title_case(plan),
    }
}

pub(super) fn has_chatgpt_oauth(native_store: NativeStore, profile: Option<&str>) -> bool {
    let home = match profile {
        Some(id) => match super::process::home::profile_home(id) {
            Ok(home) => home,
            Err(_) => return false,
        },
        None => crate::process::native::codex_home(native_store),
    };
    let Some(auth) = read_json(home.join("auth.json")) else {
        return false;
    };
    if matches!(
        auth.get("auth_mode").and_then(Value::as_str),
        Some("apikey" | "api_key")
    ) {
        return false;
    }
    auth.get("tokens")
        .and_then(|t| t.get("id_token"))
        .and_then(Value::as_str)
        .and_then(jwt_payload)
        .is_some()
}

pub(super) async fn detect(snapshot: bool) -> Option<HarnessInfo> {
    let mut info = HarnessInfo::new(SPEC.id.clone(), &*SPEC.name);
    let home = crate::process::native::codex_home(NativeStore::Legacy);
    let separate_login = super::process::home::login_separate_from_terminal();
    let login_folder = super::process::home::check_terminal_login_unlinked()
        .and_then(|()| super::process::home::login_folder(None));
    let config_path = home.join("config.toml");
    let (config_raw, config_unreadable) = match std::fs::read_to_string(&config_path) {
        Ok(raw) => {
            let bad = toml::from_str::<CodexConfig>(&raw).is_err();
            (Some(raw), bad)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => (None, false),
        Err(_) => (None, true),
    };
    let custom_provider = config_raw.as_deref().and_then(parse_custom_provider);

    if let Some(provider) = custom_provider.as_ref() {
        info.auth_method = provider.env_key.as_ref().map(|_| "apiKey");
        info.auth_provider = Some(provider.id.clone());
        if provider.is_ready() {
            info.authenticated = true;
        } else if let Some(key) = provider.env_key.as_deref() {
            info.agent_note = Some(format!(
                "Set `{key}` for the configured Codex model provider."
            ));
        }
    } else {
        if !config_unreadable {
            info.auth_provider = Some("openai".to_string());
        }
        info.auth_env_key = separate_login.then_some("OPENAI_API_KEY");
        match &login_folder {
            Ok(folder) => read_auth(folder, &mut info),
            Err(error) => {
                info.needs_config_repair = true;
                info.agent_note = Some(format!("{error:#}"));
            }
        }
    }

    let want_catalog = !snapshot
        && info.authenticated
        && custom_provider
            .as_ref()
            .is_none_or(|provider| provider.has_model_catalog);
    let mut catalog = None;
    if snapshot {
        agents_shared::detect::record_selected(
            &mut info,
            true,
            &crate::process::native::COPY,
            find_codex,
            async {
                agents_shared::detect::select_working(
                    &crate::process::native::COPY,
                    codex_candidates(),
                    None,
                )
                .await
            },
        )
        .await;
    } else {
        let (selected, probed) = agents_shared::detect::select_and_speculate(
            &crate::process::native::COPY,
            codex_candidates(),
            None,
            move |bin| async move {
                if want_catalog {
                    let home = super::process::home::prepare_login_folder(None).ok()?;
                    codex_model_list(&bin, home.as_deref()).await
                } else {
                    None
                }
            },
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
        catalog = probed.flatten();
    }

    if info.installed && !info.install_broken {
        info.auth_state = if info.authenticated {
            agents_contract::HarnessAuthState::Ready
        } else if custom_provider.is_none()
            && login_folder.as_ref().map_or(true, |folder| {
                folder.join("auth.json").exists() && read_json(folder.join("auth.json")).is_none()
            })
        {
            agents_contract::HarnessAuthState::Unknown
        } else {
            agents_contract::HarnessAuthState::NeedsLogin
        };
    }
    info.agent_ready = info.ready();
    if info.agent_ready {
        apply_codex_catalog(
            &mut info,
            config_raw.as_deref(),
            catalog.as_ref(),
            want_catalog,
            snapshot,
        );
    } else if info.install_broken {
        info.agent_note = Some(info.broken_note("Reinstall it"));
    } else if info.agent_note.is_some() {
    } else {
        let note = match (info.installed, separate_login) {
            (true, false) => "Sign in with `codex login` to chat with it here.",
            (true, true) => {
                "On Windows, Codex needs its own sign-in here, separate from your terminal."
            }
            (false, false) => "Install Codex, then sign in with `codex login`.",
            (false, true) => "Install Codex, then sign in.",
        };
        info.agent_note = Some(note.to_string());
    }
    Some(info)
}

pub(super) fn plugin_skills_dirs() -> Vec<(String, PathBuf)> {
    type Inventory = (std::time::Instant, PathBuf, Vec<(String, PathBuf)>);
    static CACHE: std::sync::Mutex<Option<Inventory>> = std::sync::Mutex::new(None);
    let home = crate::process::native::codex_home(NativeStore::Legacy);
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((at, cached_home, dirs)) = &*cache {
        if *cached_home == home && at.elapsed() < Duration::from_secs(60) {
            return dirs.clone();
        }
    }
    let worker_home = home.clone();
    let dirs = std::thread::spawn(move || {
        let bin = find_codex()?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .ok()?;
        let login_folder = super::process::home::prepare_login_folder(None).ok()?;
        runtime.block_on(async {
            let mut cmd = system::process::tokio_command(bin);
            cmd.args(["plugin", "list", "--json"])
                .env("CODEX_HOME", login_folder.as_ref().unwrap_or(&worker_home))
                .current_dir(std::env::temp_dir())
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true);
            let output = tokio::time::timeout(Duration::from_secs(5), cmd.output())
                .await
                .ok()?
                .ok()?;
            if !output.status.success() {
                return None;
            }
            let inventory = serde_json::from_slice::<Value>(&output.stdout).ok()?;
            Some(installed_plugin_skills_dirs(&worker_home, &inventory))
        })
    })
    .join()
    .ok()
    .flatten()
    .unwrap_or_default();
    *cache = Some((std::time::Instant::now(), home, dirs.clone()));
    dirs
}

fn installed_plugin_skills_dirs(home: &Path, inventory: &Value) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let Some(plugins) = inventory.get("installed").and_then(Value::as_array) else {
        return out;
    };
    for plugin in plugins {
        if plugin.get("enabled").and_then(Value::as_bool) != Some(true) {
            continue;
        }
        let parts: Option<Vec<_>> = ["marketplaceName", "name", "version"]
            .iter()
            .map(|key| plugin.get(key)?.as_str())
            .collect();
        let Some(parts) = parts else { continue };
        if parts.iter().any(|part| {
            part.is_empty() || *part == "." || *part == ".." || part.contains(['/', '\\'])
        }) {
            continue;
        }
        let root = parts
            .iter()
            .fold(home.join("plugins/cache"), |path, part| path.join(part));
        let Ok(root) = root.canonicalize() else {
            continue;
        };
        let manifest = read_json(root.join(".codex-plugin/plugin.json"))
            .or_else(|| read_json(root.join(".claude-plugin/plugin.json")));
        let Some(manifest) = manifest else { continue };
        let paths: Vec<&str> = match manifest.get("skills") {
            Some(Value::String(path)) => vec![path],
            Some(Value::Array(paths)) => paths.iter().filter_map(Value::as_str).collect(),
            None => vec!["skills"],
            _ => continue,
        };
        for path in paths {
            let Ok(dir) = root.join(path).canonicalize() else {
                continue;
            };
            if dir.starts_with(&root) && dir.is_dir() {
                out.push((parts[1].to_string(), dir));
            }
        }
    }
    out.sort();
    out.dedup();
    out
}
