use serde::Deserialize;
use serde_json::Value;

use super::subagents::namespaced_part_id;
use super::turn::{Turn, TurnEnd};
use super::usage::{codex_native_usage, codex_used_tokens};
use crate::api::{
    upsert_preserving_children, ContextUsage, MessagePhase, WirePart, WirePrompt,
    WireQuestionOption, WireToolState,
};
use crate::codex::host::CodexClient;

fn used_up_until(limits: &Value) -> Option<i64> {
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

pub(super) fn apply_notification(
    ctx: &mut Turn<'_>,
    method: &str,
    params: &Value,
) -> Option<TurnEnd> {
    if method != "error" {
        ctx.clear_retry_status();
    }
    match method {
        "account/rateLimits/updated" => {
            if let Some(reset_at) = used_up_until(&params["rateLimits"]) {
                ctx.sink.usage_resets().account = Some(reset_at);
            }
            ctx.sink.plan_limits_changed();
        }
        "thread/tokenUsage/updated" => {
            if let Some(last) = params.pointer("/tokenUsage/last") {
                if let Some(used_tokens) =
                    codex_native_usage(last).total().filter(|total| *total > 0)
                {
                    ctx.report_usage(ContextUsage {
                        used_tokens,
                        context_window: params
                            .pointer("/tokenUsage/modelContextWindow")
                            .and_then(Value::as_u64),
                        ..Default::default()
                    });
                }
            }
        }
        "item/started" | "item/completed" => {
            if let Some(item) = params.get("item") {
                apply_item(ctx, item, method == "item/completed");
            }
        }
        "item/agentMessage/delta" => {
            append_delta(ctx, params, |id| WirePart::text(id, ""));
        }
        "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => {
            append_delta(ctx, params, |id| WirePart::reasoning(id, ""));
        }
        "item/plan/delta" => {
            let plan_delta = |id: String| WirePart::text(id, "");
            if let Some(item_id) = params.get("itemId").and_then(Value::as_str) {
                let part_id = plan_part_id(item_id);
                if !part_exists(ctx, &part_id) {
                    ctx.upsert_part(plan_delta(part_id.clone()));
                }
                if let Some(delta) = params.get("delta").and_then(Value::as_str) {
                    ctx.append_part_text(&part_id, delta);
                }
            }
        }
        "item/commandExecution/outputDelta" => {
            let (Some(item_id), Some(delta)) = (
                params.get("itemId").and_then(Value::as_str),
                params.get("delta").and_then(Value::as_str),
            ) else {
                return None;
            };
            if !part_exists(ctx, item_id) {
                ctx.upsert_part(tool_part(
                    item_id.to_string(),
                    "bash",
                    "running",
                    Some(serde_json::json!({ "command": "" })),
                    None,
                ));
            }
            if let Some(part) = ctx.parts().iter_mut().find(|p| p.id == item_id) {
                if let Some(state) = part.state.as_mut() {
                    let output = state.output.get_or_insert_with(String::new);
                    output.push_str(delta);
                }
            }
        }
        "error" => {
            let will_retry = params
                .get("willRetry")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if will_retry {
                ctx.show_retry_status("native", "Codex CLI is retrying", 1, None, None);
            } else {
                ctx.mark_native_retry_exhausted();
                ctx.clear_retry_status();
                let mut message = error_message(params.get("error"));
                if let Some(info) = params.get("codexErrorInfo").or_else(|| {
                    params
                        .get("error")
                        .and_then(|error| error.get("codexErrorInfo"))
                }) {
                    message.push_str(&format!("\n\ncodexErrorInfo: {info}"));
                }
                ctx.mark_terminal_failure("codex_terminal", message.clone());
                ctx.push_error(message);
            }
        }
        // Codex 0.144 emits this before the typed review event; ignoring it avoids duplicate rows.
        "guardianWarning" => {}
        "item/autoApprovalReview/started" | "item/autoApprovalReview/completed" => {
            if let Some(message) = guardian_review_failure(params) {
                ctx.push_error(message);
            }
        }
        "turn/completed" => {
            let turn = params.get("turn").unwrap_or(&Value::Null);
            let usage = turn
                .get("usage")
                .filter(|v| !v.is_null())
                .or_else(|| params.get("usage"));
            if let Some(used) = codex_used_tokens(usage) {
                let context_window = turn
                    .get("model_context_window")
                    .or_else(|| params.get("model_context_window"))
                    .and_then(Value::as_u64);
                ctx.report_usage(ContextUsage {
                    used_tokens: used,
                    context_window,
                    ..Default::default()
                });
            }
            let status = turn.get("status").and_then(Value::as_str).unwrap_or("");
            if status == "failed" {
                ctx.mark_native_retry_exhausted();
                let mut message = error_message(turn.get("error"));
                if let Some(info) = turn.get("codexErrorInfo").or_else(|| {
                    turn.get("error")
                        .and_then(|error| error.get("codexErrorInfo"))
                }) {
                    message.push_str(&format!("\n\ncodexErrorInfo: {info}"));
                }
                ctx.mark_terminal_failure("codex_terminal", message.clone());
                return Some(TurnEnd::Failed(message));
            }
            if status == "inProgress" {
                return None;
            }
            return Some(TurnEnd::Done {
                interrupted: status == "interrupted",
            });
        }
        _ => {}
    }
    None
}

fn append_delta(ctx: &mut Turn<'_>, params: &Value, make: impl FnOnce(String) -> WirePart) {
    let (Some(item_id), Some(delta)) = (
        params.get("itemId").and_then(Value::as_str),
        params.get("delta").and_then(Value::as_str),
    ) else {
        return;
    };
    if !part_exists(ctx, item_id) {
        ctx.upsert_part(make(item_id.to_string()));
    }
    ctx.append_part_text(item_id, delta);
}

fn part_exists(ctx: &mut Turn<'_>, id: &str) -> bool {
    ctx.parts().iter().any(|p| p.id == id)
}

pub(super) fn tool_part(
    id: String,
    tool: &str,
    status: &str,
    input: Option<Value>,
    output: Option<String>,
) -> WirePart {
    WirePart {
        id,
        kind: "tool".into(),
        text: None,
        tool: Some(tool.into()),
        state: Some(WireToolState {
            status: status.into(),
            input,
            output,
            error: None,
            title: None,
        }),
        prompt: None,
        phase: None,
        children: Vec::new(),
        orx: None,
    }
}

fn tool_status(completed: bool, failed: bool) -> &'static str {
    if !completed {
        "running"
    } else if failed {
        "error"
    } else {
        "completed"
    }
}

fn apply_item(ctx: &mut Turn<'_>, item: &Value, completed: bool) {
    for part in item_parts(item, completed, ctx.parts()) {
        if completed
            && part.kind != "prompt"
            && streamed_text_kind(item)
            && part_text_is_empty(&part)
            && part_exists(ctx, &part.id)
        {
            continue;
        }
        upsert_preserving_children(ctx.parts(), part);
    }
}

pub(super) async fn reconcile_turn_items(
    ctx: &mut Turn<'_>,
    client: &CodexClient,
    thread_id: &str,
    turn_id: Option<&str>,
) {
    let Some(turn_id) = turn_id else { return };
    let Some(items) = client.read_turn_items(thread_id, turn_id).await else {
        return;
    };
    reconcile_items(ctx.parts(), &items);
}

pub(super) fn reconcile_items(parts: &mut Vec<WirePart>, items: &[Value]) {
    let mut claimed: Vec<String> = Vec::new();
    for item in items {
        let completed = item.get("status").and_then(Value::as_str) != Some("inProgress");
        for part in item_parts(item, completed, parts) {
            let id_exists = parts.iter().any(|prior| prior.id == part.id);
            if completed
                && part.kind != "prompt"
                && streamed_text_kind(item)
                && part_text_is_empty(&part)
                && id_exists
            {
                continue;
            }
            // `thread/read` re-mints ids (`item-N`) for content the live stream
            // keyed by its Responses id (`msg_…`/`rs_…`), so an unknown id whose
            // text continues a non-empty same-kind part is that part's item
            // renamed, not new content (OR-181) — adopt the authoritative text in
            // place. An empty part carries no evidence of which item it is.
            if !id_exists && renamable_text_kind(item) {
                if let Some(question) = part.prompt.as_ref() {
                    if let Some(previous) = parts.iter().find(|prior| {
                        !claimed.contains(&prior.id)
                            && prior.prompt.as_ref().is_some_and(|prompt| {
                                prompt.native_id.is_none()
                                    && prompt.question == question.question
                                    && prompt
                                        .options
                                        .iter()
                                        .map(|option| &option.label)
                                        .eq(question.options.iter().map(|option| &option.label))
                            })
                    }) {
                        claimed.push(previous.id.clone());
                        continue;
                    }
                }
                let incoming = part.text.as_deref().unwrap_or("");
                let renamed = parts.iter().position(|prior| {
                    let prior_text = prior.text.as_deref().unwrap_or("");
                    !claimed.contains(&prior.id)
                        && !prior.id.starts_with("plan-item-")
                        && prior.kind == part.kind
                        && !prior_text.is_empty()
                        && incoming.starts_with(prior_text)
                });
                if let Some(i) = renamed {
                    claimed.push(parts[i].id.clone());
                    parts[i].text = part.text;
                    parts[i].phase = part.phase.or(parts[i].phase);
                    continue;
                }
            }
            upsert_preserving_children(parts, part);
        }
    }
}

fn renamable_text_kind(item: &Value) -> bool {
    matches!(
        item.get("type").and_then(Value::as_str),
        Some("agentMessage") | Some("reasoning")
    )
}

pub(super) fn settle_interrupted_parts(parts: &mut [WirePart]) {
    for part in parts {
        settle_interrupted_parts(&mut part.children);
        if let Some(state) = part.state.as_mut() {
            if state.status == "running" {
                state.status = "interrupted".into();
            }
        }
    }
}

pub(super) fn streamed_text_kind(item: &Value) -> bool {
    matches!(
        item.get("type").and_then(Value::as_str),
        Some("agentMessage") | Some("reasoning") | Some("plan")
    )
}

pub(super) fn part_text_is_empty(part: &WirePart) -> bool {
    part.text.as_deref().unwrap_or("").is_empty()
}

pub(super) fn item_parts(item: &Value, completed: bool, prior: &[WirePart]) -> Vec<WirePart> {
    let questions = item.get("questions").and_then(Value::as_array);
    if item.get("type").and_then(Value::as_str) == Some("agentMessage") {
        if let (Some(id), Some(questions)) = (item.get("id").and_then(Value::as_str), questions) {
            let parts: Vec<_> = questions
                .iter()
                .enumerate()
                .filter_map(|(index, question)| {
                    let title = question.get("title").and_then(Value::as_str)?;
                    let part_id = if index == 0 {
                        id.to_string()
                    } else {
                        format!("{id}-question-{index}")
                    };
                    let mut prompt = WirePrompt {
                        kind: "question".into(),
                        question: Some(title.to_string()),
                        options: question
                            .get("options")
                            .and_then(Value::as_array)
                            .into_iter()
                            .flatten()
                            .filter_map(Value::as_str)
                            .map(|label| WireQuestionOption {
                                label: label.to_string(),
                                description: None,
                            })
                            .collect(),
                        ..Default::default()
                    };
                    if let Some(previous) = prior
                        .iter()
                        .find(|part| part.id == part_id)
                        .and_then(|part| part.prompt.as_ref())
                    {
                        prompt = previous.clone();
                    }
                    Some(WirePart::prompt(part_id, prompt))
                })
                .collect();
            if !parts.is_empty() {
                return parts;
            }
        }
    }
    item_to_part(item, completed, prior).into_iter().collect()
}

fn agent_text_part(id: String, item: &Value) -> WirePart {
    let mut part = WirePart::text(id, item.get("text").and_then(Value::as_str).unwrap_or(""));
    part.phase = item
        .get("phase")
        .and_then(|phase| MessagePhase::deserialize(phase).ok());
    part
}

fn item_to_part(item: &Value, completed: bool, prior: &[WirePart]) -> Option<WirePart> {
    let id = item.get("id").and_then(Value::as_str).map(str::to_string)?;
    match item.get("type").and_then(Value::as_str) {
        Some("agentMessage") => Some(agent_text_part(id, item)),
        Some("reasoning") => {
            let text = reasoning_text(item);
            Some(WirePart::reasoning(id, &text))
        }
        Some("commandExecution") => {
            let failed = completed
                && (!matches!(
                    item.get("status").and_then(Value::as_str),
                    Some("completed")
                ) || item
                    .get("exitCode")
                    .and_then(Value::as_i64)
                    .is_some_and(|c| c != 0));
            let output = item
                .get("aggregatedOutput")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| {
                    prior
                        .iter()
                        .find(|p| p.id == id)
                        .and_then(|p| p.state.as_ref())
                        .and_then(|s| s.output.clone())
                });
            let mut input = serde_json::json!({
                "command": item.get("command").map(command_string).unwrap_or_default(),
            });
            if let Some(argv) = item.get("command").and_then(command_argv) {
                input["commandArgv"] = serde_json::json!(argv);
            }
            if let Some(cwd) = item.get("cwd").and_then(Value::as_str) {
                input["cwd"] = Value::String(cwd.to_string());
            }
            if let Some(prior_input) = prior
                .iter()
                .find(|part| part.id == id)
                .and_then(|part| part.state.as_ref())
                .and_then(|state| state.input.as_ref())
            {
                for key in [
                    "runTargetIds",
                    "runTargetIdsAuthoritative",
                    "experimentTargetIds",
                    "experimentTargetIdsAuthoritative",
                    "targetIds",
                ] {
                    if let Some(value) = prior_input.get(key) {
                        input[key] = value.clone();
                    }
                }
            }
            Some(tool_part(
                id,
                "bash",
                tool_status(completed, failed),
                Some(input),
                output,
            ))
        }
        Some("fileChange") => {
            let failed = completed
                && !matches!(
                    item.get("status").and_then(Value::as_str),
                    Some("completed")
                );
            let input = item
                .get("changes")
                .cloned()
                .map(|c| serde_json::json!({ "changes": c }));
            Some(tool_part(
                id,
                "edit",
                tool_status(completed, failed),
                input,
                None,
            ))
        }
        Some("plan") => {
            let text = item.get("text").and_then(Value::as_str).unwrap_or("");
            Some(WirePart::text(plan_part_id(&id), text))
        }
        Some("webSearch") => {
            let query = item.get("query").and_then(Value::as_str).unwrap_or("");
            let mut input = item
                .get("action")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            if !query.is_empty() || !input.contains_key("query") {
                input.insert("query".into(), Value::String(query.to_string()));
            }
            Some(tool_part(
                id,
                "WebSearch",
                tool_status(completed, false),
                Some(Value::Object(input)),
                None,
            ))
        }
        Some("mcpToolCall") => {
            let status = item.get("status").and_then(Value::as_str);
            let failed = completed && status != Some("completed");
            let server = item.get("server").and_then(Value::as_str).unwrap_or("");
            let tool = item.get("tool").and_then(Value::as_str).unwrap_or("");
            let name = if server.is_empty() && tool.is_empty() {
                "mcp".to_string()
            } else {
                format!("{server}:{tool}")
            };
            let input = serde_json::json!({
                "arguments": item.get("arguments").cloned().unwrap_or(Value::Null),
            });
            let output = if failed {
                item.get("error").map(value_to_pretty)
            } else if completed {
                item.get("result").map(media_value_to_pretty)
            } else {
                None
            };
            Some(tool_part(
                id,
                &name,
                tool_status(completed, failed),
                Some(input),
                output,
            ))
        }
        Some("dynamicToolCall") => {
            let status = item.get("status").and_then(Value::as_str);
            let success = item.get("success").and_then(Value::as_bool);
            let failed = completed && (status != Some("completed") || success == Some(false));
            let tool = item.get("tool").and_then(Value::as_str).unwrap_or("tool");
            let name = match item.get("namespace").and_then(Value::as_str) {
                Some(ns) if !ns.is_empty() => format!("{ns}:{tool}"),
                _ => tool.to_string(),
            };
            let input = serde_json::json!({
                "arguments": item.get("arguments").cloned().unwrap_or(Value::Null),
            });
            let output = item.get("contentItems").map(media_value_to_pretty);
            Some(tool_part(
                id,
                &name,
                tool_status(completed, failed),
                Some(input),
                output,
            ))
        }
        Some("collabAgentToolCall") | Some("subAgentActivity") => {
            Some(subagent_spawn_part(&id, item, completed))
        }
        Some("userMessage") | Some("hookPrompt") => None,
        other => {
            let tool = other.unwrap_or("item");
            let status = item.get("status").and_then(Value::as_str);
            let failed = status == Some("failed");
            let input = item
                .as_object()
                .map(|obj| {
                    let mut map = obj.clone();
                    map.remove("id");
                    map.remove("type");
                    map
                })
                .filter(|m| !m.is_empty())
                .map(Value::Object);
            Some(tool_part(
                id,
                tool,
                tool_status(completed, failed),
                input,
                None,
            ))
        }
    }
}

pub(super) fn subagent_thread_ids(item: &Value) -> Vec<String> {
    if let Some(arr) = item.get("receiverThreadIds").and_then(Value::as_array) {
        return arr
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect();
    }
    item.get("agentThreadId")
        .and_then(Value::as_str)
        .map(|t| vec![t.to_string()])
        .unwrap_or_default()
}

fn subagent_spawn_part(id: &str, item: &Value, completed: bool) -> WirePart {
    let status = item.get("status").and_then(Value::as_str);
    let failed = status == Some("failed");
    let running = status == Some("inProgress")
        || (!completed && status.is_none() && item.get("kind").is_none());
    let wire_status = if running {
        "running"
    } else if failed {
        "error"
    } else {
        "completed"
    };
    let mut input = serde_json::Map::new();
    input.insert(
        "agentThreadIds".into(),
        serde_json::json!(subagent_thread_ids(item)),
    );
    for key in ["tool", "prompt", "kind"] {
        if let Some(v) = item.get(key) {
            input.insert(key.into(), v.clone());
        }
    }
    let nickname = item
        .get("receiverAgents")
        .and_then(Value::as_array)
        .and_then(|agents| agents.first())
        .and_then(|agent| {
            agent
                .get("agentNickname")
                .or_else(|| agent.get("agentRole"))
                .and_then(Value::as_str)
        })
        .or_else(|| {
            item.get("agentPath")
                .and_then(Value::as_str)
                .and_then(|path| path.rsplit('/').next())
                .filter(|name| !name.is_empty() && *name != "root")
        });
    if let Some(nickname) = nickname {
        input.insert("nickname".into(), nickname.into());
    }
    tool_part(
        id.to_string(),
        "subagent",
        wire_status,
        Some(Value::Object(input)),
        None,
    )
}

pub(super) fn append_delta_into(
    bucket: &mut Vec<WirePart>,
    tid: &str,
    params: &Value,
    make: impl FnOnce(String) -> WirePart,
) {
    let (Some(item_id), Some(delta)) = (
        params.get("itemId").and_then(Value::as_str),
        params.get("delta").and_then(Value::as_str),
    ) else {
        return;
    };
    let pid = namespaced_part_id(tid, item_id);
    if !bucket.iter().any(|p| p.id == pid) {
        bucket.push(make(pid.clone()));
    }
    if let Some(part) = bucket.iter_mut().find(|p| p.id == pid) {
        part.text.get_or_insert_with(String::new).push_str(delta);
    }
}

fn value_to_pretty(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_else(|_| other.to_string()),
    }
}

fn media_value_to_pretty(value: &Value) -> String {
    value_to_pretty(&sanitize_tool_media(value))
}

fn sanitize_tool_media(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(sanitize_tool_media).collect()),
        Value::Object(map) => {
            let mut out = serde_json::Map::with_capacity(map.len());
            let kind = map.get("type").and_then(Value::as_str);
            let mime = map.get("mimeType").and_then(Value::as_str);
            for (key, entry) in map {
                let replacement = match (kind, key.as_str(), entry.as_str()) {
                    (Some("image" | "audio"), "data", Some(data)) => {
                        Some(omitted_media_label(mime.or(kind).unwrap_or("media"), data))
                    }
                    (Some("inputImage" | "inputAudio"), "imageUrl" | "audioUrl", Some(url))
                        if url.starts_with("data:") =>
                    {
                        let (label, payload) = match url.split_once(',') {
                            Some((head, body)) => (
                                head.strip_prefix("data:")
                                    .and_then(|s| s.split(';').next())
                                    .filter(|s| !s.is_empty())
                                    .unwrap_or("media"),
                                body,
                            ),
                            None => ("media", url),
                        };
                        Some(omitted_media_label(label, payload))
                    }
                    (Some("text" | "inputText"), "text", Some(text))
                        if matches!(text.trim_start().as_bytes().first(), Some(b'{' | b'['))
                            && text.contains("data") =>
                    {
                        serde_json::from_str::<Value>(text)
                            .ok()
                            .map(|parsed| sanitize_tool_media(&parsed))
                            .and_then(|sanitized| serde_json::to_string(&sanitized).ok())
                    }
                    _ => None,
                };
                out.insert(
                    key.clone(),
                    replacement.map_or_else(|| sanitize_tool_media(entry), Value::String),
                );
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

fn omitted_media_label(label: &str, base64: &str) -> String {
    let bytes = ((base64.len() as u64) * 3) / 4;
    format!(
        "[{label}, {} omitted]",
        system::data_dir::human_bytes(bytes)
    )
}

fn plan_part_id(item_id: &str) -> String {
    format!("plan-item-{item_id}")
}

fn reasoning_text(item: &Value) -> String {
    let join = |key: &str| {
        item.get(key)
            .and_then(Value::as_array)
            .map(|parts| {
                parts
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("\n\n")
            })
            .unwrap_or_default()
    };
    let content = join("content");
    if content.is_empty() {
        join("summary")
    } else {
        content
    }
}

pub(super) fn error_message(error: Option<&Value>) -> String {
    error
        .and_then(|e| {
            e.get("message")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| e.as_str().map(str::to_string))
        })
        .unwrap_or_else(|| "codex reported an error".to_string())
}

fn command_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(" "),
        _ => String::new(),
    }
}

fn command_argv(v: &Value) -> Option<Vec<String>> {
    let Value::Array(parts) = v else {
        return None;
    };
    if parts.is_empty() {
        return None;
    }
    parts
        .iter()
        .map(|part| part.as_str().map(str::to_string))
        .collect()
}

fn guardian_review_failure(params: &Value) -> Option<String> {
    let review = params.get("review");
    let status = review
        .and_then(|value| value.get("status"))
        .and_then(Value::as_str);
    if matches!(status, Some("inProgress") | Some("approved")) {
        return None;
    }
    if let Some(rationale) = review
        .and_then(|value| value.get("rationale"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return Some(rationale.to_string());
    }
    Some(
        match status {
            Some("denied") => "Automatic approval review denied.",
            Some("timedOut") => "Automatic approval review timed out.",
            Some("aborted") => "Automatic approval review aborted.",
            _ => "Automatic approval review failed.",
        }
        .to_string(),
    )
}
