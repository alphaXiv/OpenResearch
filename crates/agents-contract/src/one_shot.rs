use std::time::Duration;

#[derive(Debug, Clone, Copy)]
pub struct OneShot<'a> {
    pub profile: Option<&'a str>,
    pub system: &'a str,
    pub prompt: &'a str,
    pub quality: OneShotQuality,
    pub model: Option<&'a str>,
    pub timeout: Duration,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OneShotReply {
    pub text: String,
    pub usage: Option<OneShotUsage>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OneShotUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_usd: Option<f64>,
}

#[derive(Debug)]
pub struct OneShotAuthError;

impl std::fmt::Display for OneShotAuthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Sign-in was refused")
    }
}

impl std::error::Error for OneShotAuthError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OneShotQuality {
    Cheap,
    Standard,
}
