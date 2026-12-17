use crate::contract::Report;
use serde_json::Value;

use crate::codex::process::{token_notification, TurnModels};
use crate::shared::Turn;

pub(super) fn capture_token_notification(
    ctx: &mut Turn<'_>,
    models: &TurnModels,
    method: &str,
    params: &Value,
) {
    if let Some(usage) = token_notification(ctx.events.as_ref(), models, method, params) {
        ctx.sink.report(Report::Usage(usage));
    }
}

pub(super) fn codex_used_tokens(usage: Option<&Value>) -> Option<u64> {
    let usage = usage?;
    let field = |name: &str| usage.get(name).and_then(Value::as_u64).unwrap_or(0);
    let total = field("input_tokens") + field("output_tokens");
    (total > 0).then_some(total)
}

pub(super) fn used_up_until(limits: &Value) -> Option<i64> {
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
