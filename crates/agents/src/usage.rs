use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::registry::lookup as agent;
use agents_contract::usage::{PlanError, Read};
pub use agents_contract::usage::{PlanUsage, Reader};
use agents_contract::Harness;
use agents_shared::accounts::usage::provider_plan;

pub const STALE_AFTER: Duration = Duration::from_secs(60);

pub static PLANS: LazyLock<Plans> = LazyLock::new(Plans::default);

pub fn reader(entry: &Value) -> Option<Reader> {
    let harness: Harness = entry["id"].as_str()?.parse().ok()?;
    let provider = agent(&harness)?.spec().plan_provider?;
    let api_key = matches!(
        entry["authMethod"].as_str(),
        Some("apiKey" | "thirdParty" | "local")
    );
    if api_key
        || entry["authState"] == "needsLogin"
        || entry["installed"] == false
        || entry["off"] == true
    {
        return None;
    }
    Some(Reader {
        harness,
        profile: entry["profile"]["id"].as_str().map(str::to_string),
        bin: PathBuf::from(entry["binPath"].as_str()?),
        version: entry["version"].as_str().and_then(|line| {
            line.split_whitespace()
                .find(|word| word.starts_with(|c: char| c.is_ascii_digit()))
                .map(str::to_string)
        }),
        plan: entry["plan"]
            .as_str()
            .map(|plan| provider_plan(provider, plan)),
        email: entry["account"].as_str().map(str::to_string),
        subscription: entry["authMethod"] == "oauth" && entry["authState"] == "ready",
    })
}

pub fn home(reader: &Reader) -> system::error::Result<Option<PathBuf>> {
    reader
        .profile
        .as_deref()
        .map(|id| crate::profiles::home(id, &reader.harness))
        .transpose()
}

async fn read(reader: &Reader) -> Read {
    let home = match home(reader) {
        Ok(home) => home,
        Err(error) => return Read::Failed(format!("{error:#}")),
    };
    match agent(&reader.harness) {
        Some(agent) => agent.read_plan(reader, home).await,
        None => Read::Unsupported,
    }
}

#[derive(Default)]
pub struct Plans(Mutex<State>);

#[derive(Default)]
struct State {
    settled: bool,
    sweeping: bool,
    swept_at: Option<Instant>,
    slots: Vec<Slot>,
}

struct Slot {
    reader: Reader,
    usage: Option<PlanUsage>,
    attempted_at: Option<Instant>,
    reading: bool,
    deferred: bool,
}

impl Slot {
    fn due(&self, now: Instant, force: bool) -> bool {
        !self.reading
            && (force
                || self
                    .attempted_at
                    .is_none_or(|at| now.duration_since(at) >= STALE_AFTER))
    }

    fn until_stale(&self, now: Instant) -> Duration {
        let since = match self.attempted_at {
            Some(at) if !self.reading => now.duration_since(at),
            _ => Duration::ZERO,
        };
        STALE_AFTER.saturating_sub(since)
    }
}

impl Plans {
    pub fn report(&self) -> Option<Vec<PlanUsage>> {
        let state = self.0.lock().unwrap();
        let unread = state
            .slots
            .iter()
            .any(|slot| slot.usage.is_none() && slot.attempted_at.is_none());
        (state.settled && !unread).then(|| {
            let mut plans = state
                .slots
                .iter()
                .filter_map(|slot| slot.usage.clone())
                .collect::<Vec<_>>();
            plans.sort_by(|a, b| {
                (a.profile.is_some(), &a.harness, &a.profile).cmp(&(
                    b.profile.is_some(),
                    &b.harness,
                    &b.profile,
                ))
            });
            plans
        })
    }

    pub fn accounts_changed(&self) {
        self.0.lock().unwrap().swept_at = None;
    }

    pub fn begin_sweep(&self, now: Instant, force: bool) -> Option<Sweep<'_>> {
        let mut state = self.0.lock().unwrap();
        let due = force
            || state
                .swept_at
                .is_none_or(|at| now.duration_since(at) >= STALE_AFTER);
        if state.sweeping || !due {
            return None;
        }
        state.sweeping = true;
        state.swept_at = Some(now);
        Some(Sweep(self))
    }

    pub fn sync(&self, readers: Vec<Reader>) {
        let mut state = self.0.lock().unwrap();
        let mut slots = std::mem::take(&mut state.slots);
        state.slots = readers
            .into_iter()
            .map(|reader| {
                let kept = slots
                    .iter()
                    .position(|slot| slot.reader.is(&reader.harness, reader.profile.as_deref()))
                    .map(|at| slots.swap_remove(at));
                match kept {
                    Some(slot) if slot.reader.same_account(&reader) => Slot { reader, ..slot },
                    Some(slot) => Slot {
                        reader,
                        usage: None,
                        attempted_at: None,
                        ..slot
                    },
                    None => Slot {
                        reader,
                        usage: None,
                        attempted_at: None,
                        reading: false,
                        deferred: false,
                    },
                }
            })
            .collect();
    }

    pub fn claim(
        &self,
        account: Option<(&Harness, Option<&str>)>,
        now: Instant,
        force: bool,
    ) -> Vec<Reader> {
        let mut state = self.0.lock().unwrap();
        state
            .slots
            .iter_mut()
            .filter(|slot| {
                account.is_none_or(|(harness, profile)| slot.reader.is(harness, profile))
                    && slot.due(now, force)
            })
            .map(|slot| {
                slot.reading = true;
                slot.deferred = false;
                slot.reader.clone()
            })
            .collect()
    }

    pub fn defer(
        &self,
        harness: &Harness,
        profile: Option<&str>,
        now: Instant,
    ) -> Option<Duration> {
        let mut state = self.0.lock().unwrap();
        let slot = state
            .slots
            .iter_mut()
            .find(|slot| slot.reader.is(harness, profile))?;
        if slot.deferred {
            return None;
        }
        slot.deferred = true;
        Some(slot.until_stale(now))
    }

    pub fn still_deferred(
        &self,
        harness: &Harness,
        profile: Option<&str>,
        now: Instant,
    ) -> Option<Duration> {
        let state = self.0.lock().unwrap();
        let slot = state
            .slots
            .iter()
            .find(|slot| slot.reader.is(harness, profile) && slot.deferred)?;
        Some(slot.until_stale(now))
    }

    pub fn reader(&self, harness: &Harness, profile: Option<&str>) -> Option<Reader> {
        let state = self.0.lock().unwrap();
        let slot = state
            .slots
            .iter()
            .find(|slot| slot.reader.is(harness, profile))?;
        Some(slot.reader.clone())
    }

    fn finish(
        &self,
        reader: &Reader,
        read: Read,
        now: Instant,
        read_at: String,
    ) -> Option<PlanUsage> {
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let slot = state
            .slots
            .iter_mut()
            .find(|slot| slot.reader.is(&reader.harness, reader.profile.as_deref()))?;
        slot.reading = false;
        if !slot.reader.same_account(reader) {
            return None;
        }
        slot.attempted_at = Some(now);
        let reader = &slot.reader;
        let unread = PlanUsage {
            harness: reader.harness.clone(),
            profile: reader.profile.clone(),
            plan: reader.plan.clone(),
            account: reader.email.clone(),
            windows: Vec::new(),
            credits: None,
            extra_usage: None,
            resets: None,
            read_at: None,
            error: None,
        };
        let error = match read {
            Read::Plan(snapshot) => {
                slot.usage = Some(PlanUsage {
                    plan: unread.plan.or_else(|| {
                        let read = snapshot.plan?;
                        let provider = agent(&reader.harness)?.spec().plan_provider?;
                        Some(provider_plan(provider, &read))
                    }),
                    windows: snapshot.windows,
                    credits: snapshot.credits,
                    extra_usage: snapshot.extra_usage,
                    resets: snapshot.resets,
                    read_at: Some(read_at),
                    ..unread
                });
                return slot.usage.clone();
            }
            Read::NoPlan => {
                slot.usage = None;
                return None;
            }
            Read::Unsupported => PlanError::Unsupported {
                version: reader.version.clone().unwrap_or_default(),
            },
            Read::Failed(message) => PlanError::Failed { message },
        };
        slot.usage.get_or_insert(unread).error = Some(error);
        None
    }

    pub async fn read(&self, readers: Vec<Reader>) -> Vec<PlanUsage> {
        futures::future::join_all(readers.iter().map(|reader| async move {
            let mut claim = Claim {
                plans: self,
                reader: Some(reader),
            };
            let read = read(reader).await;
            claim.reader = None;
            self.finish(
                reader,
                read,
                Instant::now(),
                system::iso8601_utc(system::now_ms()),
            )
        }))
        .await
        .into_iter()
        .flatten()
        .collect()
    }
}

pub struct Sweep<'a>(&'a Plans);

impl Drop for Sweep<'_> {
    fn drop(&mut self) {
        let mut state = self
            .0
             .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.sweeping = false;
        state.settled = true;
    }
}

struct Claim<'a> {
    plans: &'a Plans,
    reader: Option<&'a Reader>,
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        if let Some(reader) = self.reader {
            let read = Read::Failed("The usage read stopped before it answered.".into());
            self.plans
                .finish(reader, read, Instant::now(), String::new());
        }
    }
}

pub fn observed(harness: &Harness, profile: Option<&str>, changed: impl FnOnce() + Send + 'static) {
    let now = Instant::now();
    let claimed = PLANS.claim(Some((harness, profile)), now, false);
    let deferred = if claimed.is_empty() {
        match PLANS.defer(harness, profile, now) {
            Some(wait) => Some(wait),
            None => return,
        }
    } else {
        None
    };
    let (harness, profile) = (harness.clone(), profile.map(str::to_string));
    tokio::spawn(async move {
        let claimed = match deferred {
            None => claimed,
            Some(mut wait) => loop {
                tokio::time::sleep(system::clock::paced(wait)).await;
                let now = Instant::now();
                let claimed = PLANS.claim(Some((&harness, profile.as_deref())), now, false);
                if !claimed.is_empty() {
                    break claimed;
                }
                match PLANS.still_deferred(&harness, profile.as_deref(), now) {
                    Some(left) => wait = left,
                    None => return,
                }
            },
        };
        if claimed.is_empty() {
            return;
        }
        PLANS.read(claimed).await;
        changed();
    });
}

pub fn exhausted_until(harness: &Harness, profile: Option<&str>) -> Option<i64> {
    let plans = PLANS.report()?;
    let plan = plans
        .iter()
        .find(|plan| plan.harness == *harness && plan.profile.as_deref() == profile)?;
    plan.windows
        .iter()
        .filter(|window| window.model.is_none() && window.remaining_percent <= 0.0)
        .filter_map(|window| system::parse_iso_ms(window.resets_at.as_deref()?))
        .max()
}
