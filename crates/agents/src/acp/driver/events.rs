use crate::contract::SessionNote;
use crate::contract::{Report, Write};
use std::collections::HashMap;

use serde_json::{json, Value};

use super::cards::permission_input;
use super::state::Turn;
use super::usage::usage_cost;
use crate::acp::process::host::Event;
use crate::transcript::{NativePermissionChoice, WirePart, WirePrompt};
use system::error::Result;

#[derive(Default, serde::Serialize, serde::Deserialize)]
pub(super) struct ToolUpdates {
    calls: HashMap<String, Value>,
    terminals: HashMap<String, String>,
    pub(super) text_break: bool,
    pub(super) session_cost: Option<system::usage::Cost>,
}

impl ToolUpdates {
    pub(super) fn command_running(&self) -> bool {
        self.calls
            .values()
            .any(|tool| tool["kind"] == "execute" && tool["status"] == "in_progress")
    }
}

pub(super) fn apply_event(ctx: &mut Turn<'_>, event: Event, tools: &mut ToolUpdates) -> Result<()> {
    match event {
        Event::Checkpoint => {}
        Event::TerminalOutput { id, output } => {
            tools.terminals.insert(id.clone(), output);
            for (tool_id, tool) in &tools.calls {
                if tool["content"].as_array().is_some_and(|content| {
                    content
                        .iter()
                        .any(|item| item["type"] == "terminal" && item["terminalId"] == id)
                }) {
                    render_tool(ctx, tool_id, tool, &tools.terminals);
                }
            }
        }
        Event::Permission { id, request } => {
            let choices = request["options"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|option| {
                    Some(NativePermissionChoice {
                        id: option["optionId"].as_str()?.into(),
                        label: option["name"].as_str()?.into(),
                        kind: option["kind"].as_str()?.into(),
                    })
                })
                .collect();
            ctx.sink.write(Write::Part(WirePart::prompt(
                format!("acp-permission-{id}"),
                WirePrompt {
                    kind: "permission".into(),
                    native_id: Some(id),
                    native_choices: choices,
                    header: request["toolCall"]["title"].as_str().map(str::to_owned),
                    tool: request["toolCall"]["title"].as_str().map(str::to_owned),
                    tool_input: permission_input(&request["toolCall"]).or_else(|| {
                        request["toolCall"]["toolCallId"]
                            .as_str()
                            .and_then(|id| tools.calls.get(id))
                            .and_then(permission_input)
                    }),
                    ..Default::default()
                },
            )));
        }
        Event::Update(update) => match update["sessionUpdate"].as_str() {
            Some(kind @ ("agent_message_chunk" | "agent_thought_chunk")) => {
                if let Some(text) = update["content"]["text"].as_str() {
                    let part_kind = if kind == "agent_thought_chunk" {
                        "reasoning"
                    } else {
                        "text"
                    };
                    let id = ctx
                        .sink
                        .parts()
                        .last()
                        .filter(|part| {
                            !tools.text_break
                                && part.kind == part_kind
                                && part.id.starts_with("acp-chunk-")
                        })
                        .map(|part| part.id.clone());
                    tools.text_break = false;
                    let id = id.unwrap_or_else(|| format!("acp-chunk-{}", uuid::Uuid::new_v4()));
                    if !ctx.sink.parts().iter().any(|part| part.id == id) {
                        ctx.sink
                            .write(Write::Part(if kind == "agent_thought_chunk" {
                                WirePart::reasoning(&id, "")
                            } else {
                                WirePart::text(&id, "")
                            }));
                    }
                    ctx.sink.write(Write::Text {
                        part_id: &id,
                        delta: text,
                    });
                }
            }
            Some("tool_call" | "tool_call_update") => {
                tools.text_break = true;
                if let Some(id) = update["toolCallId"].as_str() {
                    let tool = tools
                        .calls
                        .entry(id.to_owned())
                        .or_insert_with(|| json!({}));
                    if let (Some(current), Some(next)) = (tool.as_object_mut(), update.as_object())
                    {
                        current.extend(next.clone());
                    }
                    render_tool(ctx, id, tool, &tools.terminals);
                }
            }
            Some("plan") => {
                let lines = update["entries"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|entry| entry["content"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n- ");
                ctx.sink.write(Write::Part(WirePart::text(
                    "acp-plan",
                    format!("- {lines}"),
                )));
            }
            Some("session_info_update") => {
                if let Some(title) = update["title"].as_str() {
                    ctx.events.notify(SessionNote::Title { title, busy: true });
                }
            }
            Some("usage_update") => {
                if let Some(cost) = usage_cost(&update["cost"]) {
                    tools.session_cost = Some(cost);
                }
                if let Some(used_tokens) = update["used"].as_u64() {
                    ctx.sink
                        .report(Report::Context(crate::transcript::ContextUsage {
                            used_tokens,
                            context_window: update["size"].as_u64(),
                            ..Default::default()
                        }));
                }
            }
            _ => {}
        },
    }
    Ok(())
}

fn render_tool(ctx: &mut Turn<'_>, id: &str, tool: &Value, terminals: &HashMap<String, String>) {
    let status = match tool["status"].as_str() {
        Some("completed") => "completed",
        Some("failed") => "error",
        _ => "running",
    };
    let raw_input = tool.get("rawInput");
    let flavor = ctx.harness;
    let native = flavor.native_tools.as_ref().zip(tool["name"].as_str());
    let (name, input) = match (tool["title"].as_str(), native) {
        (Some("subagent" | "task" | "Agent" | "Task"), _) => ("task".into(), raw_input.cloned()),
        (Some("SubagentHandback"), _) => ("SubagentHandback".into(), raw_input.cloned()),
        (_, Some((tools, native))) => (tools.tool)(native, raw_input),
        _ => (
            match tool["kind"].as_str() {
                Some("execute") => "bash",
                Some(kind) => kind,
                None => "tool",
            }
            .into(),
            raw_input.cloned(),
        ),
    };
    let part_id = format!("acp-tool-{id}");
    let questions = match native {
        Some((tools, native)) => {
            match (tools.questions)(ctx, native, id, &part_id, input.as_ref()) {
                Some(questions) => questions,
                None => return,
            }
        }
        None => Vec::new(),
    };
    let mut part = WirePart::tool(part_id, name, status, None);
    if let Some(state) = part.state.as_mut() {
        state.title = tool["title"]
            .as_str()
            .filter(|title| native.is_none_or(|(_, native)| !title.contains(native)))
            .map(str::to_owned);
        state.input = input;
        state.output = tool_output(tool, terminals).map(|output| (flavor.tool_output)(&output));
    }
    ctx.sink.write(Write::Part(part));
    for question in questions {
        ctx.sink.write(Write::Part(question));
    }
}

fn tool_output(tool: &Value, terminals: &HashMap<String, String>) -> Option<String> {
    if let Some(content) = tool["content"].as_array() {
        let rendered = content
            .iter()
            .filter_map(|item| match item["type"].as_str() {
                Some("content") => item["content"]["text"].as_str().map(str::to_owned),
                Some("terminal") => terminals.get(item["terminalId"].as_str()?).cloned(),
                Some("diff") => {
                    let path = item["path"].as_str()?;
                    let old = item["oldText"].as_str().unwrap_or("");
                    let new = item["newText"].as_str()?;
                    Some(format!(
                        "--- {path}\n+++ {path}\n{}{}",
                        old.lines()
                            .map(|line| format!("-{line}\n"))
                            .collect::<String>(),
                        new.lines()
                            .map(|line| format!("+{line}\n"))
                            .collect::<String>()
                    ))
                }
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        if !rendered.is_empty() {
            return Some(rendered);
        }
    }
    tool.get("rawOutput").map(|value| {
        value
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| value.to_string())
    })
}
