use serde::de::value::{Error, StrDeserializer};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::time::{Duration, SystemTime};
use supervisor_shared::messages::RunState;

const RECEIPT_WAIT: Duration = Duration::from_secs(120);

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub(crate) enum JobState {
    Pending,
    Configuring,
    Running,
    Completing,
    Suspended,
    Completed,
    Cancelled,
    Failed,
    Timeout,
    OutOfMemory,
    NodeFail,
    Preempted,
    BootFail,
    Deadline,
    Revoked,
    Forgotten,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct EndedJob {
    pub job: String,
    pub state: JobState,
    pub since: SystemTime,
}

impl JobState {
    pub fn parse(text: &str) -> Option<Self> {
        let name = text.split_whitespace().next()?.trim_end_matches('+');
        Self::deserialize(StrDeserializer::<Error>::new(name)).ok()
    }

    pub fn has_ended(self) -> bool {
        !matches!(
            self,
            Self::Pending | Self::Configuring | Self::Running | Self::Completing | Self::Suspended
        )
    }

    pub fn run_state_without_receipt(self, since_end: Duration) -> RunState {
        if self.has_ended() && since_end < RECEIPT_WAIT {
            return RunState::Unreconciled {
                detail: "awaiting receipt visibility after scheduler terminal".into(),
            };
        }
        match self {
            Self::Pending | Self::Configuring => RunState::Starting { reason: None },
            Self::Running | Self::Completing | Self::Suspended => RunState::Running,
            Self::Cancelled => RunState::Cancelled {
                reason: "scheduler cancelled; no receipt".into(),
            },
            Self::Failed
            | Self::Timeout
            | Self::OutOfMemory
            | Self::NodeFail
            | Self::Preempted
            | Self::BootFail
            | Self::Deadline
            | Self::Revoked => RunState::Failed {
                reason: format!("scheduler {self}; no receipt"),
            },
            Self::Completed => RunState::Lost {
                reason: "no receipt".into(),
            },
            Self::Forgotten => RunState::Lost {
                reason: "Slurm no longer knows this job, and it left no result".into(),
            },
        }
    }
}

impl fmt::Display for JobState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.serialize(formatter)
    }
}
