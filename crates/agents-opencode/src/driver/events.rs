use agents_contract::Report;
use std::collections::HashSet;
use std::time::Duration;

use futures::stream::BoxStream;
use futures::{StreamExt, TryStreamExt};
use serde_json::{json, Value};

use super::usage::{opencode_used_tokens, record_message_usage};
use crate::process::native::{model_provider, opencode_db};
use crate::process::{get, has_oauth_login, has_session, AgentEndpoint};
use agents_contract::transcript::{
    upsert_preserving_children, ContextUsage, WirePart, WireToolState,
};
use agents_shared::agent_home::AgentHome;
use agents_shared::Turn;
use system::error::{anyhow, Context, Result};

pub(super) async fn subscribe(endpoint: &AgentEndpoint) -> Result<Events> {
    use tokio::io::AsyncBufReadExt;
    let response = endpoint
        .client
        .get(format!("{}/api/event", endpoint.base_url))
        .send()
        .await?
        .error_for_status()?;
    let body = response.bytes_stream().map_err(std::io::Error::other);
    let lines = tokio::io::BufReader::new(tokio_util::io::StreamReader::new(body)).lines();
    let events = futures::stream::try_unfold(lines, |mut lines| async move {
        while let Some(line) = lines.next_line().await? {
            if let Some(data) = line.strip_prefix("data:") {
                let event: Value = serde_json::from_str(data.trim())
                    .with_context(|| format!("OpenCode sent an unreadable event: {data}"))?;
                return Ok(Some((event, lines)));
            }
        }
        Ok(None)
    });
    let mut events = events.boxed().peekable();
    // Headers can precede the feed's registration; an event before then is not delivered.
    let connected = tokio::time::timeout(Duration::from_secs(10), events.next())
        .await
        .map_err(|_| anyhow!("OpenCode's event stream did not confirm the connection"))?;
    match connected {
        Some(Ok(event)) if event["type"] == "server.connected" => Ok(events),
        _ => Err(anyhow!(
            "OpenCode's event stream did not begin with a connection"
        )),
    }
}

pub(super) enum Folded<'a> {
    Text { part: String, delta: &'a str },
    Step(usize),
}

pub(super) fn fold<'a>(
    steps: &mut Vec<Value>,
    native_id: &str,
    event: &'a Value,
) -> Option<Folded<'a>> {
    let data = &event["data"];
    if data["sessionID"].as_str() != Some(native_id) {
        return None;
    }
    let id = data["assistantMessageID"].as_str()?;
    let kind = event["type"].as_str()?.strip_prefix("session.")?;
    if kind == "step.started" {
        steps.retain(|step| step["id"] != id);
        steps.push(json!({
            "id": id, "type": "assistant", "agent": data["agent"], "model": data["model"],
            "content": [],
        }));
        return Some(Folded::Step(steps.len() - 1));
    }
    let index = steps.iter().position(|step| step["id"] == id)?;
    let content = steps[index]["content"].as_array_mut()?;
    let (block, event_kind) = kind.split_once('.')?;
    if let ("text" | "reasoning", "started") = (block, event_kind) {
        content.push(json!({"type": block, "text": ""}));
        return Some(Folded::Step(index));
    }
    if let "text" | "reasoning" = block {
        let ordinal = data["ordinal"].as_u64()? as usize;
        let (position, entry) = content
            .iter_mut()
            .enumerate()
            .filter(|(_, entry)| entry["type"] == block)
            .nth(ordinal)?;
        return match event_kind {
            "delta" => {
                let delta = data["delta"].as_str()?;
                let text = entry["text"].as_str().unwrap_or_default();
                entry["text"] = json!(format!("{text}{delta}"));
                Some(Folded::Text {
                    part: format!("{id}:{position}"),
                    delta,
                })
            }
            "ended" => {
                entry["text"] = data["text"].clone();
                Some(Folded::Step(index))
            }
            _ => None,
        };
    }
    let call = data["id"].as_str()?;
    if kind == "tool.input.started" {
        content.push(json!({
            "type": "tool", "id": call, "name": data["name"],
            "state": {"status": "streaming", "input": ""},
        }));
        return Some(Folded::Step(index));
    }
    let tool = content
        .iter_mut()
        .find(|entry| entry["type"] == "tool" && entry["id"] == call)?;
    let state = &mut tool["state"];
    match kind {
        "tool.input.delta" => {
            let input = state["input"].as_str().unwrap_or_default();
            state["input"] = json!(format!("{input}{}", data["delta"].as_str()?));
        }
        "tool.called" => *state = json!({"status": "running", "input": data["input"]}),
        "tool.progress" => state["metadata"] = data["metadata"].clone(),
        "tool.success" | "tool.failed" => {
            let input = state["input"].take();
            *state = json!({
                "status": if kind == "tool.success" { "completed" } else { "error" },
                "input": input, "content": data["content"], "metadata": data["metadata"],
            });
            if let Some(error) = data.get("error") {
                state["error"] = error.clone();
            }
        }
        _ => return None,
    }
    Some(Folded::Step(index))
}

pub(super) type Events = futures::stream::Peekable<BoxStream<'static, Result<Value>>>;

pub(super) async fn merge_projection(
    ctx: &mut Turn<'_>,
    endpoint: &AgentEndpoint,
    native_id: &str,
    messages: &[Value],
    recorded: &mut HashSet<String>,
) -> Result<bool> {
    let mut answered = false;
    let mut latest_usage = None;
    let mut latest_retry = None;
    for message in messages.iter().filter(|m| m["type"] == "assistant") {
        if message.get("retry").is_none_or(Value::is_null)
            && message
                .pointer("/time/completed")
                .is_some_and(|value| !value.is_null())
        {
            if let Some(error) = message
                .get("error")
                .filter(|error| !error.is_null() && !is_interrupted_step(error))
            {
                let message = error_text(error);
                let kind = failure_kind(native_id, ctx.model.as_deref(), error);
                ctx.sink.report(Report::NativeRetryExhausted);
                if let Some(wait) = error_retry_after_ms(error) {
                    let mut resets = ctx.sink.view().usage_resets.clone();
                    resets.model = Some(system::now_ms().saturating_add(wait));
                    ctx.sink.report(Report::UsageResets(resets));
                }
                ctx.sink.report(Report::Failed {
                    kind,
                    message: message.clone(),
                });
                return Err(anyhow!("OpenCode V2: {message}"));
            }
        }
        answered |= message
            .pointer("/time/completed")
            .is_some_and(|v| !v.is_null());
        record_message_usage(ctx, message, recorded);
        if let Some(used) = opencode_used_tokens(message.get("tokens")) {
            latest_usage = Some(ContextUsage {
                used_tokens: used,
                context_window: None,
                ..Default::default()
            });
        }
        latest_retry = message.get("retry").filter(|retry| !retry.is_null());
        let mut parts = projected_parts(message);
        for (part, content) in &mut parts {
            if content["type"] != "tool" || content["name"] != "subagent" {
                continue;
            }
            let Some(child_id) = content
                .pointer("/state/metadata/sessionID")
                .and_then(Value::as_str)
            else {
                continue;
            };
            let child = get(endpoint, &endpoint.v2_export_path(child_id)).await?;
            if child.pointer("/data/info/parentID").and_then(Value::as_str) != Some(native_id) {
                return Err(anyhow!("OpenCode returned an unrelated subagent session"));
            }
            let child_messages: Vec<_> = self::messages(&child)?
                .iter()
                .filter(|m| m["type"] == "assistant")
                .collect();
            for message in &child_messages {
                record_message_usage(ctx, message, recorded);
            }
            part.children = child_messages.into_iter().flat_map(wire_parts).collect();
        }
        for (part, _) in parts {
            upsert_preserving_children(ctx.sink.parts(), part);
        }
    }
    if let Some(retry) = latest_retry {
        ctx.sink.report(Report::NativeRetry {
            reason: &error_text(&retry["error"]),
            attempt: retry["attempt"].as_i64().unwrap_or(1),
            next_retry_at: retry["at"].as_i64(),
        });
    } else {
        ctx.sink.report(Report::RetryCleared);
    }
    if let Some(usage) = latest_usage {
        ctx.sink.report(Report::Context(usage));
    }
    Ok(answered)
}

pub(super) fn messages(projection: &Value) -> Result<&Vec<Value>> {
    projection
        .pointer("/data/messages")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("OpenCode V2 history response is invalid"))
}

pub(super) fn error_retry_after_ms(error: &Value) -> Option<i64> {
    ["/data/retryAfterMs", "/retryAfterMs"]
        .into_iter()
        .find_map(|path| error.pointer(path).and_then(Value::as_i64))
        .filter(|ms| *ms >= 0)
}

pub(super) fn failure_kind(native_id: &str, model: Option<&str>, error: &Value) -> &'static str {
    if error["type"] != "provider.auth" {
        return "opencode_terminal";
    }
    let database = opencode_db(AgentHome::Isolated);
    let signed_out = has_session(&database, native_id).and_then(|in_orx| {
        Ok(in_orx && has_oauth_login(&database, model_provider(model.unwrap_or_default()))?)
    });
    match signed_out {
        Ok(true) => "opencode_signed_out",
        Ok(false) => "opencode_terminal",
        Err(error) => {
            eprintln!("orx up: could not read OpenCode's sign-ins: {error:#}");
            "opencode_terminal"
        }
    }
}

pub(super) fn error_text(error: &Value) -> String {
    error
        .get("message")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| error.to_string())
}

fn is_interrupted_step(error: &Value) -> bool {
    error["type"] == "aborted" && error["message"] == "Step interrupted"
}

fn wire_parts(message: &Value) -> Vec<WirePart> {
    projected_parts(message)
        .into_iter()
        .map(|(part, _)| part)
        .collect()
}

pub(super) fn projected_parts(message: &Value) -> Vec<(WirePart, &Value)> {
    let Some(id) = message["id"].as_str() else {
        return Vec::new();
    };
    message["content"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(index, content)| {
            let mut part = content.clone();
            part["id"] = json!(format!("{id}:{index}"));
            if content["type"] == "tool" {
                part["tool"] = content["name"].clone();
                let state = &content["state"];
                if state["status"] == "streaming" {
                    part["state"]["status"] = json!("running");
                }
                if let Some(error) = state.get("error") {
                    part["state"]["error"] = json!(error_text(error));
                }
                if let Some(output) = state["content"].as_array() {
                    part["state"]["output"] = json!(output
                        .iter()
                        .filter_map(|item| item["text"].as_str())
                        .collect::<Vec<_>>()
                        .join("\n"));
                }
                if content["name"] == "question"
                    && state["status"] == "error"
                    && state["error"]["message"] == "The user dismissed this question"
                {
                    part["state"]["status"] = json!("completed");
                    part["state"]["output"] = state["error"]["message"].clone();
                    part["state"]["error"] = Value::Null;
                }
            }
            let mut wire = to_wire_part(&part)?;
            if content["name"] == "execute" {
                wire.children = content
                    .pointer("/state/metadata/toolCalls")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .enumerate()
                    .filter_map(|(call_index, call)| {
                        let tool = call["tool"].as_str()?.strip_prefix("orx_alphaxiv.")?;
                        to_wire_part(&json!({
                            "id":format!("{id}:{index}:alphaxiv:{call_index}"),
                            "type":"tool", "tool":format!("orx_alphaxiv_{tool}"),
                            "state":{"status":call["status"], "input":call["input"]}
                        }))
                    })
                    .collect();
            }
            Some((wire, content))
        })
        .collect()
}

pub fn to_wire_part(part: &Value) -> Option<WirePart> {
    let id = part.get("id")?.as_str()?.to_string();
    let kind = part.get("type")?.as_str()?;
    match kind {
        "text" | "reasoning" => Some(WirePart {
            id,
            kind: kind.into(),
            text: part.get("text").and_then(Value::as_str).map(str::to_string),
            tool: None,
            state: None,
            prompt: None,
            phase: None,
            children: Vec::new(),
            orx: None,
            sent_at: None,
        }),
        "tool" => {
            let state = part.get("state");
            Some(WirePart {
                id,
                kind: "tool".into(),
                text: None,
                tool: part.get("tool").and_then(Value::as_str).map(str::to_string),
                state: Some(WireToolState {
                    status: state
                        .and_then(|s| s.get("status"))
                        .and_then(Value::as_str)
                        .unwrap_or("running")
                        .into(),
                    input: state.and_then(|s| s.get("input")).cloned(),
                    output: state
                        .and_then(|s| s.get("output"))
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    error: state
                        .and_then(|s| s.get("error"))
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    title: state
                        .and_then(|s| s.get("title"))
                        .and_then(Value::as_str)
                        .map(str::to_string),
                }),
                prompt: None,
                phase: None,
                children: Vec::new(),
                orx: None,
                sent_at: None,
            })
        }
        _ => None,
    }
}
