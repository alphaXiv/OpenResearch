use std::collections::HashMap;

use serde_json::Value;

use super::events::{
    append_delta_into, item_parts, part_text_is_empty, streamed_text_kind, subagent_thread_ids,
    tool_part,
};
use super::turn::{event_turn_mismatch, Turn};
use crate::api::{find_part_mut, upsert_preserving_children, WirePart};

#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct SubThread {
    spawn_part_id: String,
    pub(super) live: bool,
}

pub(super) enum EventScope {
    Parent,
    SubAgent(String),
    Stale,
}

pub(super) fn classify_event_thread(
    parent_turn: Option<&str>,
    sub_threads: &HashMap<String, SubThread>,
    params: &Value,
) -> EventScope {
    if !event_turn_mismatch(parent_turn, params) {
        return EventScope::Parent;
    }
    match params.get("threadId").and_then(Value::as_str) {
        Some(tid) if sub_threads.contains_key(tid) => EventScope::SubAgent(tid.to_string()),
        _ => EventScope::Stale,
    }
}

fn apply_sub_notification(
    bucket: &mut Vec<WirePart>,
    tid: &str,
    method: &str,
    params: &Value,
) -> Vec<DiscoveredSubThread> {
    let mut discovered = Vec::new();
    match method {
        "item/started" | "item/completed" => {
            if let Some(item) = params.get("item") {
                let completed = method == "item/completed";
                let mut scoped_item = item.clone();
                if let Some(id) = item.get("id").and_then(Value::as_str) {
                    scoped_item["id"] = Value::String(namespaced_part_id(tid, id));
                }
                for part in item_parts(&scoped_item, completed, bucket) {
                    if part.tool.as_deref() == Some("subagent") {
                        for gtid in subagent_thread_ids(item) {
                            discovered.push(DiscoveredSubThread {
                                thread_id: gtid,
                                spawn_part_id: part.id.clone(),
                                arms: item_arms_thread(item),
                            });
                        }
                    }
                    let completed_streamed = completed
                        && part.kind != "prompt"
                        && streamed_text_kind(item)
                        && part_text_is_empty(&part);
                    if completed_streamed && bucket.iter().any(|p| p.id == part.id) {
                    } else {
                        upsert_preserving_children(bucket, part);
                    }
                }
            }
        }
        "item/agentMessage/delta" => {
            append_delta_into(bucket, tid, params, |id| WirePart::text(id, ""));
        }
        "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => {
            append_delta_into(bucket, tid, params, |id| WirePart::reasoning(id, ""));
        }
        "item/commandExecution/outputDelta" => {
            if let (Some(item_id), Some(delta)) = (
                params.get("itemId").and_then(Value::as_str),
                params.get("delta").and_then(Value::as_str),
            ) {
                let pid = namespaced_part_id(tid, item_id);
                if !bucket.iter().any(|p| p.id == pid) {
                    bucket.push(tool_part(
                        pid.clone(),
                        "bash",
                        "running",
                        Some(serde_json::json!({ "command": "" })),
                        None,
                    ));
                }
                if let Some(part) = bucket.iter_mut().find(|p| p.id == pid) {
                    if let Some(state) = part.state.as_mut() {
                        state.output.get_or_insert_with(String::new).push_str(delta);
                    }
                }
            }
        }
        _ => {}
    }
    discovered
}

pub(super) fn namespaced_part_id(thread_id: &str, item_id: &str) -> String {
    format!("{thread_id}:{item_id}")
}

pub(super) fn register_sub_threads_from(
    parent_thread: &str,
    method: &str,
    params: &Value,
    sub_threads: &mut HashMap<String, SubThread>,
) {
    if method != "item/started" && method != "item/completed" {
        return;
    }
    let Some(item) = params.get("item") else {
        return;
    };
    if !matches!(
        item.get("type").and_then(Value::as_str),
        Some("collabAgentToolCall") | Some("subAgentActivity")
    ) {
        return;
    }
    let Some(spawn_id) = item.get("id").and_then(Value::as_str) else {
        return;
    };
    for tid in subagent_thread_ids(item) {
        // NEVER the parent's own thread: a handoff/interaction item can
        // reference it, and registering it would add a "sub-agent" that can
        // never retire — the post-parent drain would wait on it forever.
        if tid == parent_thread {
            continue;
        }
        register_sub_thread(
            sub_threads,
            tid,
            spawn_id.to_string(),
            item_arms_thread(item),
        );
    }
}

struct DiscoveredSubThread {
    thread_id: String,
    spawn_part_id: String,
    arms: bool,
}

fn register_sub_thread(
    sub_threads: &mut HashMap<String, SubThread>,
    thread_id: String,
    spawn_part_id: String,
    arms: bool,
) {
    let live = arms || sub_threads.get(&thread_id).is_some_and(|s| s.live);
    sub_threads.insert(
        thread_id,
        SubThread {
            spawn_part_id,
            live,
        },
    );
}

fn item_arms_thread(item: &Value) -> bool {
    match item.get("type").and_then(Value::as_str) {
        Some("collabAgentToolCall") => matches!(
            item.get("tool").and_then(Value::as_str),
            Some("spawnAgent") | Some("sendInput") | Some("resumeAgent")
        ),
        Some("subAgentActivity") => item.get("kind").and_then(Value::as_str) == Some("started"),
        _ => false,
    }
}

pub(super) fn route_sub_event(
    ctx: &mut Turn<'_>,
    sub_threads: &mut HashMap<String, SubThread>,
    parent_thread: &str,
    tid: &str,
    method: &str,
    params: &Value,
) {
    let Some(spawn_part_id) = sub_threads.get(tid).map(|s| s.spawn_part_id.clone()) else {
        return;
    };
    if method == "turn/started" {
        if let Some(sub) = sub_threads.get_mut(tid) {
            sub.live = true;
        }
    }
    if method == "turn/completed" {
        if let Some(sub) = sub_threads.get_mut(tid) {
            sub.live = false;
        }
        if let Some(part) = find_part_mut(ctx.parts(), &spawn_part_id) {
            let interrupted = params
                .get("turn")
                .and_then(|t| t.get("status"))
                .and_then(Value::as_str)
                == Some("failed");
            if let Some(state) = part.state.as_mut() {
                if state.status == "running" {
                    state.status = if interrupted { "error" } else { "completed" }.into();
                }
            }
        }
        return;
    }
    let live = sub_threads.get(tid).is_some_and(|s| s.live);
    let Some(spawn_part) = find_part_mut(ctx.parts(), &spawn_part_id) else {
        return;
    };
    if live {
        if let Some(state) = spawn_part.state.as_mut() {
            if state.status == "completed" {
                state.status = "running".into();
            }
        }
    }
    let discovered = apply_sub_notification(&mut spawn_part.children, tid, method, params);
    for found in discovered {
        if found.thread_id == parent_thread {
            continue;
        }
        register_sub_thread(
            sub_threads,
            found.thread_id,
            found.spawn_part_id,
            found.arms,
        );
    }
}

pub(super) fn settle_running_subagents(parts: &mut [WirePart]) {
    for part in parts.iter_mut() {
        if part.tool.as_deref() == Some("subagent") {
            if let Some(state) = part.state.as_mut() {
                if state.status == "running" {
                    state.status = "completed".into();
                }
            }
        }
        settle_running_subagents(&mut part.children);
    }
}
