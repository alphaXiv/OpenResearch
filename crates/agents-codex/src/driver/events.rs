use super::state::mark_native_retry_exhausted;
use agents_contract::{Report, Write};
use serde_json::Value;

use super::parts::{item_parts, part_text_is_empty, plan_part_id, streamed_text_kind, tool_part};
use super::state::TurnEnd;
use super::usage::{codex_used_tokens, used_up_until};
use crate::process::host::CodexClient;
use crate::process::{codex_native_usage, event_turn_id};
use agents_contract::transcript::{upsert_preserving_children, ContextUsage, WirePart};
use agents_shared::Turn;

pub(super) fn apply_notification(
    ctx: &mut Turn<'_>,
    method: &str,
    params: &Value,
) -> Option<TurnEnd> {
    if method != "error" {
        ctx.sink.report(Report::RetryCleared);
    }
    match method {
        "account/rateLimits/updated" => {
            let limits = &params["rateLimits"];
            if let Some(reset_at) = used_up_until(limits) {
                let mut resets = ctx.sink.view().usage_resets.clone();
                let names_model = |model: &str| {
                    [&limits["limitId"], &limits["normalModelSlug"]]
                        .iter()
                        .any(|name| name.as_str() == Some(model))
                };
                match limits["limitId"].as_str() {
                    None | Some("codex") => resets.account = Some(reset_at),
                    Some(_) if ctx.model.as_deref().is_some_and(names_model) => {
                        resets.model = resets.model.max(Some(reset_at))
                    }
                    Some(_) => {}
                }
                ctx.sink.report(Report::UsageResets(resets));
            }
            ctx.sink.report(Report::PlanLimitsChanged);
        }
        "thread/tokenUsage/updated" => {
            if let Some(last) = params.pointer("/tokenUsage/last") {
                if let Some(used_tokens) =
                    codex_native_usage(last).total().filter(|total| *total > 0)
                {
                    ctx.sink.report(Report::Context(ContextUsage {
                        used_tokens,
                        context_window: params
                            .pointer("/tokenUsage/modelContextWindow")
                            .and_then(Value::as_u64),
                        ..Default::default()
                    }));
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
                    ctx.sink.upsert(plan_delta(part_id.clone()));
                }
                if let Some(delta) = params.get("delta").and_then(Value::as_str) {
                    ctx.sink.write(Write::Text {
                        part_id: &part_id,
                        delta,
                    });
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
                ctx.sink.upsert(tool_part(
                    item_id.to_string(),
                    "bash",
                    "running",
                    Some(serde_json::json!({ "command": "" })),
                    None,
                ));
            }
            if let Some(part) = ctx.sink.parts().iter_mut().find(|p| p.id == item_id) {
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
                ctx.sink.report(Report::NativeRetry {
                    reason: "Codex CLI is retrying",
                    attempt: 1,
                    next_retry_at: None,
                });
            } else {
                mark_native_retry_exhausted(ctx);
                ctx.sink.report(Report::RetryCleared);
                let mut message = error_message(params.get("error"));
                if let Some(info) = params.get("codexErrorInfo").or_else(|| {
                    params
                        .get("error")
                        .and_then(|error| error.get("codexErrorInfo"))
                }) {
                    message.push_str(&format!("\n\ncodexErrorInfo: {info}"));
                }
                ctx.sink.report(Report::Failed {
                    kind: "codex_terminal",
                    message: message.clone(),
                });
                ctx.sink.write(Write::Error(message));
            }
        }
        // Codex 0.144 emits this before the typed review event; ignoring it avoids duplicate rows.
        "guardianWarning" => {}
        "item/autoApprovalReview/started" | "item/autoApprovalReview/completed" => {
            let id = format!("approval-review-{}", ctx.sink.parts().len());
            if let Some(part) = guardian_review_failure(id, params) {
                ctx.sink.parts().push(part);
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
                ctx.sink.report(Report::Context(ContextUsage {
                    used_tokens: used,
                    context_window,
                    ..Default::default()
                }));
            }
            let status = turn.get("status").and_then(Value::as_str).unwrap_or("");
            if status == "failed" {
                mark_native_retry_exhausted(ctx);
                let mut message = error_message(turn.get("error"));
                if let Some(info) = turn.get("codexErrorInfo").or_else(|| {
                    turn.get("error")
                        .and_then(|error| error.get("codexErrorInfo"))
                }) {
                    message.push_str(&format!("\n\ncodexErrorInfo: {info}"));
                }
                ctx.sink.report(Report::Failed {
                    kind: "codex_terminal",
                    message: message.clone(),
                });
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
        ctx.sink.upsert(make(item_id.to_string()));
    }
    ctx.sink.write(Write::Text {
        part_id: item_id,
        delta,
    });
}

fn part_exists(ctx: &mut Turn<'_>, id: &str) -> bool {
    ctx.sink.parts().iter().any(|p| p.id == id)
}

fn apply_item(ctx: &mut Turn<'_>, item: &Value, completed: bool) {
    for part in item_parts(item, completed, ctx.sink.parts()) {
        if completed
            && part.kind != "prompt"
            && streamed_text_kind(item)
            && part_text_is_empty(&part)
            && part_exists(ctx, &part.id)
        {
            continue;
        }
        upsert_preserving_children(ctx.sink.parts(), part);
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
    reconcile_items(ctx.sink.parts(), &items);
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

fn guardian_review_failure(id: String, params: &Value) -> Option<WirePart> {
    let review = params.get("review");
    let status = review
        .and_then(|value| value.get("status"))
        .and_then(Value::as_str);
    if matches!(status, Some("inProgress") | Some("approved")) {
        return None;
    }
    let title = match status {
        Some("denied") => "Automatic approval review denied",
        Some("timedOut") => "Automatic approval review timed out",
        Some("aborted") => "Automatic approval review aborted",
        _ => "Automatic approval review failed",
    };
    let rationale = review
        .and_then(|value| value.get("rationale"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);

    let mut part = WirePart::tool(id, "approval_review", "error", rationale);
    if let Some(state) = part.state.as_mut() {
        state.title = Some(title.into());
    }
    Some(part)
}

pub(super) fn event_turn_mismatch(expected: Option<&str>, params: &Value) -> bool {
    let Some(expected) = expected else {
        return false;
    };
    event_turn_id(params).is_some_and(|t| t != expected)
}

pub(super) fn json_key(id: &Value) -> String {
    id.as_str()
        .map(str::to_string)
        .unwrap_or_else(|| id.to_string())
}

pub(super) fn has_error_part(ctx: &mut Turn<'_>, message: &str) -> bool {
    ctx.sink.parts().iter().any(|p| {
        p.state
            .as_ref()
            .is_some_and(|s| s.status == "error" && s.error.as_deref() == Some(message))
    })
}
