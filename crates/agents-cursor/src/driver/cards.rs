use agents_contract::transcript::WirePart;

pub fn proposed_plan(part: &WirePart) -> Option<&str> {
    if part.tool.as_deref() != Some("CreatePlan") {
        return None;
    }
    let state = part.state.as_ref()?;
    (state.status == "completed")
        .then(|| state.input.as_ref()?.get("plan")?.as_str())
        .flatten()
        .filter(|plan| !plan.trim().is_empty())
}

pub(super) fn plan_card(parts: &[WirePart], assistant_id: &str, errored: bool) -> Option<WirePart> {
    let last_text = parts
        .iter()
        .rev()
        .find_map(proposed_plan)
        .or_else(|| agents_shared::last_text(parts))?;
    (!errored).then(|| agents_shared::plan_card(assistant_id, last_text, true))
}
