use super::schema::native_invocation_identities;
use super::Store;
use diesel::prelude::*;
use diesel::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use system::error::{anyhow, Result};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InvocationIdentity {
    pub harness: String,
    pub model: String,
    pub provider: Option<String>,
}

pub fn valid_model_label(label: &str) -> bool {
    let trimmed = label.trim();
    let lower = trimmed.to_ascii_lowercase();
    !trimmed.is_empty()
        && trimmed.encode_utf16().count() <= 256
        && !label.chars().any(|c| c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'))
        && !trimmed.contains('\\')
        && !lower.starts_with("arn:")
        && !lower.contains("//")
        && !lower.starts_with("file:")
        && ![":file:", "=file:", "@file:"]
            .iter()
            .any(|prefix| lower.contains(prefix))
        && !trimmed.split(|c: char| c.is_whitespace() || [':', '=', '@', '('].contains(&c)).any(|part| {
            part.starts_with(['/', '\\', '~'])
                || part.starts_with("./")
                || part.starts_with("../")
                || part.starts_with(".\\")
                || part.starts_with("..\\")
        })
}

impl InvocationIdentity {
    pub fn validate(&self) -> Result<()> {
        if !["claude-code", "codex", "opencode", "cursor", "antigravity"]
            .contains(&self.harness.as_str())
        {
            return Err(anyhow!("Invalid invoking harness"));
        }
        for label in std::iter::once(self.model.as_str()).chain(self.provider.as_deref()) {
            if !valid_model_label(label) {
                return Err(anyhow!("Invalid invoking model/provider"));
            }
        }
        Ok(())
    }
}

impl Store {
    pub fn native_invocation_identity(
        &self,
        harness: &str,
        call_id: &str,
    ) -> Result<Option<InvocationIdentity>> {
        let json: Option<Value> = native_invocation_identities::table
            .find((harness, call_id))
            .select(native_invocation_identities::identity_json)
            .first(&mut *self.conn())
            .optional()?;
        Ok(json.map(serde_json::from_value).transpose()?)
    }
}
