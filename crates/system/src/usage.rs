use serde::{Deserialize, Serialize};

use crate::error::{anyhow, Result};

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
