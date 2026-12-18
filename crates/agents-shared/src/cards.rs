use agents_contract::options::PermissionMode;
use agents_contract::transcript::{PromptAnswer, WirePart, WirePrompt};
use agents_contract::ResumeAction;

pub const SKIPPED_QUESTION_MESSAGE: &str =
    "The user skipped this question. Do not retry it or treat it as answered.";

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

pub fn plan_rejected_without_note(answer: &PromptAnswer) -> bool {
    !answer.approve && answer.note.as_deref().is_none_or(|s| s.trim().is_empty())
}

pub fn plan_answer(answer: &PromptAnswer) -> ResumeAction {
    if plan_rejected_without_note(answer) {
        return ResumeAction::Nothing;
    }
    let text = if answer.approve {
        let mut text = "Implement the plan.".to_string();
        if let Some(note) = answer.note.as_deref().filter(|s| !s.trim().is_empty()) {
            text.push_str(&format!("\n\nAdditional guidance: {note}"));
        }
        text
    } else {
        synthesize_resume("plan", answer).0
    };
    ResumeAction::SendMessage {
        text,
        mode: None,
        plan_mode: Some(!answer.approve),
    }
}

pub fn plan_card(assistant_id: &str, plan: &str, synthesized: bool) -> WirePart {
    WirePart::prompt(
        format!("plan-synth-{assistant_id}"),
        WirePrompt {
            kind: "plan".into(),
            plan: Some(plan.to_string()),
            synthesized,
            ..Default::default()
        },
    )
}

pub fn last_text(parts: &[WirePart]) -> Option<&str> {
    parts.iter().rev().find_map(|part| {
        (part.kind == "text")
            .then_some(part.text.as_deref())
            .flatten()
            .filter(|text| !text.trim().is_empty())
    })
}
