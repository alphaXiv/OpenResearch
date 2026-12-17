use agents_contract::transcript::{WirePart, WirePrompt};

pub(super) fn plan_card(parts: &[WirePart], assistant_id: &str, errored: bool) -> Option<WirePart> {
    let last_text = parts
        .iter()
        .rev()
        .find_map(|part| {
            if part.tool.as_deref() != Some("CreatePlan") {
                return None;
            }
            let state = part.state.as_ref()?;
            (state.status == "completed")
                .then(|| state.input.as_ref()?.get("plan")?.as_str())
                .flatten()
                .filter(|plan| !plan.trim().is_empty())
        })
        .or_else(|| {
            parts.iter().rev().find_map(|part| {
                (part.kind == "text")
                    .then_some(part.text.as_deref())
                    .flatten()
                    .filter(|text| !text.trim().is_empty())
            })
        })?;
    if !agents_shared::should_synthesize_plan(true, false, errored, last_text) {
        return None;
    }
    Some(WirePart::prompt(
        format!("plan-synth-{assistant_id}"),
        WirePrompt {
            kind: "plan".into(),
            plan: Some(last_text.to_string()),
            synthesized: true,
            ..Default::default()
        },
    ))
}
