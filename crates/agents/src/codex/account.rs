use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, BufReader};

use super::config::{codex_plan_label, find_codex};
use crate::detect::ModelInfo;
use crate::options::OptionChoice;
use crate::usage::{
    remaining_percent, PlanCredits, PlanResets, PlanWindow, Read, ResetCredit, Snapshot, Unanswered,
};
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
    let home = profile
        .map(|id| crate::profiles::prepare(id, "codex"))
        .transpose()?;
    let catalog = codex_model_list(&bin, home.as_deref())
        .await
        .ok_or_else(|| anyhow!("Codex did not list its models"))?;
    let mut lunas: Vec<_> = parse_model_list(&catalog, None)
        .into_iter()
        .filter(|model| {
            crate::model_routes::canonical(&model.id)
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
        let permit = crate::detect::detect_spawn_permit().await;
        if answered.is_closed() {
            return;
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        let mut cmd = system::process::tokio_command(&bin);
        cmd.arg("app-server")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        crate::prepare_env(&mut cmd);
        if let Some(home) = &home {
            cmd.env("CODEX_HOME", home);
        }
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
    codex: &crate::codex::host::CodexHost,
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

pub async fn read_plan(
    codex: &crate::codex::host::CodexHost,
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
    codex: &crate::codex::host::CodexHost,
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
