use agents_contract::SessionNote;
use std::collections::HashMap;

use serde_json::Value;

use agents_contract::{SessionHost, TokenCounts, UsageEvent};

pub(crate) fn codex_native_usage(usage: &Value) -> TokenCounts {
    let field = |name| usage.get(name).and_then(Value::as_u64);
    TokenCounts {
        input_tokens: field("inputTokens"),
        output_tokens: field("outputTokens"),
        cache_read_tokens: field("cachedInputTokens"),
        cache_write_tokens: field("cacheWriteInputTokens"),
        reasoning_tokens: field("reasoningOutputTokens"),
    }
}

pub(crate) type TurnModels = std::sync::Mutex<HashMap<(String, String), String>>;

pub(crate) fn token_notification(
    events: &dyn SessionHost,
    models: &TurnModels,
    method: &str,
    params: &Value,
) -> Option<UsageEvent> {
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
        let model = events
            .models()
            .rerouted(&reroute_key(thread, turn))
            .or_else(|| rollout_turn_model(thread, turn))?;
        models.lock().unwrap().insert(key, model.clone());
        Some(model)
    });
    Some(UsageEvent::Tokens {
        scope: thread.to_string(),
        turn: turn.to_string(),
        model,
        total: codex_native_usage(total),
        last: codex_native_usage(last),
    })
}

pub fn reroute_key(thread: &str, turn: &str) -> String {
    format!("codex-reroute:{thread}:{turn}")
}

pub(super) fn capture_reroute(events: &dyn SessionHost, models: &TurnModels, params: &Value) {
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
    events.notify(SessionNote::Rerouted {
        key: &reroute_key(thread, turn),
        model,
    });
}

pub(crate) fn record_unowned(
    events: &dyn SessionHost,
    models: &TurnModels,
    method: &str,
    params: &Value,
) {
    let Some(usage) = unowned_usage(events, models, method, params) else {
        return;
    };
    if let Err(error) = events.idle_usage(&[usage]) {
        eprintln!("orx up: could not record codex sub-agent usage: {error}");
    }
}

pub(super) fn unowned_usage(
    events: &dyn SessionHost,
    models: &TurnModels,
    method: &str,
    params: &Value,
) -> Option<UsageEvent> {
    if method == "turn/completed" {
        let thread = params.get("threadId").and_then(Value::as_str)?;
        let turn = event_turn_id(params)?;
        let outcome = match params.pointer("/turn/status").and_then(Value::as_str) {
            Some("completed") => "done",
            Some("interrupted") => "cancelled",
            Some("failed") => "failed",
            _ => return None,
        };
        return Some(UsageEvent::TurnEnded {
            scope: thread.to_string(),
            turn: turn.to_string(),
            outcome,
        });
    }
    token_notification(events, models, method, params)
}

pub fn running_turn_attribution(
    thread: &str,
) -> Option<(agents_contract::Harness, String, Option<String>)> {
    let rollout = std::fs::read_to_string(super::home::codex_session(thread).ok()??.path).ok()?;
    let (turn, model) = running_turn(&rollout)?;
    Some((
        agents_contract::Harness::Codex,
        reroute_key(thread, &turn),
        model,
    ))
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
    let rollout = std::fs::read_to_string(super::home::codex_session(thread).ok()??.path).ok()?;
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

pub(crate) fn event_turn_id(params: &Value) -> Option<&str> {
    params.get("turnId").and_then(Value::as_str).or_else(|| {
        params
            .get("turn")
            .and_then(|t| t.get("id"))
            .and_then(Value::as_str)
    })
}
