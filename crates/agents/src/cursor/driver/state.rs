use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::contract::Report;
use crate::contract::{TokenCounts, UsageSample};
use crate::shared::Turn;
use crate::transcript::MessagePhase;

#[derive(Default, Serialize, Deserialize)]
pub(super) struct TurnState {
    pub(super) log_path: PathBuf,
    pub(super) init_model: Option<String>,
    pub(super) executed: bool,
    pub(super) native_session_id: Option<String>,
    pub(super) text_part_id: Option<String>,
    pub(super) reasoning_part_id: Option<String>,
    pub(super) streamed_current: bool,
    pub(super) text_seq: usize,
    pub(super) text_len_before_delta: Option<usize>,
    pub(super) turn_errored: bool,
    pub(super) saw_result: bool,
}

impl Turn<'_> {
    pub(super) fn record_usage(&mut self, model: Option<&str>, tokens: TokenCounts) {
        let id = format!("cursor-result-{}", self.sink.view().usage_attempt);
        self.sink.report(Report::Sample(UsageSample {
            id,
            model: model.map(str::to_string),
            provider: None,
            tokens,
            cost_usd: None,
        }));
    }

    pub(super) fn mark_final_text_tail(&mut self) {
        let parts = self.sink.parts();
        let tail = parts
            .iter()
            .rev()
            .take_while(|part| matches!(part.kind.as_str(), "text" | "reasoning"))
            .count();
        let start = parts.len() - tail;
        for (index, part) in parts.iter_mut().enumerate() {
            if part.kind == "text" {
                part.phase = Some(if index >= start {
                    MessagePhase::FinalAnswer
                } else {
                    MessagePhase::Commentary
                });
            }
        }
    }
}
