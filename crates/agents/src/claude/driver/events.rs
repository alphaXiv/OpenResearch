use crate::contract::{Report, SteerFate, Write};
use serde_json::Value;

use super::cards::{plan_prompt, question_prompt};
use super::state::{PendingTask, TurnState};
use super::subagents::{apply_subagent_blocks, normalize_input, subagent_parent};
use super::usage::{
    claude_cache_touched, claude_cache_ttl_secs, claude_result_usage_samples, claude_used_tokens,
    record_limit, record_message, report_result_usage,
};
use crate::claude::process::host::{started_command, steer_uuid};
use crate::shared::Turn;
use crate::transcript::{find_part_mut, ContextUsage, WirePart, WireToolState};

fn result_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|b| b.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

pub(super) fn apply_event(ctx: &mut Turn<'_>, state: &mut TurnState, event: &Value) -> bool {
    let kind = event.get("type").and_then(Value::as_str);
    if matches!(kind, Some("user" | "assistant")) && subagent_parent(event).is_none() {
        if let Some(uuid) = event.get("uuid").and_then(Value::as_str) {
            state.native_message_id = Some(uuid.to_string());
        }
    }
    match kind {
        Some("stream_event") => {
            let parent = subagent_parent(event);
            let inner = event.get("event").unwrap_or(&Value::Null);
            match inner.get("type").and_then(Value::as_str) {
                Some("message_start") => {
                    if let Some(message) = inner.get("message") {
                        record_message(ctx, message);
                    }
                    if let Some(mid) = inner.pointer("/message/id").and_then(Value::as_str) {
                        match parent {
                            Some(p) => {
                                state.sub_stream_mid.insert(p.to_string(), mid.to_string());
                            }
                            None => {
                                ctx.mark_final_text(|_| false);
                                state.stream_mid = Some(mid.to_string());
                            }
                        }
                    }
                }
                Some("message_delta") if parent.is_none() => {
                    if inner.pointer("/delta/stop_reason").and_then(Value::as_str)
                        == Some("end_turn")
                        && state.pending_tasks.is_empty()
                    {
                        mark_stream_final(ctx, state);
                    }
                }
                Some("content_block_delta") => {
                    let mid = match parent {
                        Some(p) => state.sub_stream_mid.get(p).map(String::as_str),
                        None => state.stream_mid.as_deref(),
                    };
                    let (Some(mid), Some(index)) =
                        (mid, inner.get("index").and_then(Value::as_u64))
                    else {
                        return false;
                    };
                    let delta = inner.get("delta").unwrap_or(&Value::Null);
                    let (reasoning, field) = match delta.get("type").and_then(Value::as_str) {
                        Some("text_delta") => (false, "text"),
                        Some("thinking_delta") => (true, "thinking"),
                        _ => return false,
                    };
                    let Some(text) = delta.get(field).and_then(Value::as_str) else {
                        return false;
                    };
                    if text.is_empty() {
                        return false;
                    }
                    state.had_activity = true;
                    match parent {
                        Some(p) => {
                            let id = format!("{p}:{mid}-{index}");
                            ctx.append_child_text(p, &id, text, || {
                                if reasoning {
                                    WirePart::reasoning(id.clone(), "")
                                } else {
                                    WirePart::text(id.clone(), "")
                                }
                            });
                        }
                        None => {
                            let id = format!("{mid}-{index}");
                            if !ctx.sink.parts().iter().any(|p| p.id == id) {
                                ctx.sink.write(Write::Part(if reasoning {
                                    WirePart::reasoning(id.clone(), "")
                                } else {
                                    WirePart::text(id.clone(), "")
                                }));
                            }
                            ctx.sink.write(Write::Text {
                                part_id: &id,
                                delta: text,
                            });
                        }
                    }
                }
                _ => {}
            }
        }
        Some("system") => match event.get("subtype").and_then(Value::as_str) {
            Some("init") => {
                if let Some(sid) = event.get("session_id").and_then(Value::as_str) {
                    state.native_session_id = Some(sid.to_string());
                }
            }
            Some("task_started") => {
                if event.get("task_type").and_then(Value::as_str) == Some("local_agent") {
                    if let Some(id) = event.get("task_id").and_then(Value::as_str) {
                        let tool_use_id = event
                            .get("tool_use_id")
                            .and_then(Value::as_str)
                            .map(str::to_string);
                        state
                            .pending_tasks
                            .insert(id.to_string(), PendingTask { tool_use_id });
                        state.saw_background_task = true;
                    }
                }
            }
            Some("task_notification") => {
                if let Some(id) = event.get("task_id").and_then(Value::as_str) {
                    let task = state.pending_tasks.remove(id);
                    if let Some(part) = task
                        .and_then(|task| task.tool_use_id)
                        .and_then(|tid| find_part_mut(ctx.sink.parts(), &tid))
                    {
                        if let Some(part_state) = part.state.as_mut() {
                            if part_state.status == "running" {
                                let status = event.get("status").and_then(Value::as_str);
                                let ok = status == Some("completed");
                                part_state.status = if ok { "completed" } else { "error" }.into();
                                if !ok {
                                    part_state.error = Some(
                                        event
                                            .get("summary")
                                            .and_then(Value::as_str)
                                            .unwrap_or("The background agent failed")
                                            .to_string(),
                                    );
                                }
                            }
                        }
                    }
                }
            }
            _ => {}
        },
        Some("assistant") => {
            if let Some(message) = event.get("message") {
                record_message(ctx, message);
            }
            if event
                .get("error")
                .or_else(|| event.pointer("/message/error"))
                .and_then(Value::as_str)
                == Some("authentication_failed")
            {
                state.auth_failed = true;
                state.turn_errored = true;
                return false;
            }
            if subagent_parent(event).is_none()
                && event.get("error").and_then(Value::as_str) == Some("rate_limit")
            {
                let detail = event
                    .pointer("/message/content")
                    .and_then(Value::as_array)
                    .map(|blocks| {
                        blocks
                            .iter()
                            .filter_map(|block| block.get("text").and_then(Value::as_str))
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                    .filter(|text| !text.is_empty())
                    .unwrap_or_else(|| "Claude Code usage limit reached".into());
                if matches!(
                    event.get("api_error").and_then(Value::as_str),
                    Some("model_requires_usage_credits" | "long_context_credits_required")
                ) {
                    state.model_limited = true;
                    ctx.sink.report(Report::UsageResets(Default::default()));
                } else if let Some(info) = event.pointer("/api_error_params/rate_limit_info") {
                    record_limit(ctx, info);
                }
                state.usage_limited = true;
                state.turn_errored = true;
                let kind = if state.model_limited {
                    "claude_model_credits"
                } else if ctx.sink.view().usage_resets.model.is_some() {
                    "claude_model_limit"
                } else {
                    "claude_usage_limit"
                };
                ctx.sink.report(Report::Failed {
                    kind,
                    message: detail,
                });
                return false;
            }
            let mid = event
                .pointer("/message/id")
                .and_then(Value::as_str)
                .unwrap_or("m")
                .to_string();
            let blocks = event
                .pointer("/message/content")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let parent = subagent_parent(event).map(str::to_string);
            let offset_key = match parent.as_deref() {
                Some(parent) => format!("{parent}:{mid}"),
                None => mid.clone(),
            };
            let offset = state
                .assistant_blocks_seen
                .get(&offset_key)
                .copied()
                .unwrap_or(0);
            if let Some(parent) = parent.as_deref() {
                apply_subagent_blocks(ctx, parent, &mid, offset, &blocks);
                state
                    .assistant_blocks_seen
                    .insert(offset_key, offset + blocks.len());
                return false;
            }
            for (n, block) in blocks.iter().enumerate() {
                let i = offset + n;
                match block.get("type").and_then(Value::as_str) {
                    Some("text") => {
                        let text = block.get("text").and_then(Value::as_str).unwrap_or("");
                        if !text.trim().is_empty() {
                            state.last_text = text.to_string();
                        }
                        if !text.is_empty() {
                            state.had_activity = true;
                            ctx.sink
                                .write(Write::Part(WirePart::text(format!("{mid}-{i}"), text)));
                        }
                    }
                    Some("thinking") => {
                        // An empty block (encrypted reasoning sends
                        // `thinking: ""` — the content is in `signature`) must
                        // not mint an invisible part that splits tool-run
                        // grouping, nor wipe text the deltas already built.
                        let text = block.get("thinking").and_then(Value::as_str).unwrap_or("");
                        if !text.is_empty() {
                            state.had_activity = true;
                            ctx.sink.write(Write::Part(WirePart::reasoning(
                                format!("{mid}-{i}"),
                                text,
                            )));
                        }
                    }
                    Some("tool_use") => {
                        state.had_activity = true;
                        let id = block
                            .get("id")
                            .and_then(Value::as_str)
                            .map_or_else(|| format!("{mid}-{i}"), str::to_string);
                        let name = block.get("name").and_then(Value::as_str).unwrap_or("");
                        let input = block.get("input");
                        if state.bridge_active && name == "ExitPlanMode" {
                            continue;
                        }
                        if let Some(prompt) = plan_prompt(name, input)
                            .or_else(|| question_prompt(name, input))
                            .filter(|_| !state.bridge_active)
                        {
                            state.saw_prompt = true;
                            ctx.sink.write(Write::Part(WirePart::prompt(id, prompt)));
                        } else {
                            ctx.sink.write(Write::Part(WirePart {
                                id,
                                kind: "tool".into(),
                                text: None,
                                tool: Some(name.to_string()),
                                state: Some(WireToolState {
                                    status: "running".into(),
                                    input: input.map(normalize_input),
                                    output: None,
                                    error: None,
                                    title: None,
                                }),
                                prompt: None,
                                phase: None,
                                children: Vec::new(),
                                orx: None,
                                sent_at: None,
                            }));
                        }
                    }
                    _ => {}
                }
            }
            state
                .assistant_blocks_seen
                .insert(offset_key, offset + blocks.len());
            let usage = event.pointer("/message/usage");
            if let Some(used) = claude_used_tokens(usage) {
                state.had_activity |= used > 0;
                let cache_ttl_secs = claude_cache_ttl_secs(usage);
                let cache_warmed_at =
                    (cache_ttl_secs.is_some() || claude_cache_touched(usage)).then(system::now_ms);
                state.cache_ttl_seen_this_turn |= cache_ttl_secs.is_some();
                state.cache_warmed_this_turn |= cache_warmed_at.is_some();
                ctx.sink.report(Report::Context(ContextUsage {
                    used_tokens: used,
                    context_window: None,
                    cache_ttl_secs,
                    cache_warmed_at,
                    ..Default::default()
                }));
            }
        }
        Some("command_lifecycle") => {
            if let Some(command) = started_command(event) {
                if let Some(steer) = ctx.pending_steer(|steer| steer_uuid(steer) == command) {
                    ctx.sink.steer(SteerFate::Delivered(&steer));
                }
            }
        }
        Some("user") => {
            let parent = subagent_parent(event);
            let blocks = event
                .pointer("/message/content")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            for block in &blocks {
                if block.get("type").and_then(Value::as_str) != Some("tool_result") {
                    continue;
                }
                state.had_activity = true;
                let Some(tool_id) = block.get("tool_use_id").and_then(Value::as_str) else {
                    continue;
                };
                let is_error = block
                    .get("is_error")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let text = block.get("content").map(result_text).unwrap_or_default();
                let part_id = match parent {
                    Some(p) => format!("{p}:{tool_id}"),
                    None => tool_id.to_string(),
                };
                let launch_ack = parent.is_none()
                    && !is_error
                    && state
                        .pending_tasks
                        .values()
                        .any(|task| task.tool_use_id.as_deref() == Some(part_id.as_str()));
                if launch_ack {
                    continue;
                }
                if let Some(part) = find_part_mut(ctx.sink.parts(), &part_id) {
                    if let Some(state) = part.state.as_mut() {
                        state.status = if is_error { "error" } else { "completed" }.into();
                        if is_error {
                            state.error = Some(text);
                        } else {
                            state.output = Some(text);
                        }
                    }
                }
            }
        }
        Some("rate_limit_event") => {
            let info = &event["rate_limit_info"];
            if info["status"] == "rejected" && !state.model_limited {
                record_limit(ctx, info);
            }
            ctx.sink.report(Report::PlanLimitsChanged);
        }
        Some("result") => {
            if let Some(scope) = event.get("session_id").and_then(Value::as_str) {
                let samples = claude_result_usage_samples(event);
                let prefix = ctx.usage_prefix();
                ctx.sink.report(Report::Samples {
                    prefix: &prefix,
                    scope,
                    samples,
                });
            }
            state.saw_result = true;
            if let Some(sid) = event.get("session_id").and_then(Value::as_str) {
                state.native_session_id = Some(sid.to_string());
            }
            // We deliberately do NOT turn `permission_denials` into approve-me
            // cards. Headless has no interactive approval, and of the modes we
            // offer, only Plan produces denials — and those are *expected*
            // (read-only by design). Surfacing an "Allow" that re-ran the turn
            // under bypass would silently defeat plan mode. The model already
            // narrates the block in text; the recourse is approving the plan
            // (the ExitPlanMode card), which leaves plan mode. Auto/Bypass never
            // deny in the first place.
            //
            // A plan pause is NOT a failure: the CLI records the blocked tools
            // in `permission_denials` but still reports `subtype: "success"` /
            // `is_error: false`. So drive the error path off the result status
            // alone — a genuine failure is still surfaced.
            let subtype = event.get("subtype").and_then(Value::as_str).unwrap_or("");
            let is_error = event
                .get("is_error")
                .and_then(Value::as_bool)
                .unwrap_or(subtype != "success");
            if is_error {
                state.turn_errored = true;
                if !state.auth_failed && !state.usage_limited {
                    let detail = event
                        .get("result")
                        .and_then(Value::as_str)
                        .unwrap_or(subtype)
                        .to_string();
                    if is_transient_api_error(event, &detail) {
                        let detail = detail.trim();
                        ctx.sink.parts().retain(|part| {
                            part.kind != "text"
                                || part
                                    .text
                                    .as_deref()
                                    .is_none_or(|text| text.trim() != detail)
                        });
                        let mut part = WirePart::tool(
                            format!("api-error-{}", ctx.sink.parts().len()),
                            "api_error",
                            "error",
                            Some(detail.to_string()),
                        );
                        if let Some(state) = part.state.as_mut() {
                            state.title = Some("Temporary API error".into());
                        }
                        ctx.sink.parts().push(part);
                    } else {
                        ctx.sink.write(Write::Error(format!("claude: {detail}")));
                    }
                }
            }
            state.had_activity |=
                report_result_usage(ctx, state, event).is_some_and(|used| used > 0);
            if !state.pending_tasks.is_empty() {
                return false;
            }
            if !is_error {
                mark_stream_final(ctx, state);
            }
            return true;
        }
        _ => {}
    }
    false
}

fn is_transient_api_error(event: &Value, detail: &str) -> bool {
    let api_failure = event.get("terminal_reason").and_then(Value::as_str) == Some("api_error")
        || detail.trim_start().starts_with("API Error:");
    let detail = detail.to_ascii_lowercase();
    api_failure
        && [
            "connection to the api was lost",
            "connection dropped",
            "enotfound",
            "eai_again",
            "econnreset",
            "etimedout",
            "socket hang up",
        ]
        .iter()
        .any(|marker| detail.contains(marker))
}

fn mark_stream_final(ctx: &mut Turn<'_>, state: &TurnState) {
    if let Some(mid) = state.stream_mid.as_deref() {
        let prefix = format!("{mid}-");
        ctx.mark_final_text(|part| part.id.starts_with(&prefix));
    }
}
