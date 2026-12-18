use serde_json::Value;

use super::state::Turn;
use crate::process::host::{host, Client};
use agents_contract::options::PermissionMode;
use agents_contract::transcript::{PromptAnswer, WirePrompt};
use agents_contract::ResumeAction;
use agents_contract::SessionRef;
use system::error::{anyhow, Result};

pub(crate) async fn answer(
    session: &SessionRef,
    prompt: &WirePrompt,
    answer: &PromptAnswer,
) -> Result<ResumeAction> {
    let id = prompt
        .native_id
        .as_deref()
        .ok_or_else(|| anyhow!("This approval is no longer pending"))?;
    let [selected] = answer.answers.as_slice() else {
        return Err(anyhow!("Select an agent permission option"));
    };
    host().answer(&session.session_id, id, selected).await?;
    Ok(ResumeAction::Handled { plan_mode: None })
}

pub(super) fn approve_permissions(ctx: &mut Turn<'_>, client: &Client) -> Result<Vec<String>> {
    if ctx.spec.caps.native_permissions || !client.awaiting_permission() {
        return Ok(Vec::new());
    }
    if ctx.events.permission_mode()? != Some(PermissionMode::Bypass) {
        return Ok(Vec::new());
    }
    let approved = client.approve_pending()?;
    for part in ctx.sink.parts().iter_mut() {
        if let Some(prompt) = part.prompt.as_mut() {
            if let Some((_, choice)) = approved
                .iter()
                .find(|(id, _)| prompt.native_id.as_ref() == Some(id))
            {
                prompt.resolved = true;
                prompt.approved = Some(true);
                prompt.answers = vec![choice.clone()];
            }
        }
    }
    Ok(approved.into_iter().map(|(id, _)| id).collect())
}

pub(super) fn permission_input(tool: &Value) -> Option<Value> {
    if let Some(input) = tool.get("rawInput").filter(|input| input.is_object()) {
        return Some(input.clone());
    }
    tool["content"].as_array()?.iter().find_map(|item| {
        let text = item["content"]["text"].as_str()?;
        serde_json::from_str::<Value>(text)
            .ok()
            .filter(Value::is_object)
    })
}
