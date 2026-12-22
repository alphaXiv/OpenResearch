use super::state::usage_prefix;
use agents_contract::Report;
use serde_json::Value;

use super::state::TurnState;
use agents_contract::transcript::ContextUsage;
use agents_contract::{TokenCounts, UsageSample};
use agents_shared::Turn;

pub(super) fn record_limit(ctx: &mut Turn<'_>, info: &Value) {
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
    let mut resets = ctx.sink.view().usage_resets.clone();
    resets.account = resets.account.max(account);
    resets.model = resets.model.max(model);
    ctx.sink.report(Report::UsageResets(resets));
}

pub(super) fn record_message(ctx: &mut Turn<'_>, message: &Value) {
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
    let id = format!("{}{id}", usage_prefix(ctx));
    ctx.sink.report(Report::Sample(UsageSample {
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
    }));
}

pub(super) fn claude_result_usage_samples(event: &Value) -> Vec<UsageSample> {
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

pub(super) fn claude_used_tokens(usage: Option<&Value>) -> Option<u64> {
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

pub(super) fn claude_cache_ttl_secs(usage: Option<&Value>) -> Option<u64> {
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

pub(super) fn claude_cache_touched(usage: Option<&Value>) -> bool {
    ["cache_creation_input_tokens", "cache_read_input_tokens"]
        .into_iter()
        .any(|key| {
            usage
                .and_then(|u| u.get(key))
                .and_then(Value::as_u64)
                .is_some_and(|tokens| tokens > 0)
        })
}

pub(super) fn report_result_usage(
    ctx: &mut Turn<'_>,
    state: &TurnState,
    event: &Value,
) -> Option<u64> {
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
        .view()
        .context_usage
        .cloned()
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
        ctx.sink.report(Report::Context(ContextUsage {
            used_tokens: used,
            context_window,
            cache_ttl_secs,
            cache_warmed_at,
            ..Default::default()
        }));
    }
    event_used
}
