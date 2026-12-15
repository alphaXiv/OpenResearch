use std::time::Duration;

use serde::Serialize;

use crate::api::{
    ContextUsage, DeliveryState, FlushDue, SteerMessage, Steering, TurnInput, TurnSink, WirePart,
};
use remote::keep::KeptHandle;
use system::error::Result;

pub struct Turn<'a, H = ()> {
    pub input: TurnInput,
    pub sink: &'a mut dyn TurnSink,
    pub steering: Option<Steering>,
    pub harness: H,
}

impl<H> std::ops::Deref for Turn<'_, H> {
    type Target = TurnInput;

    fn deref(&self) -> &TurnInput {
        &self.input
    }
}

impl<H> std::ops::DerefMut for Turn<'_, H> {
    fn deref_mut(&mut self) -> &mut TurnInput {
        &mut self.input
    }
}

impl<H> Turn<'_, H> {
    pub(crate) fn parts(&mut self) -> &mut Vec<WirePart> {
        self.sink.parts()
    }

    pub(crate) fn flush_at(
        &mut self,
        keeper: &KeptHandle,
        offset: u64,
        state: &impl Serialize,
    ) -> Result<()> {
        let state = serde_json::to_value(state)?;
        self.sink.checkpoint(keeper, offset, &state)
    }

    pub(crate) fn maybe_flush_at(
        &mut self,
        keeper: &KeptHandle,
        offset: u64,
        state: &impl Serialize,
    ) {
        match serde_json::to_value(state) {
            Ok(state) => self.sink.maybe_checkpoint(keeper, offset, &state),
            Err(error) => eprintln!("orx up: could not save turn {}: {error:#}", self.turn_id),
        }
    }

    pub(crate) fn flush_due(&self) -> FlushDue {
        self.sink.flush_due()
    }

    pub(crate) fn delivery_state(&self) -> DeliveryState {
        self.sink.delivery()
    }

    pub(crate) fn mark_delivery(&mut self, delivery: DeliveryState) {
        self.sink.mark_delivery(delivery);
    }

    pub(crate) fn persist_delivery(&mut self, delivery: DeliveryState) -> Result<()> {
        self.sink.persist_delivery(delivery)
    }

    pub(crate) fn mark_terminal_failure(&mut self, kind: &str, message: impl Into<String>) {
        self.sink.fail(kind, message.into());
    }

    pub(crate) fn mark_setup_failure(&mut self, kind: &'static str, error: &system::error::Error) {
        self.sink.fail_setup(kind, error);
    }

    pub(crate) fn upsert_part(&mut self, part: WirePart) {
        self.sink.upsert(part);
    }

    pub(crate) fn append_part_text(&mut self, part_id: &str, delta: &str) {
        self.sink.append(part_id, delta);
    }

    pub(crate) fn push_error(&mut self, message: String) {
        self.sink.push_error(message);
    }

    pub(crate) fn report_usage(&mut self, usage: ContextUsage) {
        self.sink.context_usage(usage);
    }

    pub(crate) fn show_retry_status(
        &mut self,
        owner: &str,
        reason: &str,
        attempt: i64,
        max_attempts: Option<i64>,
        next_retry_at: Option<i64>,
    ) {
        self.sink
            .show_retry(owner, reason, attempt, max_attempts, next_retry_at);
    }

    pub(crate) fn clear_retry_status(&mut self) {
        self.sink.clear_retry();
    }

    pub(crate) fn schedule_orx_retry(
        &mut self,
        explicit: Option<Duration>,
    ) -> Option<(u32, Duration)> {
        self.sink.schedule_retry(explicit)
    }

    pub(crate) fn orx_retry_remaining(&self) -> Option<Duration> {
        self.sink.retry_remaining()
    }

    pub(crate) fn record_steer(&mut self, steer: &SteerMessage) {
        self.sink.record_steer(steer);
    }

    pub(crate) fn set_native_session_id(&mut self, native_id: &str) {
        self.input.native_session_id = Some(native_id.to_string());
        self.sink.native_session(Some(native_id));
    }
}
