use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

use super::detect::{
    bin_version, jwt_payload, nonempty_str, parse_version, read_json, resolve_symlinks, title_case,
    HarnessInfo, ModelInfo,
};
use super::options::{
    HarnessOptions, OptionChoice, PermissionMode, PlanActivation, REASONING_DEFAULT_ID,
};
use super::{
    should_synthesize_plan, synthesize_resume, CompactCtx, CompactOutcome, Harness, OneShot,
    OneShotQuality, OneShotReply, OneShotUsage, ResumeAction, TurnFailure, TurnOutcome, TurnResult,
    Waited, ORX_MAX_ATTEMPTS, TURN_WATCHDOG,
};
use crate::error::{anyhow, Result};
use crate::local::chat::{
    find_part_mut, prepare_env, set_chat_session_env, upsert_preserving_children, ContextUsage,
    DeliveryState, MessagePhase, PromptAnswer, ResumeCtx, SteerMessage, TurnCtx, WireMessage,
    WirePart, WirePrompt, WireQuestionOption, WireToolState,
};
use crate::local::codex::{CodexClient, JsonRpcError, ServerReqKind, TurnEvent};
use crate::local::native_store::{self, NativeStore};
use crate::local::opencode::ensure_playbook;
use crate::local::shell_env::installs;
use crate::local::usage::{
    remaining_percent, PlanCredits, PlanResets, PlanWindow, Read, ResetCredit, Snapshot, Unanswered,
};
use crate::store::{Store, StoredChatMessage};

fn codex_native_usage(usage: &Value) -> crate::store::TokenUsage {
    let field = |name| usage.get(name).and_then(Value::as_u64);
    crate::store::TokenUsage {
        input_tokens: field("inputTokens"),
        output_tokens: field("outputTokens"),
        cache_read_tokens: field("cachedInputTokens"),
        cache_write_tokens: field("cacheWriteInputTokens"),
        reasoning_tokens: field("reasoningOutputTokens"),
    }
}

type TurnModels = std::sync::Mutex<HashMap<(String, String), String>>;

struct TokenNotification<'a> {
    thread: &'a str,
    turn: &'a str,
    model: Option<String>,
    total: crate::store::TokenUsage,
    last: crate::store::TokenUsage,
}

fn token_notification<'a>(
    store: Option<&Store>,
    models: &TurnModels,
    method: &str,
    params: &'a Value,
) -> Option<TokenNotification<'a>> {
    let thread = params.get("threadId").and_then(Value::as_str)?;
    let turn = event_turn_id(params)?;
    let key = (thread.to_string(), turn.to_string());
    let (true, Some(total), Some(last)) = (
        method == "thread/tokenUsage/updated",
        params.pointer("/tokenUsage/total"),
        params.pointer("/tokenUsage/last"),
    ) else {
        return None;
    };
    let known = models.lock().unwrap().get(&key).cloned();
    let model = known.or_else(|| {
        let opened;
        let store = match store {
            Some(store) => Some(store),
            None => {
                opened = Store::open().ok();
                opened.as_ref()
            }
        };
        let model = store
            .and_then(|store| rerouted_model(store, thread, turn))
            .or_else(|| rollout_turn_model(thread, turn))?;
        models.lock().unwrap().insert(key, model.clone());
        Some(model)
    });
    Some(TokenNotification {
        thread,
        turn,
        model,
        total: codex_native_usage(total),
        last: codex_native_usage(last),
    })
}

fn reroute_key(thread: &str, turn: &str) -> String {
    format!("codex-reroute:{thread}:{turn}")
}

pub(crate) fn capture_reroute(store: Option<&Store>, models: &TurnModels, params: &Value) {
    let (Some(thread), Some(turn), Some(model)) = (
        params.get("threadId").and_then(Value::as_str),
        event_turn_id(params),
        params.get("toModel").and_then(Value::as_str),
    ) else {
        return;
    };
    models
        .lock()
        .unwrap()
        .insert((thread.to_string(), turn.to_string()), model.to_string());
    let identity = crate::store::InvocationIdentity {
        harness: "codex".into(),
        model: model.to_string(),
        provider: None,
    };
    let record = |store: &Store| store.record_native_reroute(&reroute_key(thread, turn), &identity);
    if let Err(error) = store.map_or_else(|| Store::open().and_then(|store| record(&store)), record)
    {
        eprintln!("orx up: could not record codex reroute: {error}");
    }
}

fn rerouted_model(store: &Store, thread: &str, turn: &str) -> Option<String> {
    let identity = store.native_invocation_identity("codex", &reroute_key(thread, turn));
    Some(identity.ok()??.model)
}

fn capture_token_notification(
    ctx: &mut TurnCtx,
    models: &TurnModels,
    method: &str,
    params: &Value,
) {
    if let Some(usage) = token_notification(None, models, method, params) {
        ctx.record_cumulative_usage(
            usage.thread,
            usage.turn,
            usage.model.as_deref(),
            usage.total,
            usage.last,
        );
    }
}

pub(crate) fn record_unowned(session: &str, models: &TurnModels, method: &str, params: &Value) {
    if !matches!(method, "thread/tokenUsage/updated" | "turn/completed") {
        return;
    }
    if let Err(error) =
        Store::open().and_then(|store| record_unowned_in(&store, session, models, method, params))
    {
        eprintln!("orx up: could not record codex sub-agent usage: {error}");
    }
}

pub(crate) fn record_unowned_in(
    store: &Store,
    session: &str,
    models: &TurnModels,
    method: &str,
    params: &Value,
) -> Result<()> {
    let execution = |thread: &str, turn: &str| format!("codex-late:{session}:{thread}:{turn}");
    if method == "turn/completed" {
        let (Some(thread), Some(turn)) = (
            params.get("threadId").and_then(Value::as_str),
            event_turn_id(params),
        ) else {
            return Ok(());
        };
        let outcome = match params.pointer("/turn/status").and_then(Value::as_str) {
            Some("completed") => "done",
            Some("interrupted") => "cancelled",
            Some("failed") => "failed",
            _ => return Ok(()),
        };
        return store.finalize_turn_usage(&execution(thread, turn), outcome);
    }
    let Some(usage) = token_notification(Some(store), models, method, params) else {
        return Ok(());
    };
    if store.cumulative_counted("codex", usage.thread, usage.turn, &usage.total)? {
        return Ok(());
    }
    let execution = execution(usage.thread, usage.turn);
    store.begin_usage_execution(&execution, &execution, "codex")?;
    store.record_cumulative_usage(
        &execution,
        "codex",
        usage.thread,
        usage.turn,
        usage.model.as_deref(),
        &usage.total,
        &usage.last,
    )
}

pub(crate) fn close_unowned(session: &str) {
    if let Err(error) = Store::open().and_then(|store| {
        store.finalize_usage_turns(&format!("codex-late:{session}:"), "cancelled")
    }) {
        eprintln!("orx up: could not close codex sub-agent usage: {error}");
    }
}

pub(crate) fn running_turn_identity(thread: &str) -> Option<crate::store::InvocationIdentity> {
    let rollout = std::fs::read_to_string(native_store::codex_session(thread).ok()??.path).ok()?;
    running_turn_identity_in(&Store::open().ok()?, thread, &rollout)
}

fn running_turn_identity_in(
    store: &Store,
    thread: &str,
    rollout: &str,
) -> Option<crate::store::InvocationIdentity> {
    let (turn, model) = running_turn(rollout)?;
    Some(crate::store::InvocationIdentity {
        harness: "codex".into(),
        model: rerouted_model(store, thread, &turn).or(model)?,
        provider: None,
    })
}

fn running_turn(rollout: &str) -> Option<(String, Option<String>)> {
    let mut running: Option<(String, Option<String>)> = None;
    for line in rollout.lines() {
        let Ok(record) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let payload = &record["payload"];
        let turn = payload["turn_id"].as_str();
        let current = running.as_ref().map(|(id, _)| id.as_str());
        match (record["type"].as_str(), payload["type"].as_str()) {
            (Some("event_msg"), Some("task_started")) => {
                running = turn.map(|turn| (turn.to_string(), None));
            }
            (Some("event_msg"), Some("task_complete" | "turn_aborted")) if turn == current => {
                running = None;
            }
            (Some("turn_context"), _) if turn.is_some() && turn == current => {
                if let Some((_, model)) = &mut running {
                    *model = payload["model"].as_str().map(str::to_string);
                }
            }
            _ => {}
        }
    }
    running
}

fn rollout_turn_model(thread: &str, turn: &str) -> Option<String> {
    let rollout = std::fs::read_to_string(native_store::codex_session(thread).ok()??.path).ok()?;
    turn_context_model(&rollout, turn)
}

fn turn_context_model(rollout: &str, turn: &str) -> Option<String> {
    rollout.lines().find_map(|line| {
        let record: Value = serde_json::from_str(line).ok()?;
        (record["type"] == "turn_context" && record.pointer("/payload/turn_id")? == turn)
            .then(|| {
                record
                    .pointer("/payload/model")?
                    .as_str()
                    .map(str::to_string)
            })
            .flatten()
    })
}

fn codex_used_tokens(usage: Option<&Value>) -> Option<u64> {
    let usage = usage?;
    let field = |name: &str| usage.get(name).and_then(Value::as_u64).unwrap_or(0);
    let total = field("input_tokens") + field("output_tokens");
    (total > 0).then_some(total)
}

fn token_count_usage(info: &Value) -> (Option<u64>, Option<u64>) {
    let usage = info
        .get("last_token_usage")
        .filter(|v| !v.is_null())
        .or_else(|| info.get("total_token_usage"));
    let window = info.get("model_context_window").and_then(Value::as_u64);
    (codex_used_tokens(usage), window)
}

const CODEX_REASONING_LEVELS: [&str; 4] = ["low", "medium", "high", "xhigh"];

async fn codex_model_list(bin: &Path, home: Option<&Path>) -> Option<Value> {
    codex_rpc(bin, home, "model/list", json!({}))
        .await
        .ok()?
        .get("result")
        .cloned()
}

pub(crate) async fn codex_luna(profile: Option<&str>) -> Result<Option<(String, String)>> {
    let bin = find_codex().ok_or_else(|| anyhow!("Codex is not installed"))?;
    let home = profile
        .map(|id| crate::local::agent_profiles::prepare(id, "codex"))
        .transpose()?;
    let catalog = codex_model_list(&bin, home.as_deref())
        .await
        .ok_or_else(|| anyhow!("Codex did not list its models"))?;
    let mut lunas: Vec<_> = parse_model_list(&catalog, None)
        .into_iter()
        .filter(|model| {
            crate::local::model_routes::canonical(&model.id)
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
        let permit = super::detect::detect_spawn_permit().await;
        if answered.is_closed() {
            return;
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        let mut cmd = crate::process::tokio_command(&bin);
        cmd.arg("app-server")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        prepare_env(&mut cmd);
        if let Some(home) = &home {
            cmd.env("CODEX_HOME", home);
        }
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
        crate::process::let_probe_exit(child, lines.into_inner()).await;
        drop(permit);
    });
    answer.await.unwrap_or(Err(Unanswered::Closed))
}

const RATE_LIMITS: &str = "account/rateLimits/read";

#[derive(Debug, PartialEq)]
pub(crate) enum AccountError {
    Unsupported,
    Rejected(String),
    Unanswered(String),
}

/// One request about `profile`'s account, asked of a chat's live app-server
/// signed in to it when there is one, since two processes refreshing the same
/// single-use ChatGPT token can sign the user out; else of a throwaway one.
async fn account_request(
    codex: &crate::local::codex::CodexHost,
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
    match codex_rpc(bin, home, method, params).await {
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

pub(crate) async fn read_plan(
    codex: &crate::local::codex::CodexHost,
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

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ResetOutcome {
    Reset,
    NothingToReset,
    NoCredit,
    AlreadyRedeemed,
}

pub(crate) async fn consume_reset(
    codex: &crate::local::codex::CodexHost,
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
    let rfc3339 = |seconds: i64| crate::telemetry::iso8601_utc(seconds * 1000);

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

fn parse_model_list(result: &Value, configured_effort: Option<&str>) -> Vec<ModelInfo> {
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

pub struct Codex;

#[derive(Deserialize)]
struct CodexConfig {
    model: Option<String>,
    profile: Option<String>,
    #[serde(default)]
    profiles: HashMap<String, CodexProfile>,
    model_provider: Option<String>,
    model_reasoning_effort: Option<String>,
    model_catalog_json: Option<String>,
    #[serde(default)]
    model_providers: HashMap<String, CodexProvider>,
}

#[derive(Deserialize)]
struct CodexProfile {
    model: Option<String>,
}

fn codex_default_model(raw: Option<&str>, catalog: Option<&Value>) -> Option<String> {
    raw.and_then(|raw| toml::from_str::<CodexConfig>(raw).ok())
        .and_then(|c| {
            c.profile
                .as_ref()
                .and_then(|profile| c.profiles.get(profile))
                .and_then(|profile| profile.model.clone())
                .or(c.model)
        })
        .or_else(|| {
            catalog?["data"]
                .as_array()?
                .iter()
                .find(|m| m["isDefault"] == true)
                .and_then(|m| m["model"].as_str().or_else(|| m["id"].as_str()))
                .map(str::to_owned)
        })
}

fn parse_configured_effort(raw: &str) -> Option<String> {
    toml::from_str::<CodexConfig>(raw)
        .ok()?
        .model_reasoning_effort
}

#[derive(Deserialize)]
struct CodexProvider {
    env_key: Option<String>,
    #[serde(default)]
    requires_openai_auth: bool,
}

struct CustomProvider {
    env_key: Option<String>,
    has_model_catalog: bool,
}

impl CustomProvider {
    fn is_ready(&self) -> bool {
        match self.env_key.as_deref() {
            Some(key) => super::detect::api_key(key).is_some(),
            None => true,
        }
    }
}

pub(super) fn provider_env_key(config: &Path) -> Option<String> {
    parse_custom_provider(&std::fs::read_to_string(config).ok()?)?.env_key
}

fn parse_custom_provider(raw: &str) -> Option<CustomProvider> {
    let cfg: CodexConfig = toml::from_str(raw).ok()?;
    let provider = cfg.model_providers.get(cfg.model_provider.as_deref()?)?;
    if provider.requires_openai_auth {
        return None;
    }
    Some(CustomProvider {
        env_key: provider.env_key.clone(),
        has_model_catalog: cfg
            .model_catalog_json
            .is_some_and(|path| !path.trim().is_empty()),
    })
}

pub(super) fn codex_candidates() -> Vec<PathBuf> {
    installs(
        "codex",
        codex_install_dirs(crate::config::home_dir().as_deref()),
    )
    .into_iter()
    .map(resolve_symlinks)
    .collect()
}

fn codex_install_dirs(home: Option<&Path>) -> Vec<PathBuf> {
    let chatgpt_apps = [
        Some(PathBuf::from("/Applications")),
        home.map(|home| home.join("Applications")),
    ];
    cfg!(windows)
        .then(crate::config::data_local_dir)
        .flatten()
        .map(|dir| dir.join("Programs/OpenAI/Codex/bin"))
        .into_iter()
        .chain(
            chatgpt_apps
                .into_iter()
                .flatten()
                .filter(|_| cfg!(target_os = "macos"))
                .map(|apps| apps.join("ChatGPT.app/Contents/Resources/codex-cli/bin")),
        )
        .collect()
}

pub fn find_codex() -> Option<PathBuf> {
    super::detect::selected_bin("codex", codex_candidates())
}

pub(super) async fn find_codex_working() -> Option<(PathBuf, super::detect::BinProbe)> {
    super::detect::select_working("codex", codex_candidates(), None).await
}

pub(crate) fn find_codex_required() -> Result<PathBuf> {
    find_codex().ok_or_else(|| {
        anyhow!("codex not found on PATH — install Codex and run `codex login` first")
    })
}

fn read_auth(home: &Path, info: &mut HarnessInfo) {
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

pub(crate) async fn profile_auth(bin: Option<&Path>, home: &Path, version: Option<&str>) -> Value {
    let mut info = HarnessInfo::new("codex", "OpenAI Codex");
    read_auth(home, &mut info);
    let state = if info.authenticated {
        super::HarnessAuthState::Ready
    } else {
        super::HarnessAuthState::NeedsLogin
    };
    let catalog = match bin {
        Some(bin) if info.authenticated => codex_model_list(bin, Some(home)).await,
        _ => None,
    };
    let mut entry = json!({
        "authenticated": info.authenticated,
        "supportsSteering": info.authenticated && !codex_exec_forced()
            && version.and_then(parse_version).is_some_and(|version| version >= MIN_APP_SERVER_VERSION),
        "authState": state,
        "authMethod": info.auth_method,
        "loginEligible": true,
        "account": info.account,
        "accountName": info.account_name,
        "plan": info.plan,
    });
    let raw = std::fs::read_to_string(home.join("config.toml")).ok();
    entry["defaultModel"] = json!(codex_default_model(raw.as_deref(), catalog.as_ref()));
    if let Some(catalog) = catalog {
        entry["models"] = json!(parse_model_list(
            &catalog,
            raw.as_deref().and_then(parse_configured_effort).as_deref()
        ));
    }
    entry
}

async fn codex_one_shot(bin: &Path, request: OneShot<'_>) -> Result<String> {
    codex_exec_one_shot(bin, request, false)
        .await
        .map(|reply| reply.text)
}

const NO_TOOLS: &[&str] = &[
    "features.shell_tool=false",
    "features.unified_exec=false",
    "features.apply_patch_freeform=false",
    "features.image_generation=false",
    "features.multi_agent=false",
    "features.apps=false",
    "features.browser_use=false",
    "features.computer_use=false",
    "features.in_app_browser=false",
    "features.sleep_tool=false",
    "features.goals=false",
    "features.hooks=false",
    "features.tool_suggest=false",
    "features.skill_search=false",
    "features.code_mode_host=false",
    "web_search=\"disabled\"",
];

const WORDS_ONLY: &[&str] = &["agent_message", "reasoning", "error"];

async fn codex_exec_one_shot(
    bin: &Path,
    request: OneShot<'_>,
    tool_free: bool,
) -> Result<OneShotReply> {
    let effort = match request.quality {
        OneShotQuality::Cheap => "low",
        OneShotQuality::Standard => "medium",
    };
    let message = format!("{}\n\n{}", request.system, request.prompt);
    let mut cmd = crate::process::tokio_command(bin);
    cmd.args(["exec", "--ephemeral", "--json", "--skip-git-repo-check"])
        .args(["-c", "sandbox_mode=\"read-only\""])
        .args(["-c", "approval_policy=\"never\""])
        .args(["-c", &format!("model_reasoning_effort=\"{effort}\"")])
        .args(request.model.iter().flat_map(|model| ["-m", model]))
        .args(["-c", "mcp_servers={}"])
        .args(["-c", "features.plugins=false"])
        .args(["-c", "features.hooks=false"]);
    if tool_free {
        cmd.args(NO_TOOLS.iter().flat_map(|switch| ["-c", switch]));
    }
    cmd.arg(&message)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .current_dir(std::env::temp_dir());
    prepare_env(&mut cmd);
    let (home, name) = match request.profile {
        Some(id) => (crate::local::agent_profiles::prepare(id, "codex")?, id),
        None => (native_store::prepare_codex(NativeStore::Isolated)?, "codex"),
    };
    let sqlite = native_store::codex_home(NativeStore::Isolated);
    cmd.env(
        "CODEX_HOME",
        native_store::prepare_codex_one_shot(&home, name)?,
    );
    cmd.args([
        "-c",
        &format!("sqlite_home={}", native_store::toml_string(&sqlite)),
    ]);
    cmd.env("NO_COLOR", "1");
    let deadline = tokio::time::Instant::now() + request.timeout;
    let timeout = request.timeout.as_secs();
    let mut child = cmd.spawn()?;
    let stdout = child.stdout.take().ok_or_else(|| anyhow!("no stdout"))?;
    let (status, last, error, usage) = tokio::spawn(async move {
        let mut lines = BufReader::new(stdout).lines();
        let mut last = None;
        let mut error = None;
        let mut usage = None;
        let finished = tokio::time::timeout_at(deadline, async {
            while let Ok(Some(line)) = lines.next_line().await {
                if tool_free {
                    if let Some(refusal) = exec_line_tool(&line) {
                        let _ = child.kill().await;
                        return Err(anyhow!("{refusal}"));
                    }
                }
                if let Some(text) = exec_line_agent_message(&line) {
                    last = Some(text);
                } else if let Some(message) = exec_line_error(&line) {
                    error = Some(message);
                } else if let Some(used) = exec_line_usage(&line) {
                    usage = Some(used);
                }
            }
            Ok(child.wait().await?)
        })
        .await;
        let Ok(status) = finished else {
            crate::process::ask_agent_to_stop(&mut child, None).await;
            return Err(anyhow!("timed out after {timeout}s"));
        };
        Ok((status?, last, error, usage))
    })
    .await??;
    match (status.success(), last, error) {
        (_, _, Some(error)) if error.is::<super::OneShotAuthError>() => Err(error),
        (true, Some(text), _) => Ok(OneShotReply { text, usage }),
        (_, _, Some(error)) => Err(error),
        (true, None, None) => Err(anyhow!("returned no reply")),
        (false, _, None) => Err(anyhow!("{status}")),
    }
}

fn exec_line_tool(line: &str) -> Option<String> {
    let event = serde_json::from_str::<Value>(line).ok()?;
    let item = event.get("item")?;
    let kind = item
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    if !WORDS_ONLY.contains(&kind) {
        return Some(format!(
            "Codex started a {kind} in a request that allows no tools, so it was stopped"
        ));
    }
    let message = item.get("message").and_then(Value::as_str)?;
    let ignored = NO_TOOLS
        .iter()
        .map(|switch| switch.split('=').next().unwrap_or(switch))
        .find(|key| message.contains(&format!("`{key}` is ignored")))?;
    Some(format!(
        "This Codex does not know `{ignored}`, so it cannot run a request without tools; update Codex"
    ))
}

fn exec_line_usage(line: &str) -> Option<OneShotUsage> {
    let event = serde_json::from_str::<Value>(line).ok()?;
    if event.get("type").and_then(Value::as_str) != Some("turn.completed") {
        return None;
    }
    let usage = event.get("usage")?;
    Some(OneShotUsage {
        input_tokens: usage
            .get("input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or_default(),
        output_tokens: usage
            .get("output_tokens")
            .and_then(Value::as_u64)
            .unwrap_or_default(),
        cost_usd: None,
    })
}

fn exec_line_error(line: &str) -> Option<crate::error::Error> {
    let event = serde_json::from_str::<Value>(line).ok()?;
    let message = match event.get("type").and_then(Value::as_str)? {
        "error" => event.get("message"),
        "turn.failed" => event.get("error").and_then(|error| error.get("message")),
        _ => None,
    }?
    .as_str()?;
    let nested = serde_json::from_str::<Value>(message).ok();
    if nested.as_ref().is_some_and(|body| {
        body["status"] == 401 || body["error"]["type"] == "authentication_error"
    }) {
        return Some(super::OneShotAuthError.into());
    }
    let inner = nested
        .as_ref()
        .and_then(|body| body["error"]["message"].as_str());
    Some(super::one_shot_request_error(inner.unwrap_or(message)))
}

fn exec_line_agent_message(line: &str) -> Option<String> {
    let event = serde_json::from_str::<Value>(line).ok()?;
    let msg = event.get("msg").unwrap_or(&event);
    match msg.get("type").and_then(Value::as_str)? {
        "agent_message" => msg
            .get("message")
            .and_then(Value::as_str)
            .map(str::to_string),
        "item.completed" => {
            let item = msg.get("item")?;
            if item.get("type").and_then(Value::as_str) != Some("agent_message") {
                return None;
            }
            item.get("text").and_then(Value::as_str).map(str::to_string)
        }
        _ => None,
    }
}

fn codex_plan_label(plan: &str) -> String {
    match plan {
        "prolite" => "Pro 100".into(),
        "pro" => "Pro 200".into(),
        "promax" => "Pro 500".into(),
        _ => title_case(plan),
    }
}

impl Codex {
    async fn detect_at(&self, snapshot: bool) -> Option<HarnessInfo> {
        let mut info = HarnessInfo::new(self.id(), self.name());
        let home = native_store::codex_home(NativeStore::Legacy);
        let config_raw = std::fs::read_to_string(home.join("config.toml")).ok();
        let custom_provider = config_raw.as_deref().and_then(parse_custom_provider);
        let configured_effort = config_raw.as_deref().and_then(parse_configured_effort);

        if let Some(provider) = custom_provider.as_ref() {
            info.auth_method = provider.env_key.as_ref().map(|_| "apiKey");
            if provider.is_ready() {
                info.authenticated = true;
            } else if let Some(key) = provider.env_key.as_deref() {
                info.agent_note = Some(format!(
                    "Set `{key}` for the configured Codex model provider."
                ));
            }
        } else {
            read_auth(&home, &mut info);
        }

        let want_catalog = !snapshot
            && info.authenticated
            && custom_provider
                .as_ref()
                .is_none_or(|provider| provider.has_model_catalog);
        let mut catalog = None;
        if snapshot {
            super::detect::record_selected(
                &mut info,
                true,
                "codex",
                find_codex,
                find_codex_working(),
            )
            .await;
        } else {
            let (selected, probed) = super::detect::select_and_speculate(
                "codex",
                codex_candidates(),
                None,
                move |bin| async move {
                    if want_catalog {
                        codex_model_list(&bin, None).await
                    } else {
                        None
                    }
                },
            )
            .await;
            if let Some((bin, probe)) = selected {
                info.record_bin(&bin, probe);
            }
            catalog = probed.flatten();
        }

        if info.installed && !info.install_broken {
            info.auth_state = if info.authenticated {
                super::HarnessAuthState::Ready
            } else if custom_provider.is_none()
                && home.join("auth.json").exists()
                && read_json(home.join("auth.json")).is_none()
            {
                super::HarnessAuthState::Unknown
            } else {
                super::HarnessAuthState::NeedsLogin
            };
        }
        info.agent_ready = info.ready();
        if info.agent_ready {
            let catalog_answered = catalog.is_some();
            info.configured_model = codex_default_model(config_raw.as_deref(), catalog.as_ref());
            info = info.with_models(
                catalog
                    .as_ref()
                    .map(|c| parse_model_list(c, configured_effort.as_deref()))
                    .unwrap_or_default(),
            );
            if want_catalog && !catalog_answered {
                info.agent_note = Some(
                    "Could not load Codex models. Re-check this agent or update Codex.".to_string(),
                );
            }
            let parsed = info.version.as_deref().and_then(parse_version);
            let too_old = parsed.is_some_and(|v| v < MIN_APP_SERVER_VERSION);
            let supported = !snapshot
                && app_server_supported(Some(
                    !too_old
                        && (catalog_answered
                            || parsed.is_some_and(|v| v >= MIN_APP_SERVER_VERSION)),
                ))
                .await;
            info.supports_steering = !codex_exec_forced() && supported;
            if too_old {
                let legacy_note = "This Codex version chats via the legacy exec path — update to 0.144+ for plan mode & permission prompts.";
                info.agent_note = Some(match info.agent_note.take() {
                    Some(note) => format!("{note} {legacy_note}"),
                    None => legacy_note.to_string(),
                });
            }
        } else if info.install_broken {
            info.agent_note = Some(info.broken_note("Reinstall it"));
        } else if info.agent_note.is_some() {
        } else if info.installed {
            info.agent_note = Some("Sign in with `codex login` to chat with it here.".to_string());
        } else {
            info.agent_note = Some("Install Codex, then sign in with `codex login`.".to_string());
        }
        Some(info)
    }
}

const COMPACT_TURN_TIMEOUT: Duration = Duration::from_secs(300);

async fn resume_for_compaction(
    client: &CodexClient,
    thread_id: &str,
    path: &Path,
    mut setup: Value,
) -> Result<()> {
    if client.resumed_thread().as_deref() == Some(thread_id) {
        return Ok(());
    }
    setup["threadId"] = Value::String(thread_id.to_string());
    setup["path"] = Value::String(path.to_string_lossy().into_owned());
    let resumed = client.request("thread/resume", setup).await?;
    if resumed.pointer("/thread/id").and_then(Value::as_str) != Some(thread_id) {
        return Err(anyhow!(
            "Codex resumed a different thread — cannot compact this chat"
        ));
    }
    client.set_thread_model(resumed.get("model").and_then(Value::as_str));
    client.set_resumed_thread(thread_id);
    Ok(())
}

#[async_trait]
impl Harness for Codex {
    fn id(&self) -> &'static str {
        "codex"
    }

    fn name(&self) -> &'static str {
        "OpenAI Codex"
    }

    fn supports_chat(&self) -> bool {
        true
    }

    fn supports_compaction(&self) -> bool {
        true
    }

    async fn compact(&self, ctx: &CompactCtx) -> Result<CompactOutcome> {
        let Some(thread_id) = ctx.native_session_id.as_deref() else {
            return Ok(CompactOutcome::Fallback);
        };
        if !runs_app_server().await {
            return Ok(CompactOutcome::Fallback);
        }
        if let Some(profile) = &ctx.profile {
            crate::local::agent_profiles::prepare(profile, "codex")?;
        }
        let live = ctx.host.codex.client_for(&ctx.session_id).await;
        let client = match live {
            Some(client)
                if client.resumed_thread().as_deref() == Some(thread_id)
                    && client.profile == ctx.profile =>
            {
                client
            }
            _ => {
                let Some(session) = codex_native_session(thread_id, ctx.profile.is_some()).await?
                else {
                    if ctx.profile.is_some() {
                        return Ok(CompactOutcome::Fallback);
                    }
                    return Err(anyhow!(
                        "Codex's saved thread is missing — cannot compact this chat"
                    ));
                };
                let (repo, playbook_md) = codex_playbook(&ctx.project, &ctx.session_id).await?;
                let client = ctx
                    .host
                    .codex
                    .ensure(&ctx.session_id, session.store, ctx.profile.as_deref())
                    .await?;
                let config = match codex_turn_config(&client, &repo).await {
                    Err(_) if ctx.permission_mode == Some(PermissionMode::Bypass) => Value::Null,
                    config => config?,
                };
                let auto_review_supported = config_supports_auto_review(&config)
                    && super::detect::api_key("OPENAI_BASE_URL").is_none();
                let mut setup = codex_thread_setup(
                    &repo,
                    &playbook_md,
                    ctx.permission_mode,
                    auto_review_supported,
                    ctx.model.as_deref(),
                    ctx.service_tier.as_deref(),
                    &config,
                )?;
                add_orx_server(&mut setup["config"], &ctx.session_id, ctx.host.up_port());
                resume_for_compaction(&client, thread_id, &session.path, setup).await?;
                client
            }
        };
        // `thread/compact/start` only starts a turn: codex compacts in the
        // background and reports through the same stream a prompt would, so the
        // request returning is not the compaction being done.
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let _route = client.register_turn(tx);
        client
            .request(
                "thread/compact/start",
                serde_json::json!({ "threadId": thread_id }),
            )
            .await?;
        let mut compaction_turn: Option<String> = None;
        let settle = async {
            loop {
                let Some(event) = rx.recv().await else {
                    return Err(anyhow!("codex stopped reporting during compaction"));
                };
                let event = match event {
                    TurnEvent::At { event, .. } => *event,
                    event => event,
                };
                let (method, params) = match event {
                    TurnEvent::At { .. } => unreachable!("nested Codex event offset"),
                    TurnEvent::StartResult(_) => continue,
                    TurnEvent::Notification { method, params } => (method, params),
                    TurnEvent::Request { id, .. } => {
                        let _ = client.respond_decline(&id).await;
                        continue;
                    }
                    TurnEvent::Closed => return Err(anyhow!("codex closed during compaction")),
                };
                if params.get("threadId").and_then(Value::as_str) != Some(thread_id) {
                    record_unowned(client.session_id(), client.turn_models(), &method, &params);
                    continue;
                }
                let event_turn = event_turn_id(&params);
                match method.as_str() {
                    "turn/started" if compaction_turn.is_none() => {
                        compaction_turn = event_turn.map(str::to_string);
                    }
                    "turn/completed"
                        if compaction_turn.is_some()
                            && event_turn == compaction_turn.as_deref() =>
                    {
                        let turn = params.get("turn").cloned().unwrap_or(Value::Null);
                        match turn.get("status").and_then(Value::as_str).unwrap_or("") {
                            "completed" => return Ok(()),
                            "inProgress" => {}
                            "failed" => {
                                return Err(anyhow!(
                                    "codex compaction failed: {}",
                                    error_message(turn.get("error"))
                                ))
                            }
                            other => {
                                return Err(anyhow!("codex compaction ended as `{other}`"));
                            }
                        }
                    }
                    _ => {}
                }
            }
        };
        match tokio::time::timeout(COMPACT_TURN_TIMEOUT, settle).await {
            Ok(result) => result?,
            Err(_) => {
                if let Some(turn_id) = compaction_turn {
                    let _ = client
                        .request(
                            "turn/interrupt",
                            serde_json::json!({ "threadId": thread_id, "turnId": turn_id }),
                        )
                        .await;
                }
                return Err(anyhow!(
                    "codex did not finish compacting within {}s",
                    COMPACT_TURN_TIMEOUT.as_secs()
                ));
            }
        }
        Ok(CompactOutcome::Native)
    }

    fn supports_steering(&self) -> bool {
        true
    }

    async fn detect(&self) -> Option<HarnessInfo> {
        self.detect_at(false).await
    }

    async fn detect_snapshot(&self) -> Option<HarnessInfo> {
        self.detect_at(true).await
    }

    fn supports_resume(&self) -> bool {
        true
    }

    async fn adopt(
        &self,
        chat: &Arc<crate::local::chat::ChatHost>,
        adoption: super::Adoption,
    ) -> Result<()> {
        if adoption.state["per_turn"] == true {
            if adoption.resume_at.is_none() {
                return Err(anyhow!("Codex exec child has no turn checkpoint"));
            }
            return Ok(());
        }
        chat.codex.adopt(adoption).await
    }

    async fn run_turn(&self, ctx: &mut TurnCtx) -> TurnResult {
        if ctx
            .resume
            .as_ref()
            .is_some_and(|r| r.state.get("counter").is_some())
            || (ctx.resume.is_none() && !runs_app_server().await)
        {
            let result = run_turn_exec(ctx).await;
            if result.is_err() && ctx.delivery_state() == DeliveryState::Unknown {
                ctx.mark_delivery(DeliveryState::NotSent);
            }
            return result
                .map(|()| TurnOutcome::Completed)
                .map_err(|error| TurnFailure::adapter(error, ctx.delivery_state()));
        }
        run_turn_app_server(ctx)
            .await
            .map(|()| TurnOutcome::Completed)
            .map_err(|error| TurnFailure::adapter(error, ctx.delivery_state()))
    }

    async fn run_one_shot(&self, request: OneShot<'_>) -> Result<String> {
        let bin = find_codex().ok_or_else(|| anyhow!("{} is not installed", self.name()))?;
        codex_one_shot(&bin, request).await
    }

    fn runs_without_tools(&self) -> bool {
        true
    }

    async fn one_shot_without_tools(&self, request: OneShot<'_>) -> Result<OneShotReply> {
        let bin = find_codex().ok_or_else(|| anyhow!("{} is not installed", self.name()))?;
        codex_exec_one_shot(&bin, request, true).await
    }

    fn options(&self) -> HarnessOptions {
        HarnessOptions::none()
            .with_permission_choices(
                vec![
                    OptionChoice::described(
                        "ask",
                        "Ask for approval",
                        "Ask before commands that need elevated access",
                    ),
                    OptionChoice::described(
                        "approve-for-me",
                        "Approve for me",
                        "Codex reviews approval requests automatically",
                    ),
                    OptionChoice::described(
                        "full-access",
                        "Full access",
                        "Run without sandbox or approval prompts",
                    ),
                ],
                "approve-for-me",
                PlanActivation::Command,
            )
            .with_reasoning_levels(&CODEX_REASONING_LEVELS)
    }

    async fn resume_from_prompt(
        &self,
        ctx: &ResumeCtx,
        prompt: &WirePrompt,
        answer: &PromptAnswer,
    ) -> Result<ResumeAction> {
        match prompt.kind.as_str() {
            "plan" => {
                if !answer.approve && answer.note.as_deref().is_none_or(|s| s.trim().is_empty()) {
                    return Ok(ResumeAction::Nothing);
                }
                let note = answer.note.as_deref().filter(|s| !s.trim().is_empty());
                let (text, plan_mode) = if answer.approve {
                    let mut text = "Implement the plan.".to_string();
                    if let Some(note) = note {
                        text.push_str(&format!("\n\nAdditional guidance: {note}"));
                    }
                    (text, false)
                } else {
                    (synthesize_resume("plan", answer).0, true)
                };
                Ok(ResumeAction::SendMessage {
                    text,
                    mode: None,
                    plan_mode: Some(plan_mode),
                })
            }
            "question" if prompt.native_id.is_none() => {
                if !answer.approve {
                    return Ok(ResumeAction::Handled { plan_mode: None });
                }
                let (text, shown) = answer.as_written(async_question_answer(prompt, answer)?);
                ctx.host
                    .steer_message(
                        &ctx.session_id,
                        text,
                        Default::default(),
                        Vec::new(),
                        Vec::new(),
                        None,
                        shown,
                    )
                    .await?;
                Ok(ResumeAction::Handled { plan_mode: None })
            }
            "permission" | "question" => {
                if !ctx.is_busy().await {
                    ctx.host
                        .resolve_zombie_prompt(&ctx.session_id, &answer.prompt_id);
                    return Err(anyhow!(
                        "this turn is no longer running — its prompt can't be answered"
                    ));
                }
                let native = prompt
                    .native_id
                    .as_deref()
                    .ok_or_else(|| anyhow!("codex prompt has no reply id"))?;
                let rpc_id: Value = serde_json::from_str(native)
                    .map_err(|_| anyhow!("codex prompt reply id is invalid"))?;
                let client = ctx
                    .host
                    .codex
                    .client_for(&ctx.session_id)
                    .await
                    .ok_or_else(|| {
                        anyhow!("Codex app-server is not running — cannot deliver the reply")
                    })?;
                let reply = if prompt.kind == "permission" {
                    client.approval_reply(&rpc_id, answer.approve)
                } else {
                    user_input_reply(prompt, answer)?
                };
                client.respond(&rpc_id, reply).await?;
                Ok(ResumeAction::Handled { plan_mode: None })
            }
            other => Err(anyhow!("codex cannot reply to a `{other}` prompt")),
        }
    }

    fn config_home(&self) -> Option<PathBuf> {
        Some(native_store::codex_home(NativeStore::Legacy))
    }

    fn native_skill_roots(&self) -> Vec<PathBuf> {
        [
            crate::config::home_dir().map(|home| home.join(".agents/skills")),
            self.config_home().map(|home| home.join("skills")),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    fn skill_target(&self) -> Option<PathBuf> {
        Some(
            crate::config::home_dir()?
                .join(".agents")
                .join("skills")
                .join("orx")
                .join("SKILL.md"),
        )
    }

    fn skill_shim(&self) -> Option<&'static str> {
        Some(super::CLAUDE_SKILL)
    }

    fn extra_skill_targets(&self) -> Vec<(PathBuf, &'static str)> {
        vec![(
            native_store::codex_home(NativeStore::Legacy)
                .join("prompts")
                .join("orx.md"),
            super::CODEX_PROMPT,
        )]
    }

    fn session_skills_dir(&self) -> Option<&'static str> {
        Some(".agents/skills")
    }

    fn plugin_skills_dirs(&self) -> Vec<(String, PathBuf)> {
        type Inventory = (std::time::Instant, PathBuf, Vec<(String, PathBuf)>);
        static CACHE: std::sync::Mutex<Option<Inventory>> = std::sync::Mutex::new(None);
        let home = native_store::codex_home(NativeStore::Legacy);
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
            runtime.block_on(async {
                let mut cmd = crate::process::tokio_command(bin);
                cmd.args(["plugin", "list", "--json"])
                    .env("CODEX_HOME", &worker_home)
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

const MIN_APP_SERVER_VERSION: (u64, u64, u64) = (0, 144, 0);

fn codex_exec_forced() -> bool {
    std::env::var("ORX_CODEX_EXEC").is_ok_and(|v| !v.is_empty() && v != "0")
}

async fn runs_app_server() -> bool {
    !codex_exec_forced() && app_server_supported(None).await
}

async fn app_server_supported(known: Option<bool>) -> bool {
    static SUPPORTED: tokio::sync::OnceCell<bool> = tokio::sync::OnceCell::const_new();
    *SUPPORTED
        .get_or_init(|| async move {
            match known {
                Some(known) => known,
                None => match find_codex() {
                    Some(bin) => bin_version(&bin)
                        .await
                        .as_deref()
                        .and_then(parse_version)
                        .is_some_and(|v| v >= MIN_APP_SERVER_VERSION),
                    None => false,
                },
            }
        })
        .await
}

fn codex_policies(
    mode: Option<PermissionMode>,
    auto_review_supported: bool,
) -> (&'static str, &'static str, &'static str) {
    match mode.unwrap_or(PermissionMode::Auto) {
        PermissionMode::Bypass => ("danger-full-access", "never", "user"),
        PermissionMode::Plan => ("workspace-write", "on-request", "user"),
        PermissionMode::Auto if auto_review_supported => {
            ("workspace-write", "on-request", "auto_review")
        }
        _ => ("workspace-write", "on-request", "user"),
    }
}

fn config_supports_auto_review(response: &Value) -> bool {
    let Some(config) = response.get("config").and_then(Value::as_object) else {
        return false;
    };
    let first_party_provider = match config.get("model_provider") {
        Some(Value::Null) => true,
        Some(Value::String(provider)) => provider == "openai",
        _ => false,
    };
    let first_party_url = match config.get("openai_base_url") {
        Some(Value::Null) => true,
        Some(Value::String(url)) => url.trim().is_empty(),
        _ => false,
    };
    first_party_provider && first_party_url
}

async fn codex_turn_config(client: &CodexClient, workspace: &Path) -> Result<Value> {
    client
        .request(
            "config/read",
            serde_json::json!({
                "cwd": workspace.to_string_lossy(),
                "includeLayers": false,
            }),
        )
        .await
        .map_err(|error| anyhow!("Could not read Codex sandbox configuration: {error}"))
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct CodexWorkspaceWrite {
    writable_roots: Vec<String>,
    exclude_tmpdir_env_var: bool,
    exclude_slash_tmp: bool,
}

fn workspace_write_policy(config: &Value, managed_roots: Vec<String>) -> Result<Value> {
    let config = config
        .get("config")
        .and_then(Value::as_object)
        .ok_or_else(|| anyhow!("Codex config/read returned no configuration object"))?;
    let mut settings = match config.get("sandbox_workspace_write") {
        None | Some(Value::Null) => CodexWorkspaceWrite::default(),
        Some(settings) => serde_json::from_value::<CodexWorkspaceWrite>(settings.clone())
            .map_err(|error| anyhow!("Invalid Codex workspace-write configuration: {error}"))?,
    };
    settings.writable_roots.extend(managed_roots);
    Ok(serde_json::json!({
        "type": "workspaceWrite",
        "writableRoots": settings.writable_roots,
        "networkAccess": true,
        "excludeTmpdirEnvVar": settings.exclude_tmpdir_env_var,
        "excludeSlashTmp": settings.exclude_slash_tmp,
    }))
}

async fn sandbox_policy_json(
    mode: Option<PermissionMode>,
    workspace: &Path,
    config: &Value,
) -> Result<Value> {
    Ok(match mode.unwrap_or(PermissionMode::Auto) {
        PermissionMode::Bypass => serde_json::json!({ "type": "dangerFullAccess" }),
        _ => {
            let mut roots: Vec<String> = Vec::new();
            roots.extend(ensure_orx_data_dir().map(|p| p.to_string_lossy().into_owned()));
            roots.push(
                ensure_orx_lifecycle_lock_dir()?
                    .to_string_lossy()
                    .into_owned(),
            );
            roots.extend(
                shared_git_dir(workspace)
                    .await
                    .map(|p| p.to_string_lossy().into_owned()),
            );
            workspace_write_policy(config, roots)?
        }
    })
}

fn collaboration_mode_json(mode: &str, model: &str, effort: Option<&str>) -> Value {
    let mut settings = serde_json::Map::new();
    settings.insert("model".to_string(), Value::String(model.to_string()));
    if let Some(effort) = effort {
        settings.insert(
            "reasoning_effort".to_string(),
            Value::String(effort.to_string()),
        );
    }
    settings.insert("developer_instructions".to_string(), Value::Null);
    serde_json::json!({ "mode": mode, "settings": Value::Object(settings) })
}

fn collaboration_mask_mode(
    plan_mode: bool,
    reset_pending: bool,
    last_mode: Option<&str>,
) -> Option<&'static str> {
    if plan_mode {
        Some("plan")
    } else if reset_pending || last_mode == Some("plan") {
        Some("default")
    } else {
        None
    }
}

enum TurnEnd {
    Done { interrupted: bool },
    Failed(String),
}

fn used_up_until(limits: &Value) -> Option<i64> {
    if limits["limitId"].as_str().is_some_and(|id| id != "codex") {
        return None;
    }
    ["primary", "secondary"]
        .into_iter()
        .filter_map(|window| limits.get(window))
        .filter(|window| {
            window["usedPercent"]
                .as_f64()
                .is_some_and(|used| used >= 100.0)
        })
        .filter_map(|window| window["resetsAt"].as_i64()?.checked_mul(1000))
        .max()
}

fn apply_notification(ctx: &mut TurnCtx, method: &str, params: &Value) -> Option<TurnEnd> {
    if method != "error" {
        ctx.clear_retry_status();
    }
    match method {
        "account/rateLimits/updated" => {
            if let Some(reset_at) = used_up_until(&params["rateLimits"]) {
                ctx.mark_usage_reset_at(reset_at);
            }
            crate::local::usage::observed(&ctx.host, &ctx.harness, ctx.profile.as_deref());
        }
        "thread/tokenUsage/updated" => {
            if let Some(last) = params.pointer("/tokenUsage/last") {
                if let Some(used_tokens) =
                    codex_native_usage(last).total().filter(|total| *total > 0)
                {
                    ctx.report_usage(ContextUsage {
                        used_tokens,
                        context_window: params
                            .pointer("/tokenUsage/modelContextWindow")
                            .and_then(Value::as_u64),
                        ..Default::default()
                    });
                }
            }
        }
        "item/started" | "item/completed" => {
            if let Some(item) = params.get("item") {
                apply_item(ctx, item, method == "item/completed");
            }
        }
        "item/agentMessage/delta" => {
            append_delta(ctx, params, |id| WirePart::text(id, ""));
        }
        "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => {
            append_delta(ctx, params, |id| WirePart::reasoning(id, ""));
        }
        "item/plan/delta" => {
            let plan_delta = |id: String| WirePart::text(id, "");
            if let Some(item_id) = params.get("itemId").and_then(Value::as_str) {
                let part_id = plan_part_id(item_id);
                if !part_exists(ctx, &part_id) {
                    ctx.upsert_part(plan_delta(part_id.clone()));
                }
                if let Some(delta) = params.get("delta").and_then(Value::as_str) {
                    ctx.append_part_text(&part_id, delta);
                }
            }
        }
        "item/commandExecution/outputDelta" => {
            let (Some(item_id), Some(delta)) = (
                params.get("itemId").and_then(Value::as_str),
                params.get("delta").and_then(Value::as_str),
            ) else {
                return None;
            };
            if !part_exists(ctx, item_id) {
                ctx.upsert_part(tool_part(
                    item_id.to_string(),
                    "bash",
                    "running",
                    Some(serde_json::json!({ "command": "" })),
                    None,
                ));
            }
            if let Some(part) = ctx.assistant.parts.iter_mut().find(|p| p.id == item_id) {
                if let Some(state) = part.state.as_mut() {
                    let output = state.output.get_or_insert_with(String::new);
                    output.push_str(delta);
                }
            }
        }
        "error" => {
            let will_retry = params
                .get("willRetry")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if will_retry {
                ctx.show_retry_status("native", "Codex CLI is retrying", 1, None, None);
            } else {
                ctx.mark_native_retry_exhausted();
                ctx.clear_retry_status();
                let mut message = error_message(params.get("error"));
                if let Some(info) = params.get("codexErrorInfo").or_else(|| {
                    params
                        .get("error")
                        .and_then(|error| error.get("codexErrorInfo"))
                }) {
                    message.push_str(&format!("\n\ncodexErrorInfo: {info}"));
                }
                ctx.mark_terminal_failure("codex_terminal", message.clone());
                ctx.push_error(message);
            }
        }
        // Codex 0.144 emits this before the typed review event; ignoring it avoids duplicate rows.
        "guardianWarning" => {}
        "item/autoApprovalReview/started" | "item/autoApprovalReview/completed" => {
            if let Some(message) = guardian_review_failure(params) {
                ctx.push_error(message);
            }
        }
        "turn/completed" => {
            let turn = params.get("turn").unwrap_or(&Value::Null);
            let usage = turn
                .get("usage")
                .filter(|v| !v.is_null())
                .or_else(|| params.get("usage"));
            if let Some(used) = codex_used_tokens(usage) {
                let context_window = turn
                    .get("model_context_window")
                    .or_else(|| params.get("model_context_window"))
                    .and_then(Value::as_u64);
                ctx.report_usage(ContextUsage {
                    used_tokens: used,
                    context_window,
                    ..Default::default()
                });
            }
            let status = turn.get("status").and_then(Value::as_str).unwrap_or("");
            if status == "failed" {
                ctx.mark_native_retry_exhausted();
                let mut message = error_message(turn.get("error"));
                if let Some(info) = turn.get("codexErrorInfo").or_else(|| {
                    turn.get("error")
                        .and_then(|error| error.get("codexErrorInfo"))
                }) {
                    message.push_str(&format!("\n\ncodexErrorInfo: {info}"));
                }
                ctx.mark_terminal_failure("codex_terminal", message.clone());
                return Some(TurnEnd::Failed(message));
            }
            if status == "inProgress" {
                return None;
            }
            return Some(TurnEnd::Done {
                interrupted: status == "interrupted",
            });
        }
        _ => {}
    }
    None
}

fn append_delta(ctx: &mut TurnCtx, params: &Value, make: impl FnOnce(String) -> WirePart) {
    let (Some(item_id), Some(delta)) = (
        params.get("itemId").and_then(Value::as_str),
        params.get("delta").and_then(Value::as_str),
    ) else {
        return;
    };
    if !part_exists(ctx, item_id) {
        ctx.upsert_part(make(item_id.to_string()));
    }
    ctx.append_part_text(item_id, delta);
}

fn part_exists(ctx: &TurnCtx, id: &str) -> bool {
    ctx.assistant.parts.iter().any(|p| p.id == id)
}

fn tool_part(
    id: String,
    tool: &str,
    status: &str,
    input: Option<Value>,
    output: Option<String>,
) -> WirePart {
    WirePart {
        id,
        kind: "tool".into(),
        text: None,
        tool: Some(tool.into()),
        state: Some(WireToolState {
            status: status.into(),
            input,
            output,
            error: None,
            title: None,
        }),
        prompt: None,
        phase: None,
        children: Vec::new(),
        orx: None,
    }
}

fn tool_status(completed: bool, failed: bool) -> &'static str {
    if !completed {
        "running"
    } else if failed {
        "error"
    } else {
        "completed"
    }
}

fn apply_item(ctx: &mut TurnCtx, item: &Value, completed: bool) {
    for part in item_parts(item, completed, &ctx.assistant.parts) {
        if completed
            && part.kind != "prompt"
            && streamed_text_kind(item)
            && part_text_is_empty(&part)
            && part_exists(ctx, &part.id)
        {
            continue;
        }
        upsert_preserving_children(&mut ctx.assistant.parts, part);
    }
}

async fn reconcile_turn_items(
    ctx: &mut TurnCtx,
    client: &CodexClient,
    thread_id: &str,
    turn_id: Option<&str>,
) {
    let Some(turn_id) = turn_id else { return };
    let Some(items) = client.read_turn_items(thread_id, turn_id).await else {
        return;
    };
    reconcile_items(&mut ctx.assistant.parts, &items);
}

pub(crate) fn reconcile_interrupted_items(
    session_id: &str,
    message_id: &str,
    items: &[Value],
) -> Option<WireMessage> {
    let store = Store::open().ok()?;
    let stored = store
        .list_chat_messages(session_id)
        .ok()?
        .into_iter()
        .find(|message| message.id == message_id)?;
    let mut message = crate::local::chat::stored_to_wire(&stored);
    reconcile_items(&mut message.parts, items);
    settle_interrupted_parts(&mut message.parts);
    store
        .upsert_chat_message(&StoredChatMessage {
            parts_json: serde_json::to_string(&message.parts).ok()?,
            ..stored
        })
        .ok()?;
    Some(message)
}

fn reconcile_items(parts: &mut Vec<WirePart>, items: &[Value]) {
    let mut claimed: Vec<String> = Vec::new();
    for item in items {
        let completed = item.get("status").and_then(Value::as_str) != Some("inProgress");
        for part in item_parts(item, completed, parts) {
            let id_exists = parts.iter().any(|prior| prior.id == part.id);
            if completed
                && part.kind != "prompt"
                && streamed_text_kind(item)
                && part_text_is_empty(&part)
                && id_exists
            {
                continue;
            }
            // `thread/read` re-mints ids (`item-N`) for content the live stream
            // keyed by its Responses id (`msg_…`/`rs_…`), so an unknown id whose
            // text continues a non-empty same-kind part is that part's item
            // renamed, not new content (OR-181) — adopt the authoritative text in
            // place. An empty part carries no evidence of which item it is.
            if !id_exists && renamable_text_kind(item) {
                if let Some(question) = part.prompt.as_ref() {
                    if let Some(previous) = parts.iter().find(|prior| {
                        !claimed.contains(&prior.id)
                            && prior.prompt.as_ref().is_some_and(|prompt| {
                                prompt.native_id.is_none()
                                    && prompt.question == question.question
                                    && prompt
                                        .options
                                        .iter()
                                        .map(|option| &option.label)
                                        .eq(question.options.iter().map(|option| &option.label))
                            })
                    }) {
                        claimed.push(previous.id.clone());
                        continue;
                    }
                }
                let incoming = part.text.as_deref().unwrap_or("");
                let renamed = parts.iter().position(|prior| {
                    let prior_text = prior.text.as_deref().unwrap_or("");
                    !claimed.contains(&prior.id)
                        && !prior.id.starts_with("plan-item-")
                        && prior.kind == part.kind
                        && !prior_text.is_empty()
                        && incoming.starts_with(prior_text)
                });
                if let Some(i) = renamed {
                    claimed.push(parts[i].id.clone());
                    parts[i].text = part.text;
                    parts[i].phase = part.phase.or(parts[i].phase);
                    continue;
                }
            }
            upsert_preserving_children(parts, part);
        }
    }
}

fn renamable_text_kind(item: &Value) -> bool {
    matches!(
        item.get("type").and_then(Value::as_str),
        Some("agentMessage") | Some("reasoning")
    )
}

fn settle_interrupted_parts(parts: &mut [WirePart]) {
    for part in parts {
        settle_interrupted_parts(&mut part.children);
        if let Some(state) = part.state.as_mut() {
            if state.status == "running" {
                state.status = "interrupted".into();
            }
        }
    }
}

fn streamed_text_kind(item: &Value) -> bool {
    matches!(
        item.get("type").and_then(Value::as_str),
        Some("agentMessage") | Some("reasoning") | Some("plan")
    )
}

fn part_text_is_empty(part: &WirePart) -> bool {
    part.text.as_deref().unwrap_or("").is_empty()
}

fn async_question_answer(prompt: &WirePrompt, answer: &PromptAnswer) -> Result<String> {
    let text = answer.contextualized_answer(answer.plain_answer_text());
    if text.trim().is_empty() {
        return Err(anyhow!("choose an option or enter an answer"));
    }
    Ok(match prompt.question.as_deref() {
        Some(question) => format!("In response to: {question}\n\n{text}"),
        None => text,
    })
}

fn item_parts(item: &Value, completed: bool, prior: &[WirePart]) -> Vec<WirePart> {
    let questions = item.get("questions").and_then(Value::as_array);
    if item.get("type").and_then(Value::as_str) == Some("agentMessage") {
        if let (Some(id), Some(questions)) = (item.get("id").and_then(Value::as_str), questions) {
            let parts: Vec<_> = questions
                .iter()
                .enumerate()
                .filter_map(|(index, question)| {
                    let title = question.get("title").and_then(Value::as_str)?;
                    let part_id = if index == 0 {
                        id.to_string()
                    } else {
                        format!("{id}-question-{index}")
                    };
                    let mut prompt = WirePrompt {
                        kind: "question".into(),
                        question: Some(title.to_string()),
                        options: question
                            .get("options")
                            .and_then(Value::as_array)
                            .into_iter()
                            .flatten()
                            .filter_map(Value::as_str)
                            .map(|label| WireQuestionOption {
                                label: label.to_string(),
                                description: None,
                            })
                            .collect(),
                        ..Default::default()
                    };
                    if let Some(previous) = prior
                        .iter()
                        .find(|part| part.id == part_id)
                        .and_then(|part| part.prompt.as_ref())
                    {
                        prompt = previous.clone();
                    }
                    Some(WirePart::prompt(part_id, prompt))
                })
                .collect();
            if !parts.is_empty() {
                return parts;
            }
        }
    }
    item_to_part(item, completed, prior).into_iter().collect()
}

fn agent_text_part(id: String, item: &Value) -> WirePart {
    let mut part = WirePart::text(id, item.get("text").and_then(Value::as_str).unwrap_or(""));
    part.phase = item
        .get("phase")
        .and_then(|phase| MessagePhase::deserialize(phase).ok());
    part
}

fn item_to_part(item: &Value, completed: bool, prior: &[WirePart]) -> Option<WirePart> {
    let id = item.get("id").and_then(Value::as_str).map(str::to_string)?;
    match item.get("type").and_then(Value::as_str) {
        Some("agentMessage") => Some(agent_text_part(id, item)),
        Some("reasoning") => {
            let text = reasoning_text(item);
            Some(WirePart::reasoning(id, &text))
        }
        Some("commandExecution") => {
            let failed = completed
                && (!matches!(
                    item.get("status").and_then(Value::as_str),
                    Some("completed")
                ) || item
                    .get("exitCode")
                    .and_then(Value::as_i64)
                    .is_some_and(|c| c != 0));
            let output = item
                .get("aggregatedOutput")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| {
                    prior
                        .iter()
                        .find(|p| p.id == id)
                        .and_then(|p| p.state.as_ref())
                        .and_then(|s| s.output.clone())
                });
            let mut input = serde_json::json!({
                "command": item.get("command").map(command_string).unwrap_or_default(),
            });
            if let Some(argv) = item.get("command").and_then(command_argv) {
                input["commandArgv"] = serde_json::json!(argv);
            }
            if let Some(cwd) = item.get("cwd").and_then(Value::as_str) {
                input["cwd"] = Value::String(cwd.to_string());
            }
            if let Some(prior_input) = prior
                .iter()
                .find(|part| part.id == id)
                .and_then(|part| part.state.as_ref())
                .and_then(|state| state.input.as_ref())
            {
                for key in [
                    "runTargetIds",
                    "runTargetIdsAuthoritative",
                    "experimentTargetIds",
                    "experimentTargetIdsAuthoritative",
                    "targetIds",
                ] {
                    if let Some(value) = prior_input.get(key) {
                        input[key] = value.clone();
                    }
                }
            }
            Some(tool_part(
                id,
                "bash",
                tool_status(completed, failed),
                Some(input),
                output,
            ))
        }
        Some("fileChange") => {
            let failed = completed
                && !matches!(
                    item.get("status").and_then(Value::as_str),
                    Some("completed")
                );
            let input = item
                .get("changes")
                .cloned()
                .map(|c| serde_json::json!({ "changes": c }));
            Some(tool_part(
                id,
                "edit",
                tool_status(completed, failed),
                input,
                None,
            ))
        }
        Some("plan") => {
            let text = item.get("text").and_then(Value::as_str).unwrap_or("");
            Some(WirePart::text(plan_part_id(&id), text))
        }
        Some("webSearch") => {
            let query = item.get("query").and_then(Value::as_str).unwrap_or("");
            let mut input = item
                .get("action")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            if !query.is_empty() || !input.contains_key("query") {
                input.insert("query".into(), Value::String(query.to_string()));
            }
            Some(tool_part(
                id,
                "WebSearch",
                tool_status(completed, false),
                Some(Value::Object(input)),
                None,
            ))
        }
        Some("mcpToolCall") => {
            let status = item.get("status").and_then(Value::as_str);
            let failed = completed && status != Some("completed");
            let server = item.get("server").and_then(Value::as_str).unwrap_or("");
            let tool = item.get("tool").and_then(Value::as_str).unwrap_or("");
            let name = if server.is_empty() && tool.is_empty() {
                "mcp".to_string()
            } else {
                format!("{server}:{tool}")
            };
            let input = serde_json::json!({
                "arguments": item.get("arguments").cloned().unwrap_or(Value::Null),
            });
            let output = if failed {
                item.get("error").map(value_to_pretty)
            } else if completed {
                item.get("result").map(value_to_pretty)
            } else {
                None
            };
            Some(tool_part(
                id,
                &name,
                tool_status(completed, failed),
                Some(input),
                output,
            ))
        }
        Some("dynamicToolCall") => {
            let status = item.get("status").and_then(Value::as_str);
            let success = item.get("success").and_then(Value::as_bool);
            let failed = completed && (status != Some("completed") || success == Some(false));
            let tool = item.get("tool").and_then(Value::as_str).unwrap_or("tool");
            let name = match item.get("namespace").and_then(Value::as_str) {
                Some(ns) if !ns.is_empty() => format!("{ns}:{tool}"),
                _ => tool.to_string(),
            };
            let input = serde_json::json!({
                "arguments": item.get("arguments").cloned().unwrap_or(Value::Null),
            });
            let output = item.get("contentItems").map(value_to_pretty);
            Some(tool_part(
                id,
                &name,
                tool_status(completed, failed),
                Some(input),
                output,
            ))
        }
        Some("collabAgentToolCall") | Some("subAgentActivity") => {
            Some(subagent_spawn_part(&id, item, completed))
        }
        Some("userMessage") | Some("hookPrompt") => None,
        other => {
            let tool = other.unwrap_or("item");
            let status = item.get("status").and_then(Value::as_str);
            let failed = status == Some("failed");
            let input = item
                .as_object()
                .map(|obj| {
                    let mut map = obj.clone();
                    map.remove("id");
                    map.remove("type");
                    map
                })
                .filter(|m| !m.is_empty())
                .map(Value::Object);
            Some(tool_part(
                id,
                tool,
                tool_status(completed, failed),
                input,
                None,
            ))
        }
    }
}

fn subagent_thread_ids(item: &Value) -> Vec<String> {
    if let Some(arr) = item.get("receiverThreadIds").and_then(Value::as_array) {
        return arr
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect();
    }
    item.get("agentThreadId")
        .and_then(Value::as_str)
        .map(|t| vec![t.to_string()])
        .unwrap_or_default()
}

fn subagent_spawn_part(id: &str, item: &Value, completed: bool) -> WirePart {
    let status = item.get("status").and_then(Value::as_str);
    let failed = status == Some("failed");
    let running = status == Some("inProgress")
        || (!completed && status.is_none() && item.get("kind").is_none());
    let wire_status = if running {
        "running"
    } else if failed {
        "error"
    } else {
        "completed"
    };
    let mut input = serde_json::Map::new();
    input.insert(
        "agentThreadIds".into(),
        serde_json::json!(subagent_thread_ids(item)),
    );
    for key in ["tool", "prompt", "kind"] {
        if let Some(v) = item.get(key) {
            input.insert(key.into(), v.clone());
        }
    }
    let nickname = item
        .get("receiverAgents")
        .and_then(Value::as_array)
        .and_then(|agents| agents.first())
        .and_then(|agent| {
            agent
                .get("agentNickname")
                .or_else(|| agent.get("agentRole"))
                .and_then(Value::as_str)
        })
        .or_else(|| {
            item.get("agentPath")
                .and_then(Value::as_str)
                .and_then(|path| path.rsplit('/').next())
                .filter(|name| !name.is_empty() && *name != "root")
        });
    if let Some(nickname) = nickname {
        input.insert("nickname".into(), nickname.into());
    }
    tool_part(
        id.to_string(),
        "subagent",
        wire_status,
        Some(Value::Object(input)),
        None,
    )
}

async fn finish_completed_turn(
    ctx: &mut TurnCtx,
    client: &CodexClient,
    thread_id: &str,
    plan_card_wanted: bool,
    state: &mut AppTurnState,
    offset: u64,
) -> Result<()> {
    sweep_open_requests(ctx, client, &mut state.open_requests).await;
    reconcile_turn_items(ctx, client, thread_id, state.turn_id.as_deref()).await;
    settle_running_subagents(&mut ctx.assistant.parts);
    if plan_card_wanted {
        if let Some(part) = plan_card(&ctx.assistant.parts, &ctx.assistant.id) {
            ctx.upsert_part(part);
        }
    }
    state.finished = true;
    ctx.flush_at(client.keeper(), offset, state)?;
    client.saved_through(offset)
}

const DRAIN_QUIET_SETTLE: Duration = Duration::from_secs(180);

fn turn_phase_quiet(parent_done: bool) -> Duration {
    if parent_done {
        DRAIN_QUIET_SETTLE
    } else {
        TURN_WATCHDOG
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct SubThread {
    spawn_part_id: String,
    live: bool,
}

enum EventScope {
    Parent,
    SubAgent(String),
    Stale,
}

fn classify_event_thread(
    parent_turn: Option<&str>,
    sub_threads: &HashMap<String, SubThread>,
    params: &Value,
) -> EventScope {
    if !event_turn_mismatch(parent_turn, params) {
        return EventScope::Parent;
    }
    match params.get("threadId").and_then(Value::as_str) {
        Some(tid) if sub_threads.contains_key(tid) => EventScope::SubAgent(tid.to_string()),
        _ => EventScope::Stale,
    }
}

fn apply_sub_notification(
    bucket: &mut Vec<WirePart>,
    tid: &str,
    method: &str,
    params: &Value,
) -> Vec<DiscoveredSubThread> {
    let mut discovered = Vec::new();
    match method {
        "item/started" | "item/completed" => {
            if let Some(item) = params.get("item") {
                let completed = method == "item/completed";
                let mut scoped_item = item.clone();
                if let Some(id) = item.get("id").and_then(Value::as_str) {
                    scoped_item["id"] = Value::String(namespaced_part_id(tid, id));
                }
                for part in item_parts(&scoped_item, completed, bucket) {
                    if part.tool.as_deref() == Some("subagent") {
                        for gtid in subagent_thread_ids(item) {
                            discovered.push(DiscoveredSubThread {
                                thread_id: gtid,
                                spawn_part_id: part.id.clone(),
                                arms: item_arms_thread(item),
                            });
                        }
                    }
                    let completed_streamed = completed
                        && part.kind != "prompt"
                        && streamed_text_kind(item)
                        && part_text_is_empty(&part);
                    if completed_streamed && bucket.iter().any(|p| p.id == part.id) {
                    } else {
                        upsert_preserving_children(bucket, part);
                    }
                }
            }
        }
        "item/agentMessage/delta" => {
            append_delta_into(bucket, tid, params, |id| WirePart::text(id, ""));
        }
        "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => {
            append_delta_into(bucket, tid, params, |id| WirePart::reasoning(id, ""));
        }
        "item/commandExecution/outputDelta" => {
            if let (Some(item_id), Some(delta)) = (
                params.get("itemId").and_then(Value::as_str),
                params.get("delta").and_then(Value::as_str),
            ) {
                let pid = namespaced_part_id(tid, item_id);
                if !bucket.iter().any(|p| p.id == pid) {
                    bucket.push(tool_part(
                        pid.clone(),
                        "bash",
                        "running",
                        Some(serde_json::json!({ "command": "" })),
                        None,
                    ));
                }
                if let Some(part) = bucket.iter_mut().find(|p| p.id == pid) {
                    if let Some(state) = part.state.as_mut() {
                        state.output.get_or_insert_with(String::new).push_str(delta);
                    }
                }
            }
        }
        _ => {}
    }
    discovered
}

fn namespaced_part_id(thread_id: &str, item_id: &str) -> String {
    format!("{thread_id}:{item_id}")
}

fn register_sub_threads_from(
    parent_thread: &str,
    method: &str,
    params: &Value,
    sub_threads: &mut HashMap<String, SubThread>,
) {
    if method != "item/started" && method != "item/completed" {
        return;
    }
    let Some(item) = params.get("item") else {
        return;
    };
    if !matches!(
        item.get("type").and_then(Value::as_str),
        Some("collabAgentToolCall") | Some("subAgentActivity")
    ) {
        return;
    }
    let Some(spawn_id) = item.get("id").and_then(Value::as_str) else {
        return;
    };
    for tid in subagent_thread_ids(item) {
        // NEVER the parent's own thread: a handoff/interaction item can
        // reference it, and registering it would add a "sub-agent" that can
        // never retire — the post-parent drain would wait on it forever.
        if tid == parent_thread {
            continue;
        }
        register_sub_thread(
            sub_threads,
            tid,
            spawn_id.to_string(),
            item_arms_thread(item),
        );
    }
}

struct DiscoveredSubThread {
    thread_id: String,
    spawn_part_id: String,
    arms: bool,
}

fn register_sub_thread(
    sub_threads: &mut HashMap<String, SubThread>,
    thread_id: String,
    spawn_part_id: String,
    arms: bool,
) {
    let live = arms || sub_threads.get(&thread_id).is_some_and(|s| s.live);
    sub_threads.insert(
        thread_id,
        SubThread {
            spawn_part_id,
            live,
        },
    );
}

fn item_arms_thread(item: &Value) -> bool {
    match item.get("type").and_then(Value::as_str) {
        Some("collabAgentToolCall") => matches!(
            item.get("tool").and_then(Value::as_str),
            Some("spawnAgent") | Some("sendInput") | Some("resumeAgent")
        ),
        Some("subAgentActivity") => item.get("kind").and_then(Value::as_str) == Some("started"),
        _ => false,
    }
}

fn route_sub_event(
    ctx: &mut TurnCtx,
    sub_threads: &mut HashMap<String, SubThread>,
    parent_thread: &str,
    tid: &str,
    method: &str,
    params: &Value,
) {
    let Some(spawn_part_id) = sub_threads.get(tid).map(|s| s.spawn_part_id.clone()) else {
        return;
    };
    if method == "turn/started" {
        if let Some(sub) = sub_threads.get_mut(tid) {
            sub.live = true;
        }
    }
    if method == "turn/completed" {
        if let Some(sub) = sub_threads.get_mut(tid) {
            sub.live = false;
        }
        if let Some(part) = find_part_mut(&mut ctx.assistant.parts, &spawn_part_id) {
            let interrupted = params
                .get("turn")
                .and_then(|t| t.get("status"))
                .and_then(Value::as_str)
                == Some("failed");
            if let Some(state) = part.state.as_mut() {
                if state.status == "running" {
                    state.status = if interrupted { "error" } else { "completed" }.into();
                }
            }
        }
        return;
    }
    let live = sub_threads.get(tid).is_some_and(|s| s.live);
    let Some(spawn_part) = find_part_mut(&mut ctx.assistant.parts, &spawn_part_id) else {
        return;
    };
    if live {
        if let Some(state) = spawn_part.state.as_mut() {
            if state.status == "completed" {
                state.status = "running".into();
            }
        }
    }
    let discovered = apply_sub_notification(&mut spawn_part.children, tid, method, params);
    for found in discovered {
        if found.thread_id == parent_thread {
            continue;
        }
        register_sub_thread(
            sub_threads,
            found.thread_id,
            found.spawn_part_id,
            found.arms,
        );
    }
}

fn settle_running_subagents(parts: &mut [WirePart]) {
    for part in parts.iter_mut() {
        if part.tool.as_deref() == Some("subagent") {
            if let Some(state) = part.state.as_mut() {
                if state.status == "running" {
                    state.status = "completed".into();
                }
            }
        }
        settle_running_subagents(&mut part.children);
    }
}

fn append_delta_into(
    bucket: &mut Vec<WirePart>,
    tid: &str,
    params: &Value,
    make: impl FnOnce(String) -> WirePart,
) {
    let (Some(item_id), Some(delta)) = (
        params.get("itemId").and_then(Value::as_str),
        params.get("delta").and_then(Value::as_str),
    ) else {
        return;
    };
    let pid = namespaced_part_id(tid, item_id);
    if !bucket.iter().any(|p| p.id == pid) {
        bucket.push(make(pid.clone()));
    }
    if let Some(part) = bucket.iter_mut().find(|p| p.id == pid) {
        part.text.get_or_insert_with(String::new).push_str(delta);
    }
}

fn value_to_pretty(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_else(|_| other.to_string()),
    }
}

fn plan_part_id(item_id: &str) -> String {
    format!("plan-item-{item_id}")
}

fn reasoning_text(item: &Value) -> String {
    let join = |key: &str| {
        item.get(key)
            .and_then(Value::as_array)
            .map(|parts| {
                parts
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("\n\n")
            })
            .unwrap_or_default()
    };
    let content = join("content");
    if content.is_empty() {
        join("summary")
    } else {
        content
    }
}

fn error_message(error: Option<&Value>) -> String {
    error
        .and_then(|e| {
            e.get("message")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| e.as_str().map(str::to_string))
        })
        .unwrap_or_else(|| "codex reported an error".to_string())
}

fn append_native_recovery_context(ctx: &TurnCtx, setup: &mut Value) -> Result<()> {
    let Some(recovery) = super::native_recovery_context(ctx, "Codex thread")? else {
        return Ok(());
    };
    let instructions = setup
        .get("developerInstructions")
        .and_then(Value::as_str)
        .unwrap_or_default();
    setup["developerInstructions"] = Value::String(format!("{instructions}\n\n{recovery}"));
    Ok(())
}

async fn ensure_codex_pre_accept(
    ctx: &mut TurnCtx,
    native_store: NativeStore,
) -> Result<Arc<CodexClient>> {
    loop {
        let ensure = ctx
            .host
            .codex
            .ensure(&ctx.session_id, native_store, ctx.profile.as_deref());
        let result = match ctx.orx_retry_remaining() {
            Some(remaining) => tokio::time::timeout(remaining, ensure)
                .await
                .map_err(|_| anyhow!("Codex setup exceeded the ORX retry budget"))?,
            None => ensure.await,
        };
        match result {
            Ok(client) => {
                ctx.clear_retry_status();
                return Ok(client);
            }
            Err(error) => {
                ctx.host.codex.kill_session(&ctx.session_id).await;
                let detail = error.to_string();
                let retryable = !["JSON-RPC -32600", "JSON-RPC -32601", "JSON-RPC -32602"]
                    .iter()
                    .any(|code| detail.contains(code));
                let retry = retryable.then(|| ctx.schedule_orx_retry(None)).flatten();
                let Some((retry_number, delay)) = retry else {
                    ctx.mark_setup_failure("codex_setup", &error);
                    return Err(error);
                };
                eprintln!(
                    "orx up: Codex setup for turn {} failed, retrying: {error:#}",
                    ctx.turn_id
                );
                ctx.show_retry_status(
                    "orx",
                    "Restarting Codex app-server",
                    retry_number as i64 + 1,
                    Some(ORX_MAX_ATTEMPTS as i64),
                    Some(crate::store::now_ms() + delay.as_millis() as i64),
                );
                tokio::time::sleep(delay).await;
            }
        }
    }
}

async fn codex_playbook(
    project: &crate::local::model::LocalProject,
    session_id: &str,
) -> Result<(PathBuf, String)> {
    let project = project.clone();
    let session_id = session_id.to_string();
    let (repo, playbook) = tokio::task::spawn_blocking(move || {
        ensure_playbook(&project, &session_id, Codex.session_skills_dir())
    })
    .await
    .map_err(|e| anyhow!("playbook task failed: {e}"))??;
    let playbook_md = std::fs::read_to_string(&playbook).unwrap_or_default();
    Ok((repo, playbook_md))
}

fn add_orx_server(config: &mut Value, session_id: &str, up_port: Option<u16>) {
    let Some(server) =
        up_port.and_then(|port| crate::local::chat::delegation::mcp_server(session_id, port).ok())
    else {
        return;
    };
    let env: serde_json::Map<String, Value> = server
        .env
        .iter()
        .map(|(name, value)| (name.to_string(), Value::String(value.clone())))
        .collect();
    config["mcp_servers"]["orx"] = serde_json::json!({
        "command": server.command,
        "args": server.args,
        "env": env,
        "default_tools_approval_mode": "approve",
        "tool_timeout_sec": crate::local::chat::delegation::TOOL_TIMEOUT_SECONDS as f64,
    });
    config["features"] = serde_json::json!({"multi_agent": false, "multi_agent_v2": false});
}

fn codex_thread_setup(
    repo: &Path,
    playbook_md: &str,
    permission_mode: Option<PermissionMode>,
    auto_review_supported: bool,
    model: Option<&str>,
    service_tier: Option<&str>,
    config: &Value,
) -> Result<Value> {
    let (sandbox_mode, approval_policy, approvals_reviewer) =
        codex_policies(permission_mode, auto_review_supported);
    let mut setup = serde_json::json!({
        "cwd": repo.to_string_lossy(),
        "sandbox": sandbox_mode,
        "approvalPolicy": approval_policy,
        "approvalsReviewer": approvals_reviewer,
        "developerInstructions": playbook_md,
        "config":{"mcp_servers":crate::local::codex::alphaxiv_config(&config["config"]["mcp_servers"])?},
    });
    if let Some(service_tier) = service_tier {
        setup["serviceTier"] = Value::String(service_tier.to_string());
    }
    if let Some(model) = model {
        setup["model"] = Value::String(model.to_string());
    }
    Ok(setup)
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct AppTurnState {
    turn_id: Option<String>,
    open_requests: HashMap<String, (Value, ServerReqKind)>,
    sub_threads: HashMap<String, SubThread>,
    parent_done: bool,
    finished: bool,
}

async fn run_turn_app_server(ctx: &mut TurnCtx) -> Result<()> {
    let (client, thread_id, mut turn_id, mut rx, _route, mut state, mut offset) =
        if let Some(resume) = &ctx.resume {
            let client = ctx
                .host
                .codex
                .resume_client(&ctx.session_id, &resume.keep_id)
                .await
                .ok_or_else(|| anyhow!("Codex resumed session has no adopted client"))?;
            let state: AppTurnState = serde_json::from_value(resume.state.clone())?;
            let thread_id = client
                .resumed_thread()
                .ok_or_else(|| anyhow!("Codex resumed session has no thread"))?;
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            let route = client.register_turn(tx);
            let turn_id = state.turn_id.clone().or_else(|| client.active_turn());
            if turn_id.is_none() && !client.awaiting_turn_start() {
                ctx.mark_delivery(DeliveryState::NotSent);
                return Err(anyhow!(
                    "Codex turn was not sent before the server restarted. Retry the message."
                ));
            }
            (client, thread_id, turn_id, rx, route, state, resume.offset)
        } else {
            ctx.host.resolve_stale_prompts(&ctx.session_id, true)?;
            let (repo, playbook_md) = codex_playbook(&ctx.project, &ctx.session_id).await?;

            let native_session = match ctx.native_session_id.as_deref() {
                Some(id) => codex_native_session(id, ctx.profile.is_some()).await?,
                None => None,
            };
            let preferred_store = native_session
                .as_ref()
                .map(|session| session.store)
                .unwrap_or(NativeStore::Isolated);
            let mut client = ensure_codex_pre_accept(ctx, preferred_store).await?;
            let config_client = client.clone();
            let mut config = match codex_turn_config(&client, &repo).await {
                Err(_) if ctx.permission_mode == Some(PermissionMode::Bypass) => Value::Null,
                config => config?,
            };
            let auto_review_supported = config_supports_auto_review(&config)
                && super::detect::api_key("OPENAI_BASE_URL").is_none();
            let (_, approval_policy, approvals_reviewer) =
                codex_policies(ctx.permission_mode, auto_review_supported);

            let mut thread_setup = codex_thread_setup(
                &repo,
                &playbook_md,
                ctx.permission_mode,
                auto_review_supported,
                ctx.model.as_deref(),
                ctx.service_tier.as_deref(),
                &config,
            )?;
            add_orx_server(
                &mut thread_setup["config"],
                &ctx.session_id,
                ctx.host.up_port(),
            );
            if ctx.reset_codex_model {
                append_native_recovery_context(ctx, &mut thread_setup)?;
                ctx.native_session_id = None;
            }
            let thread_id = match (ctx.native_session_id.clone(), native_session.as_ref()) {
                (Some(id), _) if client.resumed_thread().as_deref() == Some(id.as_str()) => id,
                (Some(_), None) => {
                    append_native_recovery_context(ctx, &mut thread_setup)?;
                    start_thread(ctx, &client, thread_setup).await?
                }
                (Some(id), Some(session)) => {
                    let mut params = thread_setup.clone();
                    params["threadId"] = Value::String(id.clone());
                    params["path"] = Value::String(session.path.to_string_lossy().into_owned());
                    let (resume_client, resumed) =
                        codex_resume_thread(ctx, client.clone(), params).await?;
                    client = resume_client;
                    match resumed {
                        Ok(resumed) => {
                            client.set_thread_model(resumed.get("model").and_then(Value::as_str));
                            client.set_resumed_thread(&id);
                            id
                        }
                        Err(err) => {
                            if codex_native_session(&id, ctx.profile.is_some())
                                .await?
                                .is_some()
                            {
                                ctx.mark_terminal_failure("json_rpc", err.to_string());
                                return Err(anyhow!("codex thread/resume failed: {err}"));
                            }
                            if client.native_store() != NativeStore::Isolated {
                                ctx.host.codex.kill_session(&ctx.session_id).await;
                                client =
                                    ensure_codex_pre_accept(ctx, NativeStore::Isolated).await?;
                            }
                            append_native_recovery_context(ctx, &mut thread_setup)?;
                            start_thread(ctx, &client, thread_setup).await?
                        }
                    }
                }
                (None, _) => start_thread(ctx, &client, thread_setup).await?,
            };

            if ctx.permission_mode != Some(PermissionMode::Bypass)
                && !Arc::ptr_eq(&client, &config_client)
            {
                config = codex_turn_config(&client, &repo).await?;
            }

            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            let _route = client.register_turn(tx);

            let mut turn_params = serde_json::json!({
                "threadId": thread_id,
                "input": [{ "type": "text", "text": ctx.text }],
                "approvalPolicy": approval_policy,
                "approvalsReviewer": approvals_reviewer,
                "sandboxPolicy": sandbox_policy_json(ctx.permission_mode, &repo, &config).await?,
            });
            if let Some(service_tier) = &ctx.service_tier {
                turn_params["serviceTier"] = Value::String(service_tier.clone());
            }
            if let Some(model) = &ctx.model {
                turn_params["model"] = Value::String(model.clone());
            }
            let effort = codex_reasoning(ctx.reasoning_level.as_deref());
            if let Some(effort) = effort {
                turn_params["effort"] = Value::String(effort.to_string());
            }

            let plan_turn = ctx.plan_mode;
            let mask_mode = collaboration_mask_mode(
                plan_turn,
                ctx.plan_reset_pending,
                client.last_collab_mode(),
            );
            let mut applied_mask_mode = None;
            if let Some(mode) = mask_mode {
                let collab_model = ctx.model.clone().or_else(|| client.thread_model());
                match collab_model {
                    Some(model) => {
                        turn_params["collaborationMode"] =
                            collaboration_mode_json(mode, &model, effort);
                        client.set_last_collab_mode(mode);
                        applied_mask_mode = Some(mode);
                    }
                    None if plan_turn => {
                        return Err(anyhow!(
                            "codex did not report a model — cannot enter plan mode"
                        ));
                    }
                    None => {
                        eprintln!(
                        "orx up: codex reported no model — skipping the plan-mode un-stick mask"
                    );
                    }
                }
            }

            client.preparing_turn()?;
            ctx.flush_at(
                client.keeper(),
                client.checkpoint_offset(),
                &AppTurnState::default(),
            )?;
            let started =
                codex_pre_accept_request(ctx, &client, "turn/start", turn_params, true).await?;
            if applied_mask_mode == Some("default") && ctx.plan_reset_pending {
                Store::open()?.clear_chat_session_plan_reset(&ctx.session_id)?;
                ctx.plan_reset_pending = false;
            }
            let turn_id = started
                .get("turn")
                .and_then(|t| t.get("id"))
                .and_then(Value::as_str)
                .map(str::to_string);
            if turn_id.is_some() {
                ctx.mark_delivery(DeliveryState::Accepted);
            } else {
                ctx.mark_delivery(DeliveryState::Unknown);
                return Err(anyhow!("codex turn/start returned no turn id"));
            }
            // Arm the native interrupt now rather than on `turn/started` — an
            // interrupt landing before that notification would otherwise no-op.
            if let Some(turn_id) = turn_id.as_deref() {
                client.set_active_turn(turn_id);
            }

            let state = AppTurnState {
                turn_id: turn_id.clone(),
                ..Default::default()
            };
            let offset = client.checkpoint_offset();
            (client, thread_id, turn_id, rx, _route, state, offset)
        };
    let plan_turn = ctx.plan_mode;
    ctx.flush_at(client.keeper(), offset, &state)?;
    client.saved_through(offset)?;
    if state.finished {
        return Ok(());
    }
    if state.parent_done {
        ctx.steering = None;
        ctx.host.release_steers(&ctx.session_id);
    }
    let mut deadline = tokio::time::Instant::now() + TURN_WATCHDOG;
    loop {
        let waited = {
            let flush_due = ctx.flush_due();
            let steering = &mut ctx.steering;
            let event = async {
                if state.open_requests.is_empty() {
                    tokio::time::timeout_at(deadline, rx.recv()).await
                } else {
                    Ok(rx.recv().await)
                }
            };
            let can_steer = turn_id.is_some() && !state.parent_done;
            tokio::select! {
                event = event => Waited::Event(event),
                steer = async {
                    if can_steer {
                        super::next_steer(steering).await
                    } else {
                        std::future::pending().await
                    }
                } => Waited::Steer(steer),
                _ = flush_due => Waited::Flush,
            }
        };
        let event = match waited {
            Waited::Flush => {
                ctx.flush_at(client.keeper(), offset, &state)?;
                client.saved_through(offset)?;
                continue;
            }
            Waited::Steer(steer) => {
                steer_turn(
                    ctx,
                    &client,
                    &thread_id,
                    turn_id.as_deref(),
                    steer,
                    &state,
                    offset,
                )
                .await?;
                continue;
            }
            Waited::Event(Ok(event)) => {
                deadline = tokio::time::Instant::now() + turn_phase_quiet(state.parent_done);
                event
            }
            Waited::Event(Err(_)) if state.parent_done => {
                let stuck: Vec<&str> = state
                    .sub_threads
                    .iter()
                    .filter(|(_, s)| s.live)
                    .map(|(tid, _)| tid.as_str())
                    .collect();
                eprintln!(
                    "orx up: codex sub-agent drain settled after {}s of silence \
                     (threads without a terminal event: {stuck:?})",
                    DRAIN_QUIET_SETTLE.as_secs()
                );
                finish_completed_turn(ctx, &client, &thread_id, plan_turn, &mut state, offset)
                    .await?;
                return Ok(());
            }
            Waited::Event(Err(_)) => {
                client.interrupt_active_turn().await;
                let message = format!(
                    "codex produced no output for {} minutes — turn interrupted",
                    TURN_WATCHDOG.as_secs() / 60
                );
                ctx.mark_terminal_failure("codex_watchdog", message.clone());
                ctx.push_error(message);
                settle_running_subagents(&mut ctx.assistant.parts);
                state.finished = true;
                ctx.flush_at(client.keeper(), offset, &state)?;
                client.saved_through(offset)?;
                return Ok(());
            }
        };
        let Some(event) = event else {
            settle_running_subagents(&mut ctx.assistant.parts);
            ctx.flush_at(client.keeper(), offset, &state)?;
            client.saved_through(offset)?;
            return Err(anyhow!("codex app-server event stream ended mid-turn"));
        };
        let event = match event {
            TurnEvent::At { offset: end, event } => {
                offset = end;
                *event
            }
            event => event,
        };
        let server_request = matches!(&event, TurnEvent::Request { .. });
        match event {
            TurnEvent::At { .. } => unreachable!("nested Codex event offset"),
            TurnEvent::StartResult(result) => {
                let started = result
                    .map_err(|error| anyhow!("Codex turn/start failed after restart: {error}"))?;
                if turn_id.is_none() {
                    turn_id = started
                        .pointer("/turn/id")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    state.turn_id = turn_id.clone();
                    ctx.mark_delivery(DeliveryState::Accepted);
                }
            }

            TurnEvent::Notification { method, params } => {
                if turn_id.is_none()
                    && params.get("threadId").and_then(Value::as_str) == Some(&thread_id)
                    && method == "turn/started"
                {
                    turn_id = event_turn_id(&params).map(str::to_string);
                    state.turn_id = turn_id.clone();
                }
                let scope = classify_event_thread(turn_id.as_deref(), &state.sub_threads, &params);
                if matches!(scope, EventScope::Stale) || method == "turn/completed" {
                    record_unowned(client.session_id(), client.turn_models(), &method, &params);
                }
                match scope {
                    EventScope::Stale => continue,
                    EventScope::SubAgent(tid) => {
                        capture_token_notification(ctx, client.turn_models(), &method, &params);
                        route_sub_event(
                            ctx,
                            &mut state.sub_threads,
                            &thread_id,
                            &tid,
                            &method,
                            &params,
                        );
                        ctx.maybe_flush_at(client.keeper(), offset, &state);
                        if state.parent_done && !state.sub_threads.values().any(|s| s.live) {
                            finish_completed_turn(
                                ctx, &client, &thread_id, plan_turn, &mut state, offset,
                            )
                            .await?;
                            return Ok(());
                        }
                        continue;
                    }
                    EventScope::Parent => {}
                }
                capture_token_notification(ctx, client.turn_models(), &method, &params);
                if method == "serverRequest/resolved" {
                    if let Some(request_id) = params.get("requestId") {
                        let part_id = request_part_id(turn_id.as_deref(), request_id);
                        if state.open_requests.remove(&part_id).is_some() {
                            resolve_card(ctx, &part_id);
                            ctx.flush_at(client.keeper(), offset, &state)?;
                            client.saved_through(offset)?;
                        }
                    }
                }
                register_sub_threads_from(&thread_id, &method, &params, &mut state.sub_threads);
                match apply_notification(ctx, &method, &params) {
                    Some(TurnEnd::Done { interrupted }) => {
                        if !interrupted && state.sub_threads.values().any(|s| s.live) {
                            state.parent_done = true;
                            ctx.steering = None;
                            ctx.host.release_steers(&ctx.session_id);
                            deadline =
                                tokio::time::Instant::now() + turn_phase_quiet(state.parent_done);
                            ctx.flush_at(client.keeper(), offset, &state)?;
                            client.saved_through(offset)?;
                            continue;
                        }
                        finish_completed_turn(
                            ctx,
                            &client,
                            &thread_id,
                            plan_turn && !interrupted,
                            &mut state,
                            offset,
                        )
                        .await?;
                        return Ok(());
                    }
                    Some(TurnEnd::Failed(message)) => {
                        sweep_open_requests(ctx, &client, &mut state.open_requests).await;
                        settle_running_subagents(&mut ctx.assistant.parts);
                        if !has_error_part(ctx, &message) {
                            ctx.push_error(message);
                        }
                        state.finished = true;
                        ctx.flush_at(client.keeper(), offset, &state)?;
                        client.saved_through(offset)?;
                        return Ok(());
                    }
                    None => {}
                }
            }
            TurnEvent::Request { id, method, params } => {
                let kind = crate::local::codex::server_req_kind(&method);
                if event_turn_mismatch(turn_id.as_deref(), &params) {
                    settle_request(&client, &id, kind).await;
                } else {
                    match kind {
                        ServerReqKind::Approval | ServerReqKind::McpApproval => {
                            let card = approval_card(turn_id.as_deref(), &method, &id, &params);
                            if let Some((part_id, part)) = card {
                                if matches!(ctx.permission_mode, Some(PermissionMode::Bypass)) {
                                    let _ =
                                        client.respond(&id, client.approval_reply(&id, true)).await;
                                } else {
                                    state.open_requests.insert(part_id, (id, kind));
                                    ctx.upsert_part(part);
                                    ctx.flush_at(client.keeper(), offset, &state)?;
                                    client.saved_through(offset)?;
                                }
                            } else {
                                let _ = client.respond_decline(&id).await;
                            }
                        }
                        ServerReqKind::UserInput => {
                            if crate::local::swarm::is_swarm_member_session(&ctx.session_id)? {
                                let mut answers = serde_json::Map::new();
                                if let Some(questions) =
                                    params.get("questions").and_then(Value::as_array)
                                {
                                    for q in questions {
                                        if let Some(qid) = q.get("id") {
                                            answers.insert(
                                                json_key(qid),
                                                serde_json::json!({
                                                    "answers": [crate::local::swarm::SWARM_MEMBER_NO_BLOCKING_QUESTION]
                                                }),
                                            );
                                        }
                                    }
                                }
                                client
                                    .respond(&id, serde_json::json!({ "answers": answers }))
                                    .await?;
                            } else {
                                match user_input_card(turn_id.as_deref(), &id, &params) {
                                    Some((part_id, part)) => {
                                        state.open_requests.insert(part_id, (id, kind));
                                        ctx.upsert_part(part);
                                        ctx.flush_at(client.keeper(), offset, &state)?;
                                        client.saved_through(offset)?;
                                    }
                                    None => {
                                        let _ = client
                                            .respond(&id, serde_json::json!({ "answers": {} }))
                                            .await;
                                    }
                                }
                            }
                        }
                        ServerReqKind::Other => {
                            let _ = client.respond_method_unsupported(&id).await;
                        }
                    }
                }
            }
            TurnEvent::Closed => {
                for part_id in std::mem::take(&mut state.open_requests).into_keys() {
                    resolve_card(ctx, &part_id);
                }
                settle_running_subagents(&mut ctx.assistant.parts);
                ctx.flush_at(client.keeper(), offset, &state)?;
                client.saved_through(offset)?;
                return Err(anyhow!(
                    "codex app-server exited mid-turn; see {}",
                    crate::store::data_dir().join("agent-codex.log").display()
                ));
            }
        }
        if server_request {
            ctx.flush_at(client.keeper(), offset, &state)?;
            client.saved_through(offset)?;
        } else {
            ctx.maybe_flush_at(client.keeper(), offset, &state);
        }
    }
}

async fn sweep_open_requests(
    ctx: &mut TurnCtx,
    client: &CodexClient,
    open: &mut HashMap<String, (Value, ServerReqKind)>,
) {
    for (part_id, (rpc_id, kind)) in open.drain() {
        resolve_card(ctx, &part_id);
        settle_request(client, &rpc_id, kind).await;
    }
}

async fn settle_request(client: &CodexClient, id: &Value, kind: ServerReqKind) {
    match kind {
        ServerReqKind::Approval | ServerReqKind::McpApproval => {
            let _ = client.respond_decline(id).await;
        }
        ServerReqKind::UserInput => {
            let _ = client
                .respond(id, serde_json::json!({ "answers": {} }))
                .await;
        }
        ServerReqKind::Other => {
            let _ = client.respond_method_unsupported(id).await;
        }
    }
}

fn event_turn_mismatch(expected: Option<&str>, params: &Value) -> bool {
    let Some(expected) = expected else {
        return false;
    };
    event_turn_id(params).is_some_and(|t| t != expected)
}

fn event_turn_id(params: &Value) -> Option<&str> {
    params.get("turnId").and_then(Value::as_str).or_else(|| {
        params
            .get("turn")
            .and_then(|t| t.get("id"))
            .and_then(Value::as_str)
    })
}

/// The WirePart id of a server-request card (approval OR question), a pure
/// function of (turn, request id) — shared by `approval_card`, `user_input_card`,
/// and the `serverRequest/resolved` reconciliation so none needs a reverse
/// lookup. Turn-scoped because codex request ids restart at 0 per child process:
/// without the scope, a stale card from a previous child generation would
/// collide with a live one. (The turn-entry `resolve_stale_prompts` sweep is the
/// primary defense; this makes ids honest too.)
fn request_part_id(turn: Option<&str>, id: &Value) -> String {
    format!("appr-{}-{id}", turn.unwrap_or("t"))
}

fn approval_card(
    turn: Option<&str>,
    method: &str,
    id: &Value,
    params: &Value,
) -> Option<(String, WirePart)> {
    let (tool, input) = if method == "mcpServer/elicitation/request" {
        if params
            .pointer("/_meta/codex_approval_kind")
            .and_then(Value::as_str)
            != Some("mcp_tool_call")
            || !params
                .pointer("/requestedSchema/properties")
                .and_then(Value::as_object)?
                .is_empty()
        {
            return None;
        }
        let server = params["serverName"].as_str()?;
        let name = params["message"].as_str()?.split('"').nth(1)?;
        (
            format!("{server}:{name}"),
            params
                .pointer("/_meta/tool_params")
                .cloned()
                .unwrap_or_else(|| serde_json::json!({})),
        )
    } else {
        let tool = match method {
            "item/commandExecution/requestApproval" => "bash",
            "item/fileChange/requestApproval" => "edit",
            _ => return None,
        };
        let mut input = serde_json::Map::new();
        for key in ["command", "cwd", "reason", "grantRoot"] {
            if let Some(v) = params.get(key).filter(|v| !v.is_null()) {
                input.insert(key.to_string(), v.clone());
            }
        }
        (tool.to_owned(), Value::Object(input))
    };
    let part_id = request_part_id(turn, id);
    let prompt = WirePrompt {
        kind: "permission".into(),
        tool: Some(tool),
        tool_input: Some(input),
        native_id: Some(id.to_string()),
        ..Default::default()
    };
    Some((part_id.clone(), WirePart::prompt(part_id, prompt)))
}

fn user_input_card(turn: Option<&str>, id: &Value, params: &Value) -> Option<(String, WirePart)> {
    let questions = params.get("questions").and_then(Value::as_array)?;
    let all_ids: Vec<Value> = questions
        .iter()
        .filter_map(|q| q.get("id").cloned())
        .collect();
    let q = questions
        .iter()
        .find(|q| !q.get("isSecret").and_then(Value::as_bool).unwrap_or(false))?;
    let answered_id = q.get("id").cloned()?;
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
    let part_id = request_part_id(turn, id);
    let prompt = WirePrompt {
        kind: "question".into(),
        question: q
            .get("question")
            .and_then(Value::as_str)
            .map(str::to_string),
        header: q.get("header").and_then(Value::as_str).map(str::to_string),
        options,
        multi_select: false,
        native_id: Some(id.to_string()),
        tool_input: Some(serde_json::json!({
            "questionIds": all_ids,
            "answeredId": answered_id,
        })),
        ..Default::default()
    };
    Some((part_id.clone(), WirePart::prompt(part_id, prompt)))
}

fn user_input_reply(prompt: &WirePrompt, answer: &PromptAnswer) -> Result<Value> {
    if !answer.approve {
        return Ok(serde_json::json!({ "answers": {} }));
    }
    let note = answer.note.as_deref().filter(|s| !s.trim().is_empty());
    let mut selected: Vec<String> = if !answer.answers.is_empty() {
        let noted = note.map(|note| format!("user_note: {note}"));
        answer.answers.iter().cloned().chain(noted).collect()
    } else if let Some(note) = note {
        vec![note.to_string()]
    } else if !answer.annotations.is_empty() {
        Vec::new()
    } else {
        return Err(anyhow!("select an option (or type an answer) to reply"));
    };
    if !answer.annotations.is_empty() {
        selected = vec![answer.contextualized_answer(answer.plain_answer_text())];
    }
    let tool_input = prompt.tool_input.as_ref();
    let answered_id = tool_input
        .and_then(|t| t.get("answeredId"))
        .cloned()
        .ok_or_else(|| anyhow!("codex question card has no answer id"))?;
    let mut answers = serde_json::Map::new();
    answers.insert(
        json_key(&answered_id),
        serde_json::json!({ "answers": selected }),
    );
    if let Some(ids) = tool_input
        .and_then(|t| t.get("questionIds"))
        .and_then(Value::as_array)
    {
        for qid in ids {
            let key = json_key(qid);
            answers
                .entry(key)
                .or_insert_with(|| serde_json::json!({ "answers": [] }));
        }
    }
    Ok(serde_json::json!({ "answers": Value::Object(answers) }))
}

fn json_key(id: &Value) -> String {
    id.as_str()
        .map(str::to_string)
        .unwrap_or_else(|| id.to_string())
}

fn plan_card(parts: &[WirePart], assistant_id: &str) -> Option<WirePart> {
    let plan_text = parts
        .iter()
        .find(|p| p.id.starts_with("plan-item-"))
        .and_then(|p| p.text.as_deref())
        .filter(|t| !t.trim().is_empty());
    let card = if let Some(text) = plan_text {
        WirePrompt {
            kind: "plan".into(),
            plan: Some(text.to_string()),
            synthesized: false,
            ..Default::default()
        }
    } else {
        let last_text = parts
            .iter()
            .rev()
            .find(|p| p.kind == "text" && p.text.as_deref().is_some_and(|t| !t.trim().is_empty()))
            .and_then(|p| p.text.as_deref())?;
        let errored = parts.iter().any(|p| {
            p.state
                .as_ref()
                .is_some_and(|s| s.status == "error" && s.error.is_some())
        });
        if !should_synthesize_plan(true, false, errored, last_text) {
            return None;
        }
        WirePrompt {
            kind: "plan".into(),
            plan: Some(last_text.to_string()),
            synthesized: true,
            ..Default::default()
        }
    };
    Some(WirePart::prompt(format!("plan-synth-{assistant_id}"), card))
}

fn resolve_card(ctx: &mut TurnCtx, part_id: &str) {
    if let Some(part) = ctx.assistant.parts.iter_mut().find(|p| p.id == part_id) {
        if let Some(prompt) = part.prompt.as_mut() {
            prompt.resolved = true;
        }
    }
}

fn has_error_part(ctx: &TurnCtx, message: &str) -> bool {
    ctx.assistant.parts.iter().any(|p| {
        p.state
            .as_ref()
            .is_some_and(|s| s.status == "error" && s.error.as_deref() == Some(message))
    })
}

fn retry_after(error: &JsonRpcError) -> Option<Duration> {
    let data = error.data.as_ref()?;
    data.get("retryAfterMs")
        .and_then(Value::as_u64)
        .map(Duration::from_millis)
        .or_else(|| {
            data.get("retryAfter")
                .and_then(Value::as_u64)
                .map(Duration::from_secs)
        })
}

async fn codex_pre_accept_request(
    ctx: &mut TurnCtx,
    client: &CodexClient,
    method: &str,
    params: Value,
    ambiguous_transport: bool,
) -> Result<Value> {
    loop {
        if ambiguous_transport {
            ctx.persist_delivery(DeliveryState::Unknown)?;
        }
        let request = client.try_request(method, params.clone());
        let result = match ctx.orx_retry_remaining() {
            Some(remaining) => tokio::time::timeout(remaining, request)
                .await
                .map_err(|_| anyhow!("codex {method} exceeded the ORX retry budget"))?,
            None => request.await,
        };
        match result {
            Ok(Ok(value)) => {
                ctx.clear_retry_status();
                return Ok(value);
            }
            Ok(Err(error)) if error.code == -32001 => {
                ctx.mark_delivery(DeliveryState::Rejected);
                let Some((retry_number, delay)) = ctx.schedule_orx_retry(retry_after(&error))
                else {
                    ctx.mark_terminal_failure("server_overloaded", error.to_string());
                    return Err(anyhow!("codex {method} failed: {error}"));
                };
                let next_retry_at = crate::store::now_ms() + delay.as_millis() as i64;
                ctx.show_retry_status(
                    "orx",
                    "Codex app-server is overloaded",
                    retry_number as i64 + 1,
                    Some(ORX_MAX_ATTEMPTS as i64),
                    Some(next_retry_at),
                );
                tokio::time::sleep(delay).await;
            }
            Ok(Err(error)) => {
                ctx.mark_delivery(DeliveryState::Rejected);
                ctx.mark_terminal_failure("json_rpc", error.to_string());
                return Err(anyhow!("codex {method} failed: {error}"));
            }
            Err(error) => {
                ctx.mark_delivery(if ambiguous_transport {
                    DeliveryState::Unknown
                } else {
                    DeliveryState::NotSent
                });
                return Err(error);
            }
        }
    }
}

async fn codex_resume_thread(
    ctx: &mut TurnCtx,
    mut client: Arc<CodexClient>,
    params: Value,
) -> Result<(Arc<CodexClient>, std::result::Result<Value, JsonRpcError>)> {
    loop {
        let request = client.try_request("thread/resume", params.clone());
        let result = match ctx.orx_retry_remaining() {
            Some(remaining) => tokio::time::timeout(remaining, request)
                .await
                .map_err(|_| anyhow!("codex thread/resume exceeded the ORX retry budget"))?,
            None => request.await,
        };
        match result {
            Ok(Ok(value)) => {
                ctx.clear_retry_status();
                return Ok((client, Ok(value)));
            }
            Ok(Err(error)) if error.code == -32001 => {
                ctx.mark_delivery(DeliveryState::Rejected);
                let Some((retry_number, delay)) = ctx.schedule_orx_retry(retry_after(&error))
                else {
                    ctx.mark_terminal_failure("server_overloaded", error.to_string());
                    return Err(anyhow!("codex thread/resume failed: {error}"));
                };
                ctx.show_retry_status(
                    "orx",
                    "Codex app-server is overloaded",
                    retry_number as i64 + 1,
                    Some(ORX_MAX_ATTEMPTS as i64),
                    Some(crate::store::now_ms() + delay.as_millis() as i64),
                );
                tokio::time::sleep(delay).await;
            }
            Ok(Err(error)) => {
                ctx.mark_delivery(DeliveryState::Rejected);
                return Ok((client, Err(error)));
            }
            Err(error) => {
                let Some((retry_number, delay)) = ctx.schedule_orx_retry(None) else {
                    ctx.mark_delivery(DeliveryState::NotSent);
                    ctx.mark_terminal_failure("codex_resume", error.to_string());
                    return Err(error);
                };
                eprintln!(
                    "orx up: resuming the Codex thread for turn {} failed, retrying: {error:#}",
                    ctx.turn_id
                );
                ctx.show_retry_status(
                    "orx",
                    "Reconnecting to Codex",
                    retry_number as i64 + 1,
                    Some(ORX_MAX_ATTEMPTS as i64),
                    Some(crate::store::now_ms() + delay.as_millis() as i64),
                );
                ctx.host.codex.kill_session(&ctx.session_id).await;
                tokio::time::sleep(delay).await;
                let native_store = client.native_store();
                client = ensure_codex_pre_accept(ctx, native_store).await?;
            }
        }
    }
}

const STEER_TIMEOUT: Duration = Duration::from_secs(5);

async fn steer_turn(
    ctx: &mut TurnCtx,
    client: &CodexClient,
    thread_id: &str,
    turn_id: Option<&str>,
    steer: SteerMessage,
    state: &AppTurnState,
    offset: u64,
) -> Result<()> {
    let Some(turn_id) = turn_id else {
        ctx.host.release_steer(&ctx.session_id, &steer.id);
        return Ok(());
    };
    if !ctx.host.steer_pending(&ctx.session_id, &steer.id) {
        return Ok(());
    }
    let answered = client
        .try_request_with_timeout(
            "turn/steer",
            serde_json::json!({
                "threadId": thread_id,
                "input": [{ "type": "text", "text": steer.text }],
                "expectedTurnId": turn_id,
            }),
            STEER_TIMEOUT,
        )
        .await;
    match answered {
        Ok(Ok(_)) => ctx.record_steer(&steer),
        Ok(Err(_)) => {
            ctx.host.release_steer(&ctx.session_id, &steer.id);
            return Ok(());
        }
        Err(error) => {
            ctx.record_steer(&steer);
            ctx.push_error(format!(
                "codex did not confirm the steering message ({error})"
            ));
        }
    }
    ctx.flush_at(client.keeper(), offset, state)?;
    client.saved_through(offset)?;
    Ok(())
}

async fn start_thread(ctx: &mut TurnCtx, client: &CodexClient, params: Value) -> Result<String> {
    let result = codex_pre_accept_request(ctx, client, "thread/start", params, false).await?;
    let thread_id = result
        .get("thread")
        .and_then(|t| t.get("id"))
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("thread/start returned no thread id"))?
        .to_string();
    client.set_thread_model(result.get("model").and_then(Value::as_str));
    ctx.set_native_session_id(&thread_id);
    client.set_resumed_thread(&thread_id);
    Ok(thread_id)
}

/// The workspace's git dir (`git rev-parse --git-common-dir`), canonicalized.
/// Codex's `workspace-write` sandbox denies every git metadata write: it marks
/// each writable root's `.git` read-only, and a *worktree's* real metadata
/// (refs, objects, `FETCH_HEAD` under `.git/worktrees/<id>/`) lives in the
/// parent clone, outside the workspace entirely — orx session repos are always
/// worktrees of the hub clone. Interactively both denials escalate to approval
/// prompts; `codex exec` has none, so `git fetch`/`commit` just dies with
/// "Operation not permitted". Declaring the common dir as an explicit writable
/// root fixes both shapes — an explicit root beats the built-in `.git`
/// protection (verified against codex-cli 0.144 via `codex sandbox`, plain
/// clone and worktree). Canonicalized because codex requires absolute roots
/// and seatbelt matches real paths (`/var` vs `/private/var`).
async fn shared_git_dir(workspace: &Path) -> Option<PathBuf> {
    let out = Command::from(crate::local::git::git_command())
        .args(["rev-parse", "--git-common-dir"])
        .current_dir(workspace)
        .stdin(Stdio::null())
        .output()
        .await
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let line = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if line.is_empty() {
        return None;
    }
    absolute_git_dir(workspace, Path::new(&line))
}

fn absolute_git_dir(workspace: &Path, dir: &Path) -> Option<PathBuf> {
    crate::paths::canonicalize(workspace.join(dir)).ok()
}

pub(crate) fn ensure_orx_data_dir() -> Option<PathBuf> {
    let dir = crate::store::data_dir();
    std::fs::create_dir_all(&dir).ok()?;
    crate::paths::canonicalize(&dir).ok()
}

fn ensure_orx_lifecycle_lock_dir() -> Result<PathBuf> {
    ensure_orx_lifecycle_lock_dir_in(&crate::config::config_dir())
}

fn ensure_orx_lifecycle_lock_dir_in(config_dir: &Path) -> Result<PathBuf> {
    let lock = crate::store::open_lifecycle_lock_in(config_dir)?;
    drop(lock);
    let path = crate::store::lifecycle_lock_path_in(config_dir);
    let unavailable = || {
        anyhow!(
            "Codex sandbox cannot access the lifecycle lock: its dedicated directory at {} is unavailable; check config filesystem hard-link support and directory permissions",
            path.display()
        )
    };
    let root = crate::paths::canonicalize(path.parent().ok_or_else(unavailable)?)
        .map_err(|_| unavailable())?;
    let file = crate::paths::canonicalize(&path).map_err(|_| unavailable())?;
    if file.parent() != Some(root.as_path()) {
        return Err(unavailable());
    }
    Ok(root)
}

fn codex_reasoning(level: Option<&str>) -> Option<&str> {
    level.filter(|l| *l != REASONING_DEFAULT_ID)
}

fn command_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(" "),
        _ => String::new(),
    }
}

fn command_argv(v: &Value) -> Option<Vec<String>> {
    let Value::Array(parts) = v else {
        return None;
    };
    if parts.is_empty() {
        return None;
    }
    parts
        .iter()
        .map(|part| part.as_str().map(str::to_string))
        .collect()
}

fn guardian_review_failure(params: &Value) -> Option<String> {
    let review = params.get("review");
    let status = review
        .and_then(|value| value.get("status"))
        .and_then(Value::as_str);
    if matches!(status, Some("inProgress") | Some("approved")) {
        return None;
    }
    if let Some(rationale) = review
        .and_then(|value| value.get("rationale"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return Some(rationale.to_string());
    }
    Some(
        match status {
            Some("denied") => "Automatic approval review denied.",
            Some("timedOut") => "Automatic approval review timed out.",
            Some("aborted") => "Automatic approval review aborted.",
            _ => "Automatic approval review failed.",
        }
        .to_string(),
    )
}

fn codex_sandbox(mode: Option<PermissionMode>) -> Option<&'static str> {
    match mode.unwrap_or(PermissionMode::Auto) {
        PermissionMode::Plan => Some("read-only"),
        PermissionMode::Auto | PermissionMode::AcceptEdits | PermissionMode::Ask => {
            Some("workspace-write")
        }
        PermissionMode::Bypass => None,
    }
}

fn codex_exec_command(bin: &Path, roots: &[PathBuf], native_id: Option<&str>) -> Command {
    let mut cmd = crate::process::tokio_command(bin);
    cmd.arg("exec");
    for root in roots {
        cmd.arg("--add-dir").arg(root);
    }
    // exec resume inherits parent options, but does not accept --add-dir itself.
    if let Some(native_id) = native_id {
        cmd.args(["resume", native_id]);
    }
    cmd
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct ExecState {
    counter: usize,
    open_text: Option<String>,
    open_reasoning: Option<String>,
}

async fn run_turn_exec(ctx: &mut TurnCtx) -> Result<()> {
    let (mut child, mut state, mut offset) = if let Some(resume) = &ctx.resume {
        (
            crate::keep::attach(&resume.keep_id).await?,
            serde_json::from_value::<ExecState>(resume.state.clone())?,
            resume.offset,
        )
    } else {
        let bin = find_codex_required()?;
        let project = ctx.project.clone();
        let session_id = ctx.session_id.clone();
        let skills_dir = Codex.session_skills_dir();
        let (repo, playbook) =
            tokio::task::spawn_blocking(move || ensure_playbook(&project, &session_id, skills_dir))
                .await
                .map_err(|e| anyhow!("playbook task failed: {e}"))??;

        let native_session = match ctx.native_session_id.as_deref() {
            Some(id) => codex_native_session(id, ctx.profile.is_some()).await?,
            None => None,
        };
        let native_store = native_session
            .as_ref()
            .map(|session| session.store)
            .unwrap_or(NativeStore::Isolated);
        let profile = ctx.profile.clone();
        let codex_home = tokio::task::spawn_blocking(move || match profile {
            Some(id) => crate::local::agent_profiles::prepare(&id, "codex"),
            None => native_store::prepare_codex(native_store),
        })
        .await
        .map_err(|error| anyhow!("Codex config preparation failed: {error}"))??;
        let policy = if ctx.plan_mode {
            Some("read-only")
        } else {
            codex_sandbox(ctx.permission_mode)
        };
        let data_dir = (policy == Some("workspace-write"))
            .then(ensure_orx_data_dir)
            .flatten();
        let roots: Vec<PathBuf> = if policy == Some("workspace-write") {
            [
                data_dir,
                Some(ensure_orx_lifecycle_lock_dir()?),
                shared_git_dir(&repo).await,
            ]
            .into_iter()
            .flatten()
            .collect()
        } else {
            Vec::new()
        };
        let native_id = ctx
            .native_session_id
            .as_deref()
            .filter(|_| native_session.is_some());
        let mut cmd = codex_exec_command(&bin, &roots, native_id);
        cmd.args(["--json", "--skip-git-repo-check"])
            .current_dir(&repo);
        // Permission mode → sandbox policy. `codex exec` can't prompt, so the
        // sandbox is the approval boundary: non-bypass modes run sandboxed with
        // approvals disabled (nothing to escalate to), `Bypass` drops both.
        //
        // Set the policy via `-c sandbox_mode=` rather than `-s`: the `exec resume`
        // subcommand rejects `-s` ("unexpected argument"), but accepts `-c` on both
        // the fresh and resume paths (verified against codex-cli 0.143), so one form
        // works for the whole session lifecycle.
        match policy {
            Some(policy) => {
                cmd.args([
                    "-c",
                    &format!("sandbox_mode=\"{policy}\""),
                    "-c",
                    "approval_policy=\"never\"",
                ]);
                if policy == "workspace-write" {
                    cmd.args(["-c", "sandbox_workspace_write.network_access=true"]);
                }
            }
            None => {
                cmd.arg("--dangerously-bypass-approvals-and-sandbox");
            }
        }
        if let Some(effort) = codex_reasoning(ctx.reasoning_level.as_deref()) {
            cmd.args(["-c", &format!("model_reasoning_effort=\"{effort}\"")]);
        }
        if let Some(service_tier) = &ctx.service_tier {
            cmd.args(["-c", &format!("service_tier=\"{service_tier}\"")]);
        }
        if let Some(model) = &ctx.model {
            cmd.args(["-m", model]);
        }
        if let Some(override_arg) =
            native_store::codex_sqlite_override(native_store, &codex_home, ctx.profile.is_some())
        {
            cmd.args(["-c", &override_arg]);
        }
        let configured: serde_json::Map<String, Value> = [
            codex_home.join("config.toml"),
            repo.join(".codex").join("config.toml"),
        ]
        .iter()
        .filter_map(|path| {
            std::fs::read_to_string(path)
                .ok()?
                .parse::<toml::Value>()
                .ok()
        })
        .filter_map(|config| serde_json::to_value(config.get("mcp_servers")?).ok())
        .filter_map(|servers| servers.as_object().cloned())
        .flatten()
        .collect();
        let servers = crate::local::codex::alphaxiv_config(&Value::Object(configured))?;
        let servers = toml::Value::try_from(servers)?;
        cmd.args(["-c", &format!("mcp_servers={servers}")]);
        let mut turn_text = legacy_exec_text(&ctx.text, ctx.plan_mode);
        if ctx.native_session_id.is_some() && native_session.is_none() {
            if let Some(recovery) = super::native_recovery_context(ctx, "Codex thread")? {
                turn_text = format!("{recovery}\n\n{turn_text}");
            }
        }
        let prompt = if native_session.is_none() {
            let playbook_md = std::fs::read_to_string(&playbook).unwrap_or_default();
            format!("<system-context>\n{playbook_md}\n</system-context>\n\n{turn_text}")
        } else {
            turn_text
        };
        cmd.arg(prompt);
        prepare_env(&mut cmd);
        cmd.env("CODEX_HOME", codex_home);
        cmd.env("NO_COLOR", "1");
        set_chat_session_env(&mut cmd, &ctx.session_id, "codex", ctx.host.up_port())?;
        ctx.persist_delivery(DeliveryState::Unknown)?;
        let child = crate::keep::spawn(crate::keep::Keep {
            command: cmd.as_std(),
            io: crate::keep::Io::Pipes {
                stderr: Some(crate::store::data_dir().join("agent-codex.log")),
            },
            retain: crate::keep::LOSSLESS,
            owner: crate::keep::Owner::Agent {
                harness: "codex".into(),
                session_id: ctx.session_id.clone(),
                state: serde_json::json!({"per_turn":true}),
            }
            .to_value(),
        })
        .await
        .inspect_err(|_| {
            ctx.mark_delivery(DeliveryState::NotSent);
        })?;
        child.handle().close_stdin();
        (child, ExecState::default(), 0)
    };
    let keeper = child.handle();
    let mut lines = child
        .take_stdout()
        .ok_or_else(|| anyhow!("Codex keeper has no stdout"))?
        .lines();
    lines.skip_to(offset)?;
    ctx.flush_at(&keeper, offset, &state)?;

    loop {
        let line = tokio::select! {
            biased;
            line = lines.next_line() => line?,
            _ = keeper.wait() => break,
            _ = ctx.flush_due() => {
                ctx.flush_at(&keeper, offset, &state)?;
                continue;
            }
        };
        let Some((line, end)) = line else {
            break;
        };
        offset = end;
        let Ok(event) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        apply_exec_event(ctx, &mut state, &event);
        ctx.maybe_flush_at(&keeper, offset, &state);
    }

    let status = keeper.wait().await;
    if status.code != Some(0) {
        return Err(anyhow!(
            "codex exited with {status:?}; see {}",
            crate::store::data_dir().join("agent-codex.log").display()
        ));
    }
    if ctx.plan_mode {
        if let Some(card) = plan_card(&ctx.assistant.parts, &ctx.assistant.id) {
            ctx.upsert_part(card);
        }
        ctx.flush_at(&keeper, offset, &state)?;
    }
    Ok(())
}

fn apply_exec_event(ctx: &mut TurnCtx, state: &mut ExecState, event: &Value) {
    ctx.mark_delivery(DeliveryState::Accepted);
    let msg = event.get("msg").unwrap_or(event);
    let kind = msg.get("type").and_then(Value::as_str).unwrap_or("");

    for key in ["session_id", "thread_id", "conversation_id"] {
        if let Some(sid) = msg
            .get(key)
            .or_else(|| event.get(key))
            .and_then(Value::as_str)
        {
            ctx.set_native_session_id(sid);
        }
    }

    let mut next_id = |prefix: &str| {
        state.counter += 1;
        format!("{prefix}-{}", state.counter)
    };
    match kind {
        "agent_message_delta" => {
            let delta = msg.get("delta").and_then(Value::as_str).unwrap_or("");
            let id = state
                .open_text
                .get_or_insert_with(|| next_id("text"))
                .clone();
            if ctx.assistant.parts.iter().all(|p| p.id != id) {
                ctx.upsert_part(WirePart::text(id.clone(), ""));
            }
            ctx.append_part_text(&id, delta);
        }
        "agent_message" => {
            let text = msg.get("message").and_then(Value::as_str).unwrap_or("");
            let id = state.open_text.take().unwrap_or_else(|| next_id("text"));
            ctx.upsert_part(WirePart::text(id, text));
        }
        "agent_reasoning_delta" => {
            let delta = msg.get("delta").and_then(Value::as_str).unwrap_or("");
            let id = state
                .open_reasoning
                .get_or_insert_with(|| next_id("think"))
                .clone();
            if ctx.assistant.parts.iter().all(|p| p.id != id) {
                ctx.upsert_part(WirePart::reasoning(id.clone(), ""));
            }
            ctx.append_part_text(&id, delta);
        }
        "agent_reasoning" => {
            let text = msg.get("text").and_then(Value::as_str).unwrap_or("");
            let id = state
                .open_reasoning
                .take()
                .unwrap_or_else(|| next_id("think"));
            ctx.upsert_part(WirePart::reasoning(id, text));
        }
        "exec_command_begin" => {
            let id = msg
                .get("call_id")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| next_id("cmd"));
            let command = msg.get("command").map(command_string).unwrap_or_default();
            ctx.upsert_part(WirePart {
                id,
                kind: "tool".into(),
                text: None,
                tool: Some("bash".into()),
                state: Some(WireToolState {
                    status: "running".into(),
                    input: Some(serde_json::json!({ "command": command })),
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
        "exec_command_end" => {
            let call_id = msg.get("call_id").and_then(Value::as_str).unwrap_or("");
            let exit_ok = msg
                .get("exit_code")
                .and_then(Value::as_i64)
                .is_none_or(|c| c == 0);
            let output = msg
                .get("aggregated_output")
                .or_else(|| msg.get("stdout"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if let Some(part) = ctx.assistant.parts.iter_mut().find(|p| p.id == call_id) {
                if let Some(state) = part.state.as_mut() {
                    state.status = if exit_ok { "completed" } else { "error" }.into();
                    state.output = Some(output);
                }
            }
        }
        "error" | "stream_error" | "turn.failed" => {
            let detail = msg
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("codex reported an error")
                .to_string();
            ctx.push_error(detail);
        }
        "item.completed" | "item.updated" => {
            if let Some(item) = msg.get("item") {
                handle_item(ctx, item, &mut next_id);
            }
        }
        "token_count" => {
            let (used, context_window) = token_count_usage(msg.get("info").unwrap_or(&Value::Null));
            if let Some(used) = used {
                ctx.report_usage(ContextUsage {
                    used_tokens: used,
                    context_window,
                    ..Default::default()
                });
            }
        }
        _ => {}
    }
}

async fn codex_native_session(
    native_id: &str,
    profile: bool,
) -> Result<Option<native_store::NativeSessionLocation>> {
    let native_id = native_id.to_string();
    tokio::task::spawn_blocking(move || {
        native_store::codex_session(&native_id).map(|session| {
            session.filter(|location| !profile || location.store == NativeStore::Isolated)
        })
    })
    .await
    .map_err(|error| anyhow!("codex rollout lookup failed: {error}"))?
}

fn legacy_exec_text(text: &str, plan_mode: bool) -> String {
    if !plan_mode {
        return text.to_string();
    }
    format!(
        "<plan-mode>\nInvestigate and produce a complete implementation plan only. Do not modify \
         files or run mutating commands. Ask clarifying questions when needed, then present the \
         plan for approval.\n</plan-mode>\n\n{text}"
    )
}

fn handle_item(ctx: &mut TurnCtx, item: &Value, next_id: &mut impl FnMut(&str) -> String) {
    let id = item
        .get("id")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| next_id("item"));
    match item.get("type").and_then(Value::as_str) {
        Some("agent_message") => {
            ctx.upsert_part(agent_text_part(id, item));
        }
        Some("reasoning") => {
            let text = item.get("text").and_then(Value::as_str).unwrap_or("");
            ctx.upsert_part(WirePart::reasoning(id, text));
        }
        Some("command_execution") => {
            let failed = item.get("status").and_then(Value::as_str) == Some("failed")
                || item
                    .get("exit_code")
                    .and_then(Value::as_i64)
                    .is_some_and(|c| c != 0);
            ctx.upsert_part(WirePart {
                id,
                kind: "tool".into(),
                text: None,
                tool: Some("bash".into()),
                state: Some(WireToolState {
                    status: if failed { "error" } else { "completed" }.into(),
                    input: Some(serde_json::json!({
                        "command": item.get("command").map(command_string).unwrap_or_default(),
                        "cwd": item.get("cwd").and_then(Value::as_str),
                    })),
                    output: item
                        .get("aggregated_output")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    error: None,
                    title: None,
                }),
                prompt: None,
                phase: None,
                children: Vec::new(),
                orx: None,
            });
        }
        _ => {}
    }
}
