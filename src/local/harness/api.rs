use serde::{Deserialize, Serialize};
use serde_json::Value;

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
    pub variables: Vec<EnvRequestVar>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swarm_setup: Option<Value>,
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
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrxSource {
    pub kind: OrxKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub post_ids: Vec<i64>,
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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextAnnotation {
    pub text: String,
}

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

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "behavior", rename_all = "lowercase")]
pub enum PermissionDecision {
    Allow {
        #[serde(rename = "updatedInput", skip_serializing_if = "Option::is_none")]
        updated_input: Option<Value>,
    },
    Deny {
        message: String,
    },
}

impl PermissionDecision {
    pub fn deny(message: impl Into<String>) -> Self {
        Self::Deny {
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SteerMessage {
    pub id: String,
    pub display: String,
    pub text: String,
    pub client_turn_id: Option<String>,
    pub orx: Option<OrxSource>,
    pub sent_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryState {
    NotSent,
    Rejected,
    Accepted,
    Unknown,
}

impl DeliveryState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotSent => "not_sent",
            Self::Rejected => "rejected",
            Self::Accepted => "accepted",
            Self::Unknown => "unknown",
        }
    }

    pub fn recovery_action(self) -> &'static str {
        match self {
            Self::NotSent | Self::Rejected => "retry",
            Self::Accepted | Self::Unknown => "continue",
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptAnswer {
    pub session_id: String,
    pub prompt_id: String,
    #[serde(default = "default_true")]
    pub approve: bool,
    #[serde(default)]
    pub resume_mode: Option<String>,
    #[serde(default)]
    pub answers: Vec<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub annotations: Vec<TextAnnotation>,
    #[serde(skip)]
    pub from: Option<String>,
    #[serde(default)]
    pub env: Vec<EnvAnswer>,
}

impl PromptAnswer {
    pub fn plain_answer_text(&self) -> String {
        let note = self.note.as_deref().filter(|note| !note.trim().is_empty());
        let mut text = if self.answers.is_empty() {
            note.unwrap_or_default().to_string()
        } else {
            self.answers.join(", ")
        };
        if !self.answers.is_empty() {
            if let Some(note) = note {
                text.push_str(&format!("\n\n{note}"));
            }
        }
        text
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EnvScope {
    Global,
    Project,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvRequestVar {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default = "default_true")]
    pub secret: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub example: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved_to: Option<EnvScope>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvAnswer {
    pub name: String,
    pub value: String,
    pub scope: EnvScope,
    #[serde(default)]
    pub mismatched: bool,
}

impl std::fmt::Debug for EnvAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EnvAnswer")
            .field("name", &self.name)
            .field("scope", &self.scope)
            .finish_non_exhaustive()
    }
}

fn default_true() -> bool {
    true
}
