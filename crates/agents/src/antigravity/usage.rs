use serde_json::Value;

use crate::api::SessionEvents;

pub(super) fn turn_model(events: &dyn SessionEvents, started: i64) -> Option<String> {
    let models = events
        .invocation_models(started)
        .inspect_err(|error| {
            eprintln!("orx up: could not read Antigravity's invocation models: {error}")
        })
        .ok()?;
    match models.as_slice() {
        [model] => Some(crate::model_routes::without_variant("antigravity", model).to_string()),
        _ => None,
    }
}

pub(super) fn turn_usage(result: &Value) -> Option<system::usage::TokenUsage> {
    let usage = &result["usage"];
    let cache_read = usage["cachedReadTokens"].as_u64();
    let cache_write = usage["cachedWriteTokens"].as_u64();
    let tokens = system::usage::TokenUsage {
        input_tokens: Some(
            usage["inputTokens"]
                .as_u64()?
                .checked_add(cache_read.unwrap_or(0))?
                .checked_add(cache_write.unwrap_or(0))?,
        ),
        output_tokens: Some(usage["outputTokens"].as_u64()?),
        cache_read_tokens: cache_read,
        cache_write_tokens: cache_write,
        reasoning_tokens: usage["thoughtTokens"].as_u64(),
    };
    (tokens.total()? == usage["totalTokens"].as_u64()? && tokens.validate().is_ok())
        .then_some(tokens)
}

pub fn invocation_sample_id(conversation: &str, step: i64) -> String {
    format!("antigravity:{conversation}:step:{step}")
}
