use serde_json::Value;

use agents_contract::TokenCounts;

pub(super) fn result_usage(result: &Value, is_error: bool) -> Option<TokenCounts> {
    result
        .get("usage")
        .map(cursor_native_usage)
        .or_else(|| (!is_error).then(TokenCounts::default))
}

fn cursor_native_usage(usage: &Value) -> TokenCounts {
    let field = |key| usage.get(key).and_then(Value::as_u64);
    TokenCounts {
        input_tokens: field("inputTokens")
            .and_then(|input| input.checked_add(field("cacheReadTokens")?))
            .and_then(|input| input.checked_add(field("cacheWriteTokens")?)),
        output_tokens: field("outputTokens"),
        cache_read_tokens: field("cacheReadTokens"),
        cache_write_tokens: field("cacheWriteTokens"),
        reasoning_tokens: None,
    }
}
