use std::hash::{Hash, Hasher};
use std::time::Duration;

use serde::Serialize;

use crate::contract::{AgentSpec, Steering, TurnInput, TurnSink};
use crate::transcript::SteerMessage;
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

#[derive(Debug)]
pub struct SignedOut(pub String);

impl std::fmt::Display for SignedOut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SignedOut {}

pub enum Waited<T> {
    Event(T),
    Steer(Box<SteerMessage>),
    Flush,
}
