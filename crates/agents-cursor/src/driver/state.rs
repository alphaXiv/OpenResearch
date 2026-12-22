use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use agents_contract::transcript::MessagePhase;
use agents_contract::Report;
use agents_contract::{TokenCounts, UsageSample};
use agents_shared::Turn;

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

pub(super) fn record_usage(ctx: &mut Turn<'_>, model: Option<&str>, tokens: TokenCounts) {
    let id = format!("cursor-result-{}", ctx.sink.view().usage_attempt);
    ctx.sink.report(Report::Sample(UsageSample {
        id,
        model: model.map(str::to_string),
        provider: None,
        tokens,
        cost_usd: None,
    }));
}

pub(super) fn mark_final_text_tail(ctx: &mut Turn<'_>) {
    let parts = ctx.sink.parts();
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
