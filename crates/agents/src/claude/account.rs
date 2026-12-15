use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, BufReader};

use super::config::{configured_model, probe_command, AuthProbe};
use super::CLAUDE_ULTRACODE;
use crate::detect::{nonempty_str, read_json, HarnessInfo, ModelInfo};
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
