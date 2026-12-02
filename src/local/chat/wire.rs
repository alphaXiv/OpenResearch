use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::attachments::TextAnnotation;
use super::targets::cap_tool_parts;
use super::{delegation, env_request, handoff};
use crate::error::Result;
use crate::store::{Store, StoredChatMessage, StoredChatSession};

pub fn find_part_mut<'a>(parts: &'a mut [WirePart], id: &str) -> Option<&'a mut WirePart> {
    for part in parts.iter_mut() {
        if part.id == id {
            return Some(part);
        }
        if let Some(found) = find_part_mut(&mut part.children, id) {
            return Some(found);
        }
    }
    None
}

pub fn upsert_preserving_children(parts: &mut Vec<WirePart>, mut part: WirePart) {
    match parts.iter_mut().find(|p| p.id == part.id) {
        Some(existing) => {
            part.phase = part.phase.or(existing.phase);
            if part.children.is_empty() {
                part.children = std::mem::take(&mut existing.children);
            }
            if let (Some(incoming), Some(previous)) = (part.state.as_mut(), existing.state.as_ref())
            {
                if let (Some(incoming_input), Some(previous_input)) = (
                    incoming.input.as_mut().and_then(Value::as_object_mut),
                    previous.input.as_ref(),
                ) {
                    for key in [
                        "runTargetIds",
                        "runTargetIdsAuthoritative",
                        "experimentTargetIds",
                        "experimentTargetIdsAuthoritative",
                        "targetIds",
                    ] {
                        if !incoming_input.contains_key(key) {
                            if let Some(value) = previous_input.get(key) {
                                incoming_input.insert(key.into(), value.clone());
                            }
                        }
                    }
                }
            }
            *existing = part;
        }
        None => parts.push(part),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireToolState {
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireQuestionOption {
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WirePrompt {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub native_choices: Vec<NativePermissionChoice>,
    pub kind: String,
    #[serde(default)]
    pub resolved: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    #[serde(default)]
    pub synthesized: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_input: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub question: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub options: Vec<WireQuestionOption>,
    #[serde(default)]
    pub multi_select: bool,
    #[serde(default)]
    pub plan_exit: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_id: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub answers: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub annotations: Vec<TextAnnotation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_by: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variables: Vec<env_request::EnvRequestVar>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessagePhase {
    Commentary,
    FinalAnswer,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WirePart {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phase: Option<MessagePhase>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<WireToolState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt: Option<WirePrompt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<WirePart>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orx: Option<OrxSource>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrxKind {
    Task,
    Message,
    Answer,
    Question,
    Run,
    Monitoring,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrxSource {
    pub kind: OrxKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrxDisplay {
    pub text: String,
    pub source: OrxSource,
}

impl WirePart {
    pub fn text(id: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            kind: "text".into(),
            text: Some(text.into()),
            tool: None,
            state: None,
            prompt: None,
            phase: None,
            children: Vec::new(),
            orx: None,
        }
    }

    pub fn reasoning(id: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            kind: "reasoning".into(),
            ..Self::text(id, text)
        }
    }

    pub fn image(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            kind: "image".into(),
            ..Self::text(id, name)
        }
    }

    pub fn annotation(id: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            kind: "annotation".into(),
            ..Self::text(id, text)
        }
    }

    pub fn steer(id: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            kind: "steer".into(),
            ..Self::text(id, text)
        }
    }

    pub fn tool(
        id: impl Into<String>,
        tool: impl Into<String>,
        status: impl Into<String>,
        error: Option<String>,
    ) -> Self {
        Self {
            id: id.into(),
            kind: "tool".into(),
            text: None,
            tool: Some(tool.into()),
            state: Some(WireToolState {
                status: status.into(),
                input: None,
                output: None,
                error,
                title: None,
            }),
            prompt: None,
            phase: None,
            children: Vec::new(),
            orx: None,
        }
    }

    pub fn prompt(id: impl Into<String>, prompt: WirePrompt) -> Self {
        Self {
            id: id.into(),
            kind: "prompt".into(),
            text: None,
            tool: None,
            state: None,
            prompt: Some(prompt),
            phase: None,
            children: Vec::new(),
            orx: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativePermissionChoice {
    pub id: String,
    pub label: String,
    pub kind: String,
}

pub const ORX_MESSAGE_PREFIX: &str = "[orx] ";

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ContextUsage {
    pub used_tokens: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compact_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_ttl_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_warmed_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WireMessage {
    pub id: String,
    pub role: String,
    pub parts: Vec<WirePart>,
    pub created_at: i64,
    pub completed_at: Option<i64>,
    #[serde(default)]
    pub parent_id: Option<String>,
}

pub fn session_json(s: &StoredChatSession, busy: bool) -> Value {
    session_json_with(Store::open().ok().as_ref(), s, busy)
}

pub fn session_json_with(store: Option<&Store>, s: &StoredChatSession, busy: bool) -> Value {
    let delegate = store
        .map(|store| {
            delegation::session_links(store, s).unwrap_or_else(|error| {
                eprintln!("orx up: delegate of {}: {error}", s.id);
                Value::Null
            })
        })
        .unwrap_or_default();
    let acp = s
        .harness
        .starts_with("acp:")
        .then(|| store?.acp_session_state(&s.id).ok().flatten())
        .flatten();
    let pending_handoff = acp.is_some()
        && store
            .and_then(|store| handoff::position_for(store, s).ok())
            .is_some_and(|position| position.switched);
    let native_configuration = acp
        .as_ref()
        .filter(|_| !pending_handoff)
        .map(|state| &state.configuration);
    let context_usage = s
        .context_usage_json
        .as_deref()
        .and_then(|j| serde_json::from_str::<Value>(j).ok());
    let native_model = native_configuration.and_then(crate::local::harness::acp::current_model);
    let native_models = native_configuration
        .map(|configuration| {
            let mut models = json!(crate::local::harness::acp::advertised_models(configuration));
            crate::local::model_routes::name_models(&s.harness, &mut models);
            models
        })
        .filter(|models| models.as_array().is_some_and(|models| !models.is_empty()));
    let pending_project = store
        .and_then(|store| store.chat_project_move(&s.id).ok().flatten())
        .map(|waiting| {
            json!({
                "name": waiting.name,
                "path": waiting.path,
                "proposal": waiting.proposal,
                "requestedAt": waiting.requested_at,
            })
        });
    let limit_timer_stopped = store.and_then(|store| {
        store
            .chat_limit_timer_stopped(&s.id)
            .map_err(|error| eprintln!("orx up: limit timer of {}: {error}", s.id))
            .ok()
    });
    json!({
        "id": s.id,
        "projectId": s.project_id,
        "pendingProject": pending_project,
        "harness": s.harness,
        "profile": s.profile_id,
        "harnessName": acp.as_ref().map(|state| state.launch.name.as_str()),
        "harnessOptions": acp.as_ref().map(|_| crate::local::harness::acp::approval_options()),
        "nativeConfiguration": native_configuration,
        "nativeModels": native_models,
        "title": s.title,
        "titleSource": s.title_source,
        "model": native_model.or(s.model.as_deref().filter(|m| crate::local::harness::concrete_model(m))),
        "serviceTier": s.service_tier,
        "permissionMode": crate::local::harness::effective_permission_id(
            &s.harness,
            s.permission_mode.as_deref(),
        ),
        "planMode": s.plan_mode,
        "reasoningLevel": s.reasoning_level,
        "archived": s.archived,
        "createdAt": s.created_at,
        "updatedAt": s.updated_at,
        "busy": busy,
        "contextUsage": context_usage,
        "activeLeafId": s.active_leaf_id,
        "sideParentSessionId": s.side_parent_session_id,
        "delegate": delegate,
        "goal": s.goal,
        "limitTimerStopped": limit_timer_stopped,
    })
}

pub(crate) fn project_model(value: &mut Value, session: &StoredChatSession, catalog: &Value) {
    if value["model"]
        .as_str()
        .is_some_and(crate::local::harness::concrete_model)
    {
        return;
    }
    value["model"] = json!(crate::local::harness::catalog_default(
        catalog,
        &session.harness,
        session.profile_id.as_deref()
    ));
}

pub(super) fn message_json(m: &WireMessage, session_id: &str) -> Value {
    json!({ "sessionId": session_id, "message": m })
}

pub(crate) fn stored_to_wire(m: &StoredChatMessage) -> WireMessage {
    let mut message = WireMessage {
        id: m.id.clone(),
        role: m.role.clone(),
        parts: serde_json::from_str(&m.parts_json).unwrap_or_default(),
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

pub(super) fn classify_turn_failure(part: &mut WirePart) {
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

pub fn list_messages(session_id: &str) -> Result<Vec<WireMessage>> {
    let store = Store::open()?;
    Ok(store
        .list_chat_messages(session_id)?
        .iter()
        .map(stored_to_wire)
        .collect())
}
