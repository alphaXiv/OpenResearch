use agents_contract::{Commit, DeliveryState, Record, Report};
use std::hash::{Hash, Hasher};
use std::time::Duration;

use serde::Serialize;

use std::future::Future;

use agents_contract::transcript::SteerMessage;
use agents_contract::{AgentSpec, TurnFailure, TurnHost, TurnInput, TurnOutcome, TurnResult};
use keeper_client::KeptHandle;
use system::error::{anyhow, Result};

pub struct Turn<'a, H = ()> {
    pub spec: &'a AgentSpec,
    pub input: TurnInput,
    pub sink: &'a mut dyn TurnHost,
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
    pub fn begin(
        spec: &'a AgentSpec,
        input: TurnInput,
        sink: &'a mut dyn TurnHost,
        harness: H,
    ) -> Self {
        Self {
            spec,
            input,
            sink,
            harness,
        }
    }
}

impl<H> Turn<'_, H> {
    pub fn finish(&self, result: Result<()>) -> TurnResult {
        result
            .map(|()| TurnOutcome::Completed)
            .map_err(|error| TurnFailure::adapter(error, self.sink.view().delivery))
    }

    pub async fn back_off(&mut self, reason: &str, explicit: Option<Duration>) -> bool {
        let Some(delay) = self.sink.back_off(reason, explicit) else {
            return false;
        };
        tokio::time::sleep(delay).await;
        true
    }

    pub fn save(&mut self, keeper: &KeptHandle, offset: u64, state: &impl Serialize) -> Result<()> {
        let state = serde_json::to_value(state)?;
        self.sink.commit(Commit::Checkpoint {
            keeper,
            offset,
            state: &state,
        })
    }

    pub fn maybe_save(&mut self, keeper: &KeptHandle, offset: u64, state: &impl Serialize) {
        match serde_json::to_value(state) {
            Ok(state) => {
                if let Err(error) = self.sink.commit(Commit::CheckpointIfDue {
                    keeper,
                    offset,
                    state: &state,
                }) {
                    eprintln!("orx up: could not save turn {}: {error:#}", self.turn_id);
                }
            }
            Err(error) => eprintln!("orx up: could not save turn {}: {error:#}", self.turn_id),
        }
    }

    pub fn mark_delivery(&mut self, delivery: DeliveryState) {
        if let Err(error) = self.sink.record(Record::Delivery(delivery)) {
            eprintln!(
                "orx up: could not record delivery of turn {}: {error:#}",
                self.turn_id
            );
        }
    }

    pub fn set_native_session_id(&mut self, native_id: &str) {
        self.input.native_session_id = Some(native_id.to_string());
        self.sink.report(Report::NativeSessionSeen(native_id));
    }
}

pub fn report_output_limit_hit(
    keeper: &KeptHandle,
    harness: account::telemetry::Harness<'_>,
    method_of_request: impl FnOnce(&str) -> Option<String>,
) {
    let Some(start) = keeper.oversized_message_start() else {
        return;
    };
    let answered_id = start
        .split_once("\"id\":")
        .and_then(|(_, rest)| rest.split(['"', ',', ' ']).find(|part| !part.is_empty()));
    account::telemetry::capture(account::telemetry::Event::AgentOutputLimitHit {
        harness,
        request: answered_id.and_then(method_of_request).as_deref(),
    });
}

pub fn oversized_message_error(agent_name: &str) -> system::error::Error {
    anyhow!(
        "{agent_name} {}. Try again, or start a new chat.",
        keeper_client::OversizedMessage
    )
}

pub async fn within_budget<T>(
    remaining: Option<Duration>,
    what: &str,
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
