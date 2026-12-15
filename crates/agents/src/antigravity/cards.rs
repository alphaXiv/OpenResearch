use serde_json::Value;

use super::events::apply_text_edits;
use crate::acp::Turn;
use crate::api::{WirePart, WirePrompt, WireQuestionOption};

pub(super) fn permission_choice(prompt: &WirePrompt, approve: bool) -> Option<String> {
    let kind = if approve { "allow_once" } else { "reject_once" };
    prompt
        .native_choices
        .iter()
        .find(|choice| choice.kind == kind)
        .map(|choice| choice.id.clone())
}

pub(crate) fn question_shown_before(ctx: &mut Turn<'_>, tool_part: &str) -> bool {
    if ctx.sink.parts().iter().any(|part| part.id == tool_part) {
        return false;
    }
    ctx.events.saved_parts().map_or_else(
        |error| {
            eprintln!(
                "orx up: could not check whether Antigravity question {tool_part} was already shown: {error:#}"
            );
            true
        },
        |saved| saved.iter().any(|part| part.id == tool_part),
    )
}

pub(crate) fn question_parts(
    tool_id: &str,
    input: Option<&Value>,
    prior: &[WirePart],
) -> Vec<WirePart> {
    input
        .and_then(|input| input["questions"].as_array())
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(index, question)| {
            let text = question["question"].as_str()?;
            let id = format!("acp-question-{tool_id}-{index}");
            let prompt = prior
                .iter()
                .find(|part| part.id == id)
                .and_then(|part| part.prompt.clone())
                .unwrap_or_else(|| WirePrompt {
                    kind: "question".into(),
                    question: Some(text.to_owned()),
                    options: question["options"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .map(|label| WireQuestionOption {
                            label: match label.strip_prefix("(Recommended)") {
                                Some(rest) => format!("{} (Recommended)", rest.trim_start()),
                                None => label.to_owned(),
                            },
                            description: None,
                        })
                        .collect(),
                    multi_select: question["is_multi_select"].as_bool().unwrap_or(false),
                    ..Default::default()
                });
            Some(WirePart::prompt(id, prompt))
        })
        .collect()
}

pub(super) fn plan_card(parts: &[WirePart], assistant_id: &str) -> Option<WirePart> {
    let artifact = parts.iter().rev().find_map(|part| {
        let input = part.state.as_ref()?.input.as_ref()?;
        (input.pointer("/ArtifactMetadata/RequestFeedback") == Some(&Value::Bool(true)))
            .then(|| input["Content"].as_str())
            .flatten()
            .filter(|plan| !plan.trim().is_empty())
    });
    let plan = match artifact {
        Some(plan) => plan,
        None => {
            let last_text = parts.iter().rev().find_map(|part| {
                (part.kind == "text")
                    .then_some(part.text.as_deref())
                    .flatten()
                    .filter(|text| !text.trim().is_empty())
            })?;
            if !crate::should_synthesize_plan(true, false, false, last_text) {
                return None;
            }
            last_text
        }
    };
    Some(WirePart::prompt(
        format!("plan-synth-{assistant_id}"),
        WirePrompt {
            kind: "plan".into(),
            plan: Some(plan.to_string()),
            synthesized: true,
            ..Default::default()
        },
    ))
}

pub(super) fn drop_question_fallback(ctx: &mut Turn<'_>) {
    let parts: &[WirePart] = ctx.sink.parts();
    let asks =
        |part: &WirePart| part.kind == "tool" && part.tool.as_deref() == Some("AskUserQuestion");
    let Some(first) = parts.iter().position(asks) else {
        return;
    };
    let after = &parts[first..];
    let asked: Vec<&Value> = after
        .iter()
        .filter(|part| asks(part))
        .filter_map(|part| part.state.as_ref()?.input.as_ref()?["questions"].as_array())
        .flatten()
        .collect();
    let is_fallback_line = |line: &str| {
        let line = line.trim();
        let option = line
            .strip_prefix("- [")
            .and_then(|rest| rest.split_once("] "))
            .filter(|(number, _)| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
            .map(|(_, option)| option);
        line.is_empty()
            || asked.iter().any(|question| {
                question["question"].as_str() == Some(line)
                    || option.is_some_and(|option| {
                        question["options"].as_array().is_some_and(|options| {
                            options.iter().any(|item| item.as_str() == Some(option))
                        })
                    })
            })
    };
    let edits = after
        .iter()
        .filter(|part| part.kind == "text")
        .filter_map(|part| {
            let text = part.text.as_deref()?;
            let kept = text
                .lines()
                .skip_while(|line| is_fallback_line(line))
                .collect::<Vec<_>>()
                .join("\n");
            (kept.trim() != text.trim()).then(|| (part.id.clone(), kept.trim().to_string()))
        })
        .collect();
    apply_text_edits(ctx, edits);
}
