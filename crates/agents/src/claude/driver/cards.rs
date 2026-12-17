use serde_json::Value;

use crate::claude::spec::check_full_access;
use crate::contract::{PermissionDecision, SessionRef};
use crate::contract::{ResumeAction, SessionNote};
use crate::shared::{plan_rejected_without_note, synthesize_resume};
use crate::transcript::{PromptAnswer, WirePrompt, WireQuestionOption};
use system::error::{anyhow, Result};

pub(super) fn plan_prompt(name: &str, input: Option<&Value>) -> Option<WirePrompt> {
    if name != "ExitPlanMode" {
        return None;
    }
    let plan = input
        .and_then(|i| i.get("plan"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    Some(WirePrompt {
        kind: "plan".into(),
        plan: Some(plan),
        ..Default::default()
    })
}

fn question_answer_input(prompt: &WirePrompt, answer: &PromptAnswer) -> Result<Value> {
    let mut input = prompt
        .tool_input
        .clone()
        .ok_or_else(|| anyhow!("question input is missing"))?;
    if !answer.approve {
        input["answers"] = serde_json::json!({});
        return Ok(input);
    }
    let text = answer.contextualized_answer(answer.plain_answer_text());
    if text.trim().is_empty() {
        return Err(anyhow!("select an option (or add a note) to answer"));
    }
    let question = prompt
        .question
        .as_deref()
        .ok_or_else(|| anyhow!("question text is missing"))?;
    input["answers"] = serde_json::json!({ question: text });
    Ok(input)
}

pub fn question_prompt(name: &str, input: Option<&Value>) -> Option<WirePrompt> {
    if name != "AskUserQuestion" {
        return None;
    }
    let q = input
        .and_then(|i| i.get("questions"))
        .and_then(Value::as_array)
        .and_then(|qs| qs.first())?;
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
    Some(WirePrompt {
        kind: "question".into(),
        question: q
            .get("question")
            .and_then(Value::as_str)
            .map(str::to_string),
        header: q.get("header").and_then(Value::as_str).map(str::to_string),
        options,
        multi_select: q
            .get("multiSelect")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        ..Default::default()
    })
}

pub(in crate::claude) async fn answer(
    session: &SessionRef,
    prompt: &WirePrompt,
    answer: &PromptAnswer,
) -> Result<ResumeAction> {
    let events = &session.events;
    if let Some(native_id) = &prompt.native_id {
        if !events.is_busy().await {
            events.notify(SessionNote::PromptGone(&answer.prompt_id));
            return Err(anyhow!("this approval is no longer pending"));
        }
        let note = answer.note.as_deref().filter(|s| !s.trim().is_empty());
        return match (prompt.kind.as_str(), answer.approve) {
            ("permission", true) => {
                events.settle_permission(
                    native_id,
                    PermissionDecision::Allow {
                        updated_input: prompt.tool_input.clone(),
                    },
                )?;
                Ok(ResumeAction::Handled { plan_mode: None })
            }
            ("permission", false) => {
                let message = match note {
                    Some(note) => format!(
                        "The user denied this action: {note}. Do not retry it; adjust course."
                    ),
                    None => {
                        "The user denied this action. Do not retry it; adjust course.".to_string()
                    }
                };
                events.settle_permission(native_id, PermissionDecision::Deny { message })?;
                Ok(ResumeAction::Handled { plan_mode: None })
            }
            ("plan", false) => {
                let (message, _) = synthesize_resume("plan", answer);
                events.settle_permission(native_id, PermissionDecision::Deny { message })?;
                Ok(ResumeAction::Handled { plan_mode: None })
            }
            ("plan", true) => {
                let (text, mode) = synthesize_resume("plan", answer);
                check_full_access(mode)?;
                Ok(ResumeAction::SendMessage {
                    text,
                    mode,
                    plan_mode: None,
                })
            }
            ("question", _) => {
                let input = question_answer_input(prompt, answer)?;
                events.settle_permission(
                    native_id,
                    PermissionDecision::Allow {
                        updated_input: Some(input),
                    },
                )?;
                Ok(ResumeAction::Handled { plan_mode: None })
            }
            _ => Err(anyhow!("unsupported prompt kind for a bridge card")),
        };
    }

    if prompt.kind == "permission" && !answer.approve {
        return Ok(ResumeAction::Nothing);
    }
    if prompt.kind == "plan" && plan_rejected_without_note(answer) {
        return Ok(ResumeAction::Nothing);
    }
    let (text, mode) = synthesize_resume(&prompt.kind, answer);
    check_full_access(match mode {
        Some(mode) => Some(mode),
        None => events.permission_mode()?,
    })?;
    if text.trim().is_empty() {
        return Err(anyhow!("no answer provided"));
    }
    Ok(ResumeAction::SendMessage {
        text,
        mode,
        plan_mode: None,
    })
}
