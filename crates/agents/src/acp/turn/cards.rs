use serde_json::Value;

use super::state::Turn;
use crate::acp::process::host::Client;
use system::error::Result;

pub(super) fn approve_permissions(ctx: &mut Turn<'_>, client: &Client) -> Result<Vec<String>> {
    if ctx.harness.is_some() || !client.awaiting_permission() {
        return Ok(Vec::new());
    }
    if ctx.events.permission_id()?.as_deref() != Some("auto-approve") {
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
