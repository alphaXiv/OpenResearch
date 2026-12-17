use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::contract::{PendingSteer, Report};
use crate::shared::Turn;
use crate::transcript::{
    find_part_mut, upsert_preserving_children, MessagePhase, SteerMessage, WirePart,
};

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct TurnState {
    pub(super) bridge_active: bool,
    pub(super) saw_result: bool,
    pub(super) saw_prompt: bool,
    pub(super) turn_errored: bool,
    pub(super) auth_failed: bool,
    pub(super) usage_limited: bool,
    pub(super) model_limited: bool,
    pub(super) had_activity: bool,
    pub(super) cache_warmed_this_turn: bool,
    pub(super) cache_ttl_seen_this_turn: bool,
    #[serde(skip)]
    pub(super) last_text: String,
    pub(super) native_session_id: Option<String>,
    pub(super) native_message_id: Option<String>,
    pub(super) stream_mid: Option<String>,
    pub(super) sub_stream_mid: std::collections::HashMap<String, String>,
    pub(super) assistant_blocks_seen: HashMap<String, usize>,
    pub(super) pending_tasks: HashMap<String, PendingTask>,
    pub(super) saw_background_task: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PendingTask {
    pub(super) tool_use_id: Option<String>,
}

impl Turn<'_> {
    pub(super) fn pending_steer(
        &mut self,
        sent: impl Fn(&SteerMessage) -> bool,
    ) -> Option<SteerMessage> {
        self.sink.pending_steer(PendingSteer::Unread(&sent))
    }

    pub(super) fn upsert_child(&mut self, parent_id: &str, part: WirePart) {
        self.sink.report(Report::RetryCleared);
        if let Some(parent) = find_part_mut(self.sink.parts(), parent_id) {
            upsert_preserving_children(&mut parent.children, part);
        }
    }

    pub(super) fn append_child_text(
        &mut self,
        parent_id: &str,
        child_id: &str,
        delta: &str,
        make: impl FnOnce() -> WirePart,
    ) {
        self.sink.report(Report::RetryCleared);
        let Some(parent) = find_part_mut(self.sink.parts(), parent_id) else {
            return;
        };
        if !parent.children.iter().any(|p| p.id == child_id) {
            parent.children.push(make());
        }
        if let Some(child) = parent.children.iter_mut().find(|p| p.id == child_id) {
            child.text.get_or_insert_with(String::new).push_str(delta);
        }
    }

    pub(super) fn mark_final_text(&mut self, matches: impl Fn(&WirePart) -> bool) {
        for part in self.sink.parts() {
            if part.kind == "text" {
                part.phase = Some(if matches(part) {
                    MessagePhase::FinalAnswer
                } else {
                    MessagePhase::Commentary
                });
            }
        }
    }

    pub(super) fn usage_prefix(&self) -> String {
        format!("claude-{}:", self.sink.view().usage_attempt)
    }
}
