use crate::contract::DeliveryState;
use crate::options::PermissionMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnOutcome {
    Completed,
}

#[derive(Debug)]
pub struct SetupFailure {
    pub reason: &'static str,
    message: String,
}

impl SetupFailure {
    pub fn tag(reason: &'static str, error: system::error::Error) -> system::error::Error {
        let message = error.to_string();
        error.context(Self { reason, message })
    }
}

impl std::fmt::Display for SetupFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

#[derive(Debug)]
pub struct TurnFailure {
    pub kind: &'static str,
    pub message: String,
    pub delivery: DeliveryState,
}

impl TurnFailure {
    pub fn adapter(error: system::error::Error, delivery: DeliveryState) -> Self {
        Self {
            kind: "adapter_error",
            message: error.to_string(),
            delivery,
        }
    }
}

impl std::fmt::Display for TurnFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for TurnFailure {}

pub type TurnResult = std::result::Result<TurnOutcome, TurnFailure>;

pub enum ResumeAction {
    SendMessage {
        text: String,
        mode: Option<PermissionMode>,
        plan_mode: Option<bool>,
    },
    Handled {
        plan_mode: Option<bool>,
    },
    Nothing,
}

#[derive(Debug, Clone)]
pub struct Adoption {
    pub keep_id: String,
    pub session_id: String,
    pub state: serde_json::Value,
    pub resume_at: Option<u64>,
    pub commands: Vec<(String, String, serde_json::Value)>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum CompactOutcome {
    Native,
    Fallback,
}
