use serde_json::Value;

use crate::api::{PermissionDecision, PromptAnswer, SessionRef, WirePrompt, WireQuestionOption};
use crate::claude::spec::check_full_access;
use crate::options::PermissionMode;
use crate::ResumeAction;
use system::error::{anyhow, Result};

pub fn synthesize_resume(kind: &str, req: &PromptAnswer) -> (String, Option<PermissionMode>) {
    let note = req.note.as_deref().filter(|s| !s.trim().is_empty());
    let chosen = req.resume_mode.as_deref().and_then(PermissionMode::from_id);
    match kind {
        "plan" if req.approve => {
            let mut text = "The user approved the plan. Proceed with implementing it.".to_string();
            if let Some(note) = note {
                text.push_str(&format!("\n\nAdditional guidance: {note}"));
            }
            (text, chosen.or(Some(PermissionMode::Auto)))
        }
        "plan" => {
            let text = note
                .map(|n| format!("Keep refining the plan: {n}"))
                .unwrap_or_else(|| {
                    "The user rejected this plan. Stop planning and wait for \
                     further instructions."
                        .to_string()
                });
            (text, Some(PermissionMode::Plan))
        }
        "permission" => {
            // Approving a blocked tool must resume under a mode that actually
            // *grants* it. Claude's `--permission-mode` is coarse: `acceptEdits`
            // only auto-approves file edits, so it leaves a Bash (or any
            // non-edit) denial in place — the tool is denied again and the card
            // re-appears in a loop. `bypassPermissions` is the only mode that lets the
            // previously-blocked tool through, so that's the default for an
            // approval (a caller can still override via `resume_mode`). Verified
            // against the CLI: acceptEdits re-denies Bash, bypassPermissions clears it.
            let text = "The user approved that action. Continue.".to_string();
            (text, chosen.or(Some(PermissionMode::Bypass)))
        }
        "question" if !req.approve => (SKIPPED_QUESTION_MESSAGE.to_string(), None),
        _ => (req.contextualized_answer(req.plain_answer_text()), None),
    }
}

pub fn should_synthesize_plan(
    plan_mode: bool,
    saw_prompt: bool,
    errored: bool,
    final_text: &str,
) -> bool {
    plan_mode && !saw_prompt && !errored && !final_text.trim().is_empty()
}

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

pub const SKIPPED_QUESTION_MESSAGE: &str =
    "The user skipped this question. Do not retry it or treat it as answered.";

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
            events.resolve_zombie_prompt(&answer.prompt_id);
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
    if prompt.kind == "plan"
        && !answer.approve
        && answer.note.as_deref().is_none_or(|s| s.trim().is_empty())
    {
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
