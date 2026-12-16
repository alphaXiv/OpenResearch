use std::hash::{Hash, Hasher};
use std::time::Duration;

use serde::Serialize;

use crate::api::{
    AgentSpec, ContextUsage, DeliveryState, FlushDue, SteerMessage, Steering, TurnInput, TurnSink,
    WirePart,
};
use crate::options::PermissionMode;
use remote::keep::KeptHandle;
use system::error::Result;

pub struct Turn<'a, H = ()> {
    pub spec: &'a AgentSpec,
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

pub const TURN_WATCHDOG: Duration = Duration::from_secs(30 * 60);

pub const ORX_MAX_RETRIES: u32 = 3;
pub const ORX_MAX_ATTEMPTS: u32 = ORX_MAX_RETRIES + 1;
pub const ORX_RETRY_BUDGET: Duration = Duration::from_secs(15);

pub fn orx_retry_delay(
    turn_id: &str,
    retry_number: u32,
    explicit: Option<Duration>,
) -> Option<Duration> {
    if retry_number == 0 || retry_number > ORX_MAX_RETRIES {
        return None;
    }
    let base = Duration::from_secs(1 << (retry_number - 1));
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    turn_id.hash(&mut hasher);
    retry_number.hash(&mut hasher);
    let unit = (hasher.finish() % 10_001) as f64 / 10_000.0;
    let jittered = base.mul_f64(0.75 + unit * 0.5);
    let delay = explicit.unwrap_or(jittered);
    (delay <= ORX_RETRY_BUDGET).then_some(delay)
}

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

#[derive(Debug)]
pub struct SignedOut(pub String);

impl std::fmt::Display for SignedOut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SignedOut {}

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

pub enum Waited<T> {
    Event(T),
    Steer(Box<SteerMessage>),
    Flush,
}

#[derive(Debug, PartialEq, Eq)]
pub enum CompactOutcome {
    Native,
    Fallback,
}
