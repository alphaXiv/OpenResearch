use serde::{Deserialize, Serialize};

use crate::error::{anyhow, Result};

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

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TokenUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
}

impl TokenUsage {
    pub fn validate(&self) -> Result<()> {
        const MAX: u64 = 9_007_199_254_740_991;
        if self
            .counters()
            .into_iter()
            .flatten()
            .any(|value| value > MAX)
            || self.total().is_some_and(|total| total > MAX)
            || self.input_tokens.is_some_and(|input| {
                self.cache_read_tokens.unwrap_or(0) + self.cache_write_tokens.unwrap_or(0) > input
            })
            || self
                .output_tokens
                .is_some_and(|output| self.reasoning_tokens.unwrap_or(0) > output)
        {
            return Err(anyhow!("Invalid native token counters"));
        }
        Ok(())
    }

    pub fn total(&self) -> Option<u64> {
        self.input_tokens?.checked_add(self.output_tokens?)
    }

    pub fn counters(&self) -> [Option<u64>; 5] {
        [
            self.input_tokens,
            self.output_tokens,
            self.cache_read_tokens,
            self.cache_write_tokens,
            self.reasoning_tokens,
        ]
    }

    pub fn since(&self, earlier: &TokenUsage) -> TokenUsage {
        let sub = |now: Option<u64>, before: Option<u64>| now?.checked_sub(before?);
        TokenUsage {
            input_tokens: sub(self.input_tokens, earlier.input_tokens),
            output_tokens: sub(self.output_tokens, earlier.output_tokens),
            cache_read_tokens: sub(self.cache_read_tokens, earlier.cache_read_tokens),
            cache_write_tokens: sub(self.cache_write_tokens, earlier.cache_write_tokens),
            reasoning_tokens: sub(self.reasoning_tokens, earlier.reasoning_tokens),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(rename = "Money")]
pub struct Cost {
    pub micros: u64,
    pub currency: String,
}

impl Cost {
    pub fn of(amount: f64, currency: &str) -> Option<Self> {
        let currency = currency.trim().to_ascii_uppercase();
        (amount.is_finite() && amount >= 0.0 && !currency.is_empty()).then(|| Self {
            micros: (amount * 1e6).round() as u64,
            currency,
        })
    }

    pub fn since(&self, earlier: &Cost) -> Option<Cost> {
        (self.currency == earlier.currency)
            .then(|| self.micros.checked_sub(earlier.micros))
            .flatten()
            .map(|micros| Cost {
                micros,
                currency: self.currency.clone(),
            })
    }
}
