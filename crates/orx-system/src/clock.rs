use std::time::{Duration, Instant};

pub const CLOCK_JUMP: Duration = Duration::from_secs(30);

const BACKOFF: [Duration; 5] = [
    Duration::from_secs(5),
    Duration::from_secs(15),
    Duration::from_secs(60),
    Duration::from_secs(5 * 60),
    Duration::from_secs(15 * 60),
];

pub trait Clock: Send + Sync {
    fn monotonic(&self) -> Duration;
    fn wall_ms(&self) -> i64;
}

pub struct SystemClock {
    origin: Instant,
}

impl SystemClock {
    pub fn new() -> Self {
        Self {
            origin: Instant::now(),
        }
    }
}

impl Default for SystemClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for SystemClock {
    fn monotonic(&self) -> Duration {
        self.origin.elapsed()
    }

    fn wall_ms(&self) -> i64 {
        now_ms()
    }
}

pub fn backoff(failures: u32) -> Duration {
    let step = usize::try_from(failures.saturating_sub(1)).unwrap_or(usize::MAX);
    BACKOFF[step.min(BACKOFF.len() - 1)]
}

pub struct JumpDetector {
    monotonic: Duration,
    wall_ms: i64,
}

impl JumpDetector {
    pub fn new(clock: &dyn Clock) -> Self {
        Self {
            monotonic: clock.monotonic(),
            wall_ms: clock.wall_ms(),
        }
    }

    pub fn jumped(&mut self, clock: &dyn Clock) -> bool {
        let next = Self::new(clock);
        let monotonic_ms =
            i64::try_from((next.monotonic - self.monotonic).as_millis()).unwrap_or(i64::MAX);
        let skew = (next.wall_ms - self.wall_ms).saturating_sub(monotonic_ms);
        *self = next;
        skew.unsigned_abs() > CLOCK_JUMP.as_millis() as u64
    }
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
