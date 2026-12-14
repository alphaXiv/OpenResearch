pub(crate) mod adoption;
pub(crate) mod answer;
pub(crate) mod compaction;
pub(crate) mod ctx;
pub(crate) mod env;
pub(crate) mod handoff;
pub(crate) mod interrupt;
pub(crate) mod launch;
pub(crate) mod permissions;
pub(crate) mod restart;
pub(crate) mod sink;
pub(crate) mod slot;
pub(crate) mod steer;
pub(crate) mod subagent;
pub(crate) mod targets;

use serde::Deserialize;
use serde_json::{json, Value};

use crate::local::harness::api::{WireMessage, WirePart};
use crate::local::turns::targets::cap_tool_parts;
use crate::ui_event::UiEvent;
use store::StoredChatMessage;

pub(crate) fn message_event(m: &WireMessage, session_id: &str) -> UiEvent {
    UiEvent::ChatMessage {
        session_id: session_id.to_string(),
        message: m.clone(),
    }
}

pub(crate) fn stored_parts(m: &StoredChatMessage) -> Vec<WirePart> {
    Deserialize::deserialize(&m.parts_json).unwrap_or_else(|error| {
        eprintln!(
            "orx up: message {} of chat {} has unreadable parts, read as none: {error}",
            m.id, m.session_id
        );
        Vec::new()
    })
}

pub(crate) fn stored_to_wire(m: &StoredChatMessage) -> WireMessage {
    let mut message = WireMessage {
        id: m.id.clone(),
        role: m.role.clone(),
        parts: stored_parts(m),
        created_at: m.created_at,
        completed_at: m.completed_at,
        parent_id: m.parent_id.clone(),
    };
    for part in &mut message.parts {
        if part.id == "turn-recovery" {
            classify_turn_failure(part);
        }
    }
    cap_tool_parts(&mut message.parts);
    message
}

pub(crate) fn classify_turn_failure(part: &mut WirePart) {
    let Some(state) = part.state.as_mut() else {
        return;
    };
    let Some((input, message)) = state
        .input
        .as_mut()
        .and_then(Value::as_object_mut)
        .zip(state.error.as_deref())
    else {
        return;
    };
    if input.contains_key("cause") {
        return;
    }
    let kind = input.get("errorKind").and_then(Value::as_str);
    if let Some(cause) = crate::local::harness::failure_cause(kind.unwrap_or_default(), message) {
        input.insert("cause".into(), json!(cause));
    }
}
