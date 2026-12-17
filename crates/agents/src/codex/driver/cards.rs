use serde_json::Value;

use super::events::json_key;
use crate::codex::process::host::host;
use crate::contract::SessionRef;
use crate::contract::{ResumeAction, SessionNote};
use crate::shared::should_synthesize_plan;
use crate::shared::Turn;
use crate::transcript::{PromptAnswer, WirePart, WirePrompt, WireQuestionOption};
use system::error::{anyhow, Result};

/// The WirePart id of a server-request card (approval OR question), a pure
/// function of (turn, request id) — shared by `approval_card`, `user_input_card`,
/// and the `serverRequest/resolved` reconciliation so none needs a reverse
/// lookup. Turn-scoped because codex request ids restart at 0 per child process:
/// without the scope, a stale card from a previous child generation would
/// collide with a live one. (The turn-entry `resolve_stale_prompts` sweep is the
/// primary defense; this makes ids honest too.)
pub(super) fn request_part_id(turn: Option<&str>, id: &Value) -> String {
    format!("appr-{}-{id}", turn.unwrap_or("t"))
}

pub(super) fn approval_card(
    turn: Option<&str>,
    method: &str,
    id: &Value,
    params: &Value,
) -> Option<(String, WirePart)> {
    let (tool, input) = if method == "mcpServer/elicitation/request" {
        let empty_schema = params
            .pointer("/requestedSchema/properties")
            .and_then(Value::as_object)
            .is_none_or(serde_json::Map::is_empty);
        if params
            .pointer("/_meta/codex_approval_kind")
            .and_then(Value::as_str)
            != Some("mcp_tool_call")
            || !empty_schema
        {
            return None;
        }
        let server = params["serverName"].as_str()?;
        let name = params
            .pointer("/_meta/tool_name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .or_else(|| params["message"].as_str()?.split('"').nth(1))?;
        (
            format!("{server}:{name}"),
            params
                .pointer("/_meta/tool_params")
                .cloned()
                .unwrap_or_else(|| serde_json::json!({})),
        )
    } else {
        let tool = match method {
            "item/commandExecution/requestApproval" => "bash",
            "item/fileChange/requestApproval" => "edit",
            _ => return None,
        };
        let mut input = serde_json::Map::new();
        for key in ["command", "cwd", "reason", "grantRoot"] {
            if let Some(v) = params.get(key).filter(|v| !v.is_null()) {
                input.insert(key.to_string(), v.clone());
            }
        }
        (tool.to_owned(), Value::Object(input))
    };
    let part_id = request_part_id(turn, id);
    let prompt = WirePrompt {
        kind: "permission".into(),
        tool: Some(tool),
        tool_input: Some(input),
        native_id: Some(id.to_string()),
        ..Default::default()
    };
    Some((part_id.clone(), WirePart::prompt(part_id, prompt)))
}

pub(super) fn user_input_card(
    turn: Option<&str>,
    id: &Value,
    params: &Value,
) -> Option<(String, WirePart)> {
    let questions = params.get("questions").and_then(Value::as_array)?;
    let all_ids: Vec<Value> = questions
        .iter()
        .filter_map(|q| q.get("id").cloned())
        .collect();
    let q = questions
        .iter()
        .find(|q| !q.get("isSecret").and_then(Value::as_bool).unwrap_or(false))?;
    let answered_id = q.get("id").cloned()?;
    let options = q
        .get("options")
        .and_then(Value::as_array)
        .map(|opts| {
            opts.iter()
                .filter_map(|o| {
                    Some(WireQuestionOption {
                        label: o.get("label").and_then(Value::as_str)?.to_string(),
                        description: o
                            .get("description")
                            .and_then(Value::as_str)
                            .map(str::to_string),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let part_id = request_part_id(turn, id);
    let prompt = WirePrompt {
        kind: "question".into(),
        question: q
            .get("question")
            .and_then(Value::as_str)
            .map(str::to_string),
        header: q.get("header").and_then(Value::as_str).map(str::to_string),
        options,
        multi_select: false,
        native_id: Some(id.to_string()),
        tool_input: Some(serde_json::json!({
            "questionIds": all_ids,
            "answeredId": answered_id,
        })),
        ..Default::default()
    };
    Some((part_id.clone(), WirePart::prompt(part_id, prompt)))
}

fn user_input_reply(prompt: &WirePrompt, answer: &PromptAnswer) -> Result<Value> {
    if !answer.approve {
        return Ok(serde_json::json!({ "answers": {} }));
    }
    let note = answer.note.as_deref().filter(|s| !s.trim().is_empty());
    let mut selected: Vec<String> = if !answer.answers.is_empty() {
        let noted = note.map(|note| format!("user_note: {note}"));
        answer.answers.iter().cloned().chain(noted).collect()
    } else if let Some(note) = note {
        vec![note.to_string()]
    } else if !answer.annotations.is_empty() {
        Vec::new()
    } else {
        return Err(anyhow!("select an option (or type an answer) to reply"));
    };
    if !answer.annotations.is_empty() {
        selected = vec![answer.contextualized_answer(answer.plain_answer_text())];
    }
    let tool_input = prompt.tool_input.as_ref();
    let answered_id = tool_input
        .and_then(|t| t.get("answeredId"))
        .cloned()
        .ok_or_else(|| anyhow!("codex question card has no answer id"))?;
    let mut answers = serde_json::Map::new();
    answers.insert(
        json_key(&answered_id),
        serde_json::json!({ "answers": selected }),
    );
    if let Some(ids) = tool_input
        .and_then(|t| t.get("questionIds"))
        .and_then(Value::as_array)
    {
        for qid in ids {
            let key = json_key(qid);
            answers
                .entry(key)
                .or_insert_with(|| serde_json::json!({ "answers": [] }));
        }
    }
    Ok(serde_json::json!({ "answers": Value::Object(answers) }))
}

pub(super) fn plan_card(parts: &[WirePart], assistant_id: &str) -> Option<WirePart> {
    let plan_text = parts
        .iter()
        .find(|p| p.id.starts_with("plan-item-"))
        .and_then(|p| p.text.as_deref())
        .filter(|t| !t.trim().is_empty());
    let card = if let Some(text) = plan_text {
        WirePrompt {
            kind: "plan".into(),
            plan: Some(text.to_string()),
            synthesized: false,
            ..Default::default()
        }
    } else {
        let last_text = parts
            .iter()
            .rev()
            .find(|p| p.kind == "text" && p.text.as_deref().is_some_and(|t| !t.trim().is_empty()))
            .and_then(|p| p.text.as_deref())?;
        let errored = parts.iter().any(|p| {
            p.state
                .as_ref()
                .is_some_and(|s| s.status == "error" && s.error.is_some())
        });
        if !should_synthesize_plan(true, false, errored, last_text) {
            return None;
        }
        WirePrompt {
            kind: "plan".into(),
            plan: Some(last_text.to_string()),
            synthesized: true,
            ..Default::default()
        }
    };
    Some(WirePart::prompt(format!("plan-synth-{assistant_id}"), card))
}

pub(super) fn resolve_card(ctx: &mut Turn<'_>, part_id: &str) {
    if let Some(part) = ctx.sink.parts().iter_mut().find(|p| p.id == part_id) {
        if let Some(prompt) = part.prompt.as_mut() {
            prompt.resolved = true;
        }
    }
}

pub(in crate::codex) async fn answer(
    session: &SessionRef,
    prompt: &WirePrompt,
    answer: &PromptAnswer,
) -> Result<ResumeAction> {
    match prompt.kind.as_str() {
        "plan" => Ok(crate::shared::plan_answer(answer)),
        "question" if prompt.native_id.is_none() => {
            if !answer.approve {
                return Ok(ResumeAction::Handled { plan_mode: None });
            }
            let (text, shown) = answer.as_written(answer.async_question_text(prompt)?);
            session.events.steer(text, shown).await?;
            Ok(ResumeAction::Handled { plan_mode: None })
        }
        "permission" | "question" => {
            reply_to_prompt(session, prompt, answer).await?;
            Ok(ResumeAction::Handled { plan_mode: None })
        }
        other => Err(anyhow!("codex cannot reply to a `{other}` prompt")),
    }
}

async fn reply_to_prompt(
    session: &SessionRef,
    prompt: &WirePrompt,
    answer: &PromptAnswer,
) -> Result<()> {
    if !session.events.is_busy().await {
        session
            .events
            .notify(SessionNote::PromptGone(&answer.prompt_id));
        return Err(anyhow!(
            "this turn is no longer running — its prompt can't be answered"
        ));
    }
    let native = prompt
        .native_id
        .as_deref()
        .ok_or_else(|| anyhow!("codex prompt has no reply id"))?;
    let rpc_id: Value =
        serde_json::from_str(native).map_err(|_| anyhow!("codex prompt reply id is invalid"))?;
    let client = host()
        .client_for(&session.session_id)
        .await
        .ok_or_else(|| anyhow!("Codex app-server is not running — cannot deliver the reply"))?;
    let reply = if prompt.kind == "permission" {
        client.approval_reply(&rpc_id, answer.approve)
    } else {
        user_input_reply(prompt, answer)?
    };
    client.respond(&rpc_id, reply).await
}
