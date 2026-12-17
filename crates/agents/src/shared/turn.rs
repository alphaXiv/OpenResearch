use std::hash::{Hash, Hasher};
use std::time::Duration;

use serde::Serialize;

use std::future::Future;

use crate::contract::{
    AgentSpec, Steering, TurnFailure, TurnInput, TurnOutcome, TurnResult, TurnSink,
};
use crate::transcript::SteerMessage;
use remote::keep::KeptHandle;
use system::error::{anyhow, Result};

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

impl<'a, H> Turn<'a, H> {
    pub(crate) fn begin(
        spec: &'a AgentSpec,
        input: TurnInput,
        sink: &'a mut dyn TurnSink,
        harness: H,
    ) -> Self {
        let steering = sink.take_steering();
        Self {
            spec,
            input,
            sink,
            steering,
            harness,
        }
    }
}

impl<H> Turn<'_, H> {
    pub(crate) fn finish(&self, result: Result<()>) -> TurnResult {
        result
            .map(|()| TurnOutcome::Completed)
            .map_err(|error| TurnFailure::adapter(error, self.sink.delivery()))
    }

    pub(crate) fn within_budget<T, F: Future<Output = T>>(
        &self,
        what: &str,
        work: F,
    ) -> impl Future<Output = Result<T>> {
        within_retry_budget(self.sink.retry_remaining(), what.to_string(), work)
    }

    pub(crate) async fn back_off(&mut self, reason: &str, explicit: Option<Duration>) -> bool {
        let Some((retry_number, delay)) = self.sink.schedule_retry(explicit) else {
            return false;
        };
        self.sink.show_retry(
            "orx",
            reason,
            retry_number as i64 + 1,
            Some(ORX_MAX_ATTEMPTS as i64),
            Some(system::now_ms() + delay.as_millis() as i64),
        );
        tokio::time::sleep(delay).await;
        true
    }

    pub(crate) fn save(
        &mut self,
        keeper: &KeptHandle,
        offset: u64,
        state: &impl Serialize,
    ) -> Result<()> {
        let state = serde_json::to_value(state)?;
        self.sink.checkpoint(keeper, offset, &state)
    }

    pub(crate) fn maybe_save(&mut self, keeper: &KeptHandle, offset: u64, state: &impl Serialize) {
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

async fn within_retry_budget<T>(
    remaining: Option<Duration>,
    what: String,
    work: impl Future<Output = T>,
) -> Result<T> {
    match remaining {
        Some(remaining) => tokio::time::timeout(remaining, work)
            .await
            .map_err(|_| anyhow!("{what} exceeded the ORX retry budget")),
        None => Ok(work.await),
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
