use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PermissionMode {
    Ask,
    AcceptEdits,
    Plan,
    Auto,
    Bypass,
}

impl PermissionMode {
    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "ask" | "manual" | "default" => Some(PermissionMode::Ask),
            "accept-edits" | "acceptEdits" => Some(PermissionMode::AcceptEdits),
            "plan" => Some(PermissionMode::Plan),
            "auto" | "approve-for-me" => Some(PermissionMode::Auto),
            "bypass" | "bypassPermissions" | "full-access" | "auto-approve" => {
                Some(PermissionMode::Bypass)
            }
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OptionChoice {
    pub id: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

impl OptionChoice {
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            description: None,
        }
    }

    pub fn described(
        id: impl Into<String>,
        label: impl Into<String>,
        description: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            description: Some(description.into()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum PlanActivation {
    Permission,
    Command,
}

pub const REASONING_DEFAULT_ID: &str = "default";

fn reasoning_label(id: &str) -> String {
    match id {
        "xhigh" => "XHigh".to_string(),
        other => title_case(other),
    }
}

pub fn reasoning_tiers(ids: &[&str]) -> Vec<OptionChoice> {
    ids.iter()
        .filter(|id| **id != REASONING_DEFAULT_ID)
        .map(|id| OptionChoice::new(*id, reasoning_label(id)))
        .collect()
}

pub fn reasoning_choices(ids: &[&str]) -> Vec<OptionChoice> {
    std::iter::once(OptionChoice::new(REASONING_DEFAULT_ID, "Default"))
        .chain(reasoning_tiers(ids))
        .collect()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HarnessOptions {
    pub permission_modes: Vec<OptionChoice>,
    pub default_permission_mode: Option<String>,
    pub plan_activation: Option<PlanActivation>,
    pub reasoning_levels: Vec<OptionChoice>,
    pub default_reasoning_level: Option<String>,
}

impl HarnessOptions {
    pub fn none() -> Self {
        Self::default()
    }

    pub fn with_permission_choices(
        mut self,
        modes: Vec<OptionChoice>,
        default: &'static str,
        plan_activation: PlanActivation,
    ) -> Self {
        self.permission_modes = modes;
        self.default_permission_mode = Some(default.into());
        self.plan_activation = Some(plan_activation);
        self
    }

    pub fn with_reasoning_levels(mut self, ids: &[&str]) -> Self {
        self.reasoning_levels = reasoning_choices(ids);
        self.default_reasoning_level = Some(REASONING_DEFAULT_ID.to_string());
        self
    }

    pub fn permission_mode(&self, id: &str) -> Option<PermissionMode> {
        self.permission_modes
            .iter()
            .any(|choice| choice.id == id)
            .then(|| PermissionMode::from_id(id))
            .flatten()
    }

    pub fn effective_permission_id(&self, stored: Option<&str>) -> Option<String> {
        if let Some(id) = stored.filter(|id| self.permission_modes.iter().any(|c| c.id == *id)) {
            return Some(id.to_string());
        }
        self.default_permission_mode.clone()
    }

    pub fn permission_id_for_mode(&self, mode: PermissionMode) -> Option<String> {
        self.permission_modes
            .iter()
            .find(|choice| PermissionMode::from_id(&choice.id) == Some(mode))
            .map(|choice| choice.id.clone())
    }
}

pub(crate) fn title_case(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}
