use serde_json::Value;

use system::usage::TokenUsage;

fn native_counters(usage: &Value, cache_read: &str, reasoning: Option<u64>) -> Option<TokenUsage> {
    let cache_read = usage[cache_read].as_u64();
    let cache_write = usage["cachedWriteTokens"].as_u64();
    let tokens = TokenUsage {
        input_tokens: Some(
            usage["inputTokens"]
                .as_u64()?
                .checked_add(cache_read.unwrap_or(0))?
                .checked_add(cache_write.unwrap_or(0))?,
        ),
        output_tokens: Some(usage["outputTokens"].as_u64()?),
        cache_read_tokens: cache_read,
        cache_write_tokens: cache_write,
        reasoning_tokens: reasoning,
    };
    (tokens.total()? == usage["totalTokens"].as_u64()? && tokens.validate().is_ok())
        .then_some(tokens)
}

pub(super) fn prompt_token_usage(
    agent: &Value,
    result: &Value,
    restored: bool,
) -> Option<Vec<(Option<String>, TokenUsage, bool)>> {
    let claude = match (agent["name"].as_str()?, agent["version"].as_str()?) {
        ("@agentclientprotocol/codex-acp", "2.6.0") => false,
        ("@agentclientprotocol/claude-agent-acp", "0.101.0") => true,
        _ => return None,
    };
    let usage = &result["usage"];
    let main = native_counters(usage, "cachedReadTokens", usage["thoughtTokens"].as_u64())?;
    if !claude {
        return Some(vec![(None, main, true)]);
    }
    let native = result["_meta"]["quota"]["model_usage"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let rows: Vec<_> = native
        .iter()
        .filter_map(|row| {
            let tokens = native_counters(&row["token_count"], "cachedInputTokens", None)?;
            Some((row["model"].as_str().map(str::to_owned), tokens))
        })
        .collect();
    let covers = |counter: fn(&TokenUsage) -> Option<u64>| {
        rows.iter()
            .try_fold(0u64, |sum, (_, row)| sum.checked_add(counter(row)?))
            >= counter(&main)
    };
    let cover_main = !rows.is_empty()
        && covers(|tokens| tokens.input_tokens)
        && covers(|tokens| tokens.output_tokens)
        && covers(|tokens| tokens.cache_read_tokens)
        && covers(|tokens| tokens.cache_write_tokens);
    if !cover_main {
        return Some(vec![(None, main, false)]);
    }
    let complete = !restored && rows.len() == native.len();
    Some(
        rows.into_iter()
            .map(|(model, tokens)| (model, tokens, complete))
            .collect(),
    )
}

pub(super) fn usage_cost(cost: &Value) -> Option<system::usage::Cost> {
    system::usage::Cost::of(cost["amount"].as_f64()?, cost["currency"].as_str()?)
}
