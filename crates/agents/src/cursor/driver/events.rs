use serde_json::Value;

use crate::contract::{TokenCounts, Write};
use crate::options::title_case;
use crate::transcript::{find_part_mut, WirePart, WireToolState};

use super::state::TurnState;
use super::usage::result_usage;
use crate::shared::Turn;

pub(super) fn apply_event(ctx: &mut Turn<'_>, state: &mut TurnState, event: &Value) -> bool {
    if let Some(sid) = event.get("session_id").and_then(Value::as_str) {
        state.native_session_id = Some(sid.to_string());
    }
    let kind = event.get("type").and_then(Value::as_str);
    if !state.executed && matches!(kind, Some("assistant" | "thinking" | "tool_call")) {
        state.executed = true;
        ctx.record_usage(state.init_model.as_deref(), TokenCounts::default());
    }
    match kind {
        Some("system") if event.get("subtype").and_then(Value::as_str) == Some("init") => {
            state.init_model = event
                .get("model")
                .and_then(Value::as_str)
                .map(str::to_string);
            false
        }
        Some("thinking") => {
            if event.get("subtype").and_then(Value::as_str) == Some("delta") {
                if let Some(text) = event.get("text").and_then(Value::as_str) {
                    let id = match &state.reasoning_part_id {
                        Some(id) => id.clone(),
                        None => {
                            close_text_segment(state);
                            let id = next_text_id(state);
                            ctx.sink
                                .write(Write::Part(WirePart::reasoning(id.clone(), "")));
                            state.reasoning_part_id = Some(id.clone());
                            id
                        }
                    };
                    ctx.sink.write(Write::Text {
                        part_id: &id,
                        delta: text,
                    });
                }
            } else {
                state.reasoning_part_id = None;
            }
            false
        }
        Some("assistant") => {
            state.reasoning_part_id = None;
            apply_assistant(ctx, state, event);
            false
        }
        Some("tool_call") => {
            apply_tool_call(ctx, state, event);
            false
        }
        Some("retry") => {
            if let (Some(id), Some(len)) = (&state.text_part_id, state.text_len_before_delta) {
                if let Some(text) = ctx
                    .sink
                    .parts()
                    .iter()
                    .find(|part| &part.id == id)
                    .and_then(|part| part.text.as_deref())
                    .map(|text| text[..len].to_string())
                {
                    ctx.sink
                        .write(Write::Part(WirePart::text(id.clone(), text)));
                }
            }
            close_text_segment(state);
            false
        }
        Some("result") => {
            state.saw_result = true;
            let is_error = event
                .get("is_error")
                .and_then(Value::as_bool)
                .unwrap_or(false)
                || event.get("subtype").and_then(Value::as_str) == Some("error");
            if let Some(usage) = result_usage(event, is_error) {
                ctx.record_usage(state.init_model.as_deref(), usage);
            }
            if is_error {
                state.turn_errored = true;
                let detail = event
                    .get("result")
                    .and_then(Value::as_str)
                    .or_else(|| event.get("error").and_then(Value::as_str))
                    .unwrap_or("Cursor reported an error")
                    .to_string();
                ctx.sink.write(Write::Error(detail));
            } else {
                ctx.mark_final_text_tail();
            }
            true
        }
        _ => false,
    }
}

fn apply_assistant(ctx: &mut Turn<'_>, state: &mut TurnState, event: &Value) {
    let text = assistant_text(event);
    if text.is_empty() {
        return;
    }
    // `--stream-partial-output` emits three assistant shapes. Only the delta
    // (timestamp, no model_call_id) is new text; the others duplicate it.
    let has_ts = event.get("timestamp_ms").is_some();
    let has_mc = event.get("model_call_id").is_some();
    if has_mc || (!has_ts && state.streamed_current) {
        if !has_ts {
            close_text_segment(state);
        }
        return;
    }
    if has_ts {
        state.streamed_current = true;
        let id = match state.text_part_id.as_ref() {
            Some(id) => id.clone(),
            None => {
                let id = next_text_id(state);
                state.text_part_id = Some(id.clone());
                id
            }
        };
        if ctx.sink.parts().iter().all(|part| part.id != id) {
            ctx.sink.write(Write::Part(WirePart::text(id.clone(), "")));
        }
        state.text_len_before_delta = ctx
            .sink
            .parts()
            .iter()
            .find(|part| part.id == id)
            .and_then(|part| part.text.as_ref())
            .map(String::len);
        ctx.sink.write(Write::Text {
            part_id: &id,
            delta: &text,
        });
    } else {
        let id = state
            .text_part_id
            .take()
            .unwrap_or_else(|| next_text_id(state));
        ctx.sink.write(Write::Part(WirePart::text(id, &text)));
        close_text_segment(state);
    }
}

fn apply_tool_call(ctx: &mut Turn<'_>, state: &mut TurnState, event: &Value) {
    state.reasoning_part_id = None;
    close_text_segment(state);
    let subtype = event.get("subtype").and_then(Value::as_str).unwrap_or("");
    let call_id = event
        .get("call_id")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| format!("tool-{}", state.text_seq));
    let (name, args, result) = tool_call_parts(event.get("tool_call").unwrap_or(&Value::Null));
    match subtype {
        "started" => {
            ctx.sink.write(Write::Part(WirePart {
                id: call_id,
                kind: "tool".into(),
                text: None,
                tool: Some(name),
                state: Some(WireToolState {
                    status: "running".into(),
                    input: args,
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
        "completed" => {
            let (ok, output) = result
                .as_ref()
                .map(tool_result_text)
                .unwrap_or((true, String::new()));
            if let Some(part) = find_part_mut(ctx.sink.parts(), &call_id) {
                if let Some(part_state) = part.state.as_mut() {
                    part_state.status = if ok { "completed" } else { "error" }.into();
                    if ok {
                        part_state.output = Some(output);
                    } else {
                        part_state.error = Some(output);
                    }
                }
            } else {
                ctx.sink.write(Write::Part(WirePart {
                    id: call_id,
                    kind: "tool".into(),
                    text: None,
                    tool: Some(name),
                    state: Some(WireToolState {
                        status: if ok { "completed" } else { "error" }.into(),
                        input: args,
                        output: ok.then_some(output.clone()),
                        error: (!ok).then_some(output),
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

fn assistant_text(event: &Value) -> String {
    event
        .pointer("/message/content")
        .and_then(Value::as_array)
        .map(|blocks| {
            blocks
                .iter()
                .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
                .filter_map(|block| block.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default()
}

fn tool_call_parts(tool_call: &Value) -> (String, Option<Value>, Option<Value>) {
    if let Some(func) = tool_call.get("function") {
        let name = func
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("tool")
            .to_string();
        let args = func.get("arguments").cloned().and_then(|value| {
            if let Some(raw) = value.as_str() {
                serde_json::from_str(raw).ok()
            } else {
                Some(value)
            }
        });
        return (name, args, func.get("result").cloned());
    }
    if let Some(obj) = tool_call.as_object() {
        for (key, value) in obj {
            if let Some(stem) = key.strip_suffix("ToolCall") {
                return (
                    if stem == "shell" {
                        "Bash".into()
                    } else {
                        title_case(stem)
                    },
                    value.get("args").cloned(),
                    value.get("result").cloned(),
                );
            }
        }
    }
    ("tool".into(), None, None)
}

fn tool_result_text(result: &Value) -> (bool, String) {
    if let Some(success) = result.get("success") {
        if let Some(content) = success.get("content").and_then(Value::as_str) {
            return (true, content.to_string());
        }
        return (true, compact_json(success));
    }
    if let Some(error) = result.get("error") {
        let text = error
            .as_str()
            .map(str::to_string)
            .or_else(|| {
                error
                    .get("message")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .unwrap_or_else(|| compact_json(error));
        return (false, text);
    }
    (true, compact_json(result))
}

fn compact_json(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

fn next_text_id(state: &mut TurnState) -> String {
    state.text_seq += 1;
    format!("text-{}", state.text_seq)
}

fn close_text_segment(state: &mut TurnState) {
    state.text_part_id = None;
    state.streamed_current = false;
    state.text_len_before_delta = None;
}
