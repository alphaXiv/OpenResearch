use agents_contract::Report;
use std::collections::HashSet;

use serde_json::Value;

use agents_contract::{TokenCounts, UsageSample};
use agents_shared::Turn;

fn opencode_native_usage(tokens: &Value) -> TokenCounts {
    let field = |name| tokens.get(name).and_then(Value::as_u64);
    let cache_read_tokens = tokens.pointer("/cache/read").and_then(Value::as_u64);
    let cache_write_tokens = tokens.pointer("/cache/write").and_then(Value::as_u64);
    let reasoning_tokens = field("reasoning");
    TokenCounts {
        input_tokens: field("input").and_then(|input| {
            input
                .checked_add(cache_read_tokens?)
                .and_then(|n| n.checked_add(cache_write_tokens?))
        }),
        output_tokens: field("output").and_then(|output| output.checked_add(reasoning_tokens?)),
        cache_read_tokens,
        cache_write_tokens,
        reasoning_tokens,
    }
}

fn opencode_cost(value: &Value) -> Option<f64> {
    value.get("cost").and_then(Value::as_f64)
}

pub(super) fn opencode_used_tokens(tokens: Option<&Value>) -> Option<u64> {
    let tokens = tokens?;
    let field = |v: &Value, name: &str| v.get(name).and_then(Value::as_u64).unwrap_or(0);
    let cache = tokens.get("cache").unwrap_or(&Value::Null);
    let total = field(tokens, "input")
        + field(tokens, "output")
        + field(tokens, "reasoning")
        + field(cache, "read")
        + field(cache, "write");
    (total > 0).then_some(total)
}

pub(super) fn record_message_usage(
    ctx: &mut Turn<'_>,
    message: &Value,
    recorded: &mut HashSet<String>,
) {
    let Some(id) = message["id"].as_str() else {
        return;
    };
    let completed = message
        .pointer("/time/completed")
        .is_some_and(|time| !time.is_null());
    let ran = completed
        || message
            .pointer("/time/streamed")
            .is_some_and(|time| !time.is_null())
        || message["content"]
            .as_array()
            .is_some_and(|content| !content.is_empty());
    if !ran || !recorded.insert(format!("{id}:{completed}")) {
        return;
    }
    ctx.sink.report(Report::Sample(UsageSample {
        id: id.to_string(),
        model: message
            .pointer("/model/id")
            .and_then(Value::as_str)
            .map(str::to_owned),
        provider: message
            .pointer("/model/providerID")
            .and_then(Value::as_str)
            .map(str::to_owned),
        tokens: message
            .get("tokens")
            .filter(|_| completed)
            .map(opencode_native_usage)
            .unwrap_or_default(),
        cost_usd: opencode_cost(message).filter(|_| completed),
    }));
}
