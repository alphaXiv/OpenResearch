use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;

use crate::local::codex::CodexHost;
use crate::local::turns::Turns;
use crate::ui_event::UiEvent;

#[derive(Debug, Clone, Default, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UsageReport {
    #[schemars(schema_with = "system::schema::nullable::<Vec<PlanUsage>>")]
    pub plans: Option<Vec<PlanUsage>>,
    pub days: Vec<String>,
    pub agents: Vec<AgentSpend>,
    pub compute: Vec<BackendSpend>,
    pub limits: Vec<store::UsageLimit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat: Option<ChatSpend>,
}

#[derive(Debug, Clone, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PlanUsage {
    #[schemars(with = "system::settings::HarnessId")]
    pub harness: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    pub plan: Option<String>,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    pub account: Option<String>,
    pub windows: Vec<PlanWindow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credits: Option<PlanCredits>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extra_usage: Option<PlanExtraUsage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resets: Option<PlanResets>,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    pub read_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<PlanError>,
}

#[derive(Debug, Clone, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PlanWindow {
    #[schemars(schema_with = "system::schema::nullable::<u64>")]
    pub minutes: Option<u64>,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    pub model: Option<String>,
    pub remaining_percent: f64,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    pub resets_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PlanCredits {
    pub balance: Option<String>,
    pub unlimited: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PlanExtraUsage {
    pub used_micros: u64,
    #[schemars(schema_with = "system::schema::nullable::<u64>")]
    pub limit_micros: Option<u64>,
    pub currency: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PlanResets {
    pub available: u64,
    #[schemars(schema_with = "system::schema::nullable::<Vec<ResetCredit>>")]
    pub credits: Option<Vec<ResetCredit>>,
}

#[derive(Debug, Clone, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ResetCredit {
    pub id: String,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    pub title: Option<String>,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    pub description: Option<String>,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    pub expires_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum PlanError {
    Unsupported { version: String },
    Failed { message: String },
}

#[derive(Debug, Clone, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentSpend {
    #[schemars(with = "system::settings::HarnessId")]
    pub harness: String,
    pub currency: String,
    pub day_micros: Vec<u64>,
    pub unpriced: u32,
}

#[derive(Debug, Clone, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BackendSpend {
    pub backend: String,
    pub currency: String,
    pub day_micros: Vec<u64>,
    pub unpriced: u32,
}

#[derive(Debug, Clone, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChatSpend {
    pub agent: Vec<store::Cost>,
    #[schemars(schema_with = "system::schema::nullable::<ChatCompute>")]
    pub compute: Option<ChatCompute>,
}

#[derive(Debug, Clone, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChatCompute {
    pub runs: u32,
    pub cost_micros: u64,
    pub currency: String,
    pub running: bool,
    pub unpriced: u32,
}

pub const STALE_AFTER: Duration = Duration::from_secs(60);

pub static PLANS: LazyLock<Plans> = LazyLock::new(Plans::default);

#[derive(Debug, Clone, PartialEq)]
pub struct Reader {
    pub harness: String,
    pub profile: Option<String>,
    pub bin: PathBuf,
    pub version: Option<String>,
    pub plan: Option<String>,
    pub email: Option<String>,
    pub subscription: bool,
}

impl Reader {
    fn same_account(&self, other: &Reader) -> bool {
        match (&self.email, &other.email) {
            (Some(mine), Some(theirs)) => mine == theirs,
            _ => true,
        }
    }

    pub fn from_entry(entry: &Value) -> Option<Reader> {
        let harness = entry["id"]
            .as_str()
            .filter(|id| matches!(*id, "claude-code" | "codex"))?;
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
            harness: harness.to_string(),
            profile: entry["profile"]["id"].as_str().map(str::to_string),
            bin: PathBuf::from(entry["binPath"].as_str()?),
            version: entry["version"].as_str().and_then(|line| {
                line.split_whitespace()
                    .find(|word| word.starts_with(|c: char| c.is_ascii_digit()))
                    .map(str::to_string)
            }),
            plan: entry["plan"]
                .as_str()
                .map(|plan| provider_plan(harness, plan)),
            email: entry["account"].as_str().map(str::to_string),
            subscription: entry["authMethod"] == "oauth" && entry["authState"] == "ready",
        })
    }

    fn is(&self, harness: &str, profile: Option<&str>) -> bool {
        self.harness == harness && self.profile.as_deref() == profile
    }

    pub fn home(&self) -> system::error::Result<Option<PathBuf>> {
        self.profile
            .as_deref()
            .map(|id| crate::local::agent_profiles::home(id, &self.harness))
            .transpose()
    }

    async fn read(&self, codex: &CodexHost) -> Read {
        let home = match self.home() {
            Ok(home) => home,
            Err(error) => return Read::Failed(format!("{error:#}")),
        };
        if self.harness == "claude-code" {
            crate::local::harness::claude::read_plan(self.bin.clone(), home, self.subscription)
                .await
        } else {
            let profile = self.profile.as_deref();
            crate::local::harness::codex::read_plan(codex, profile, &self.bin, home.as_deref())
                .await
        }
    }
}

fn provider_plan(harness: &str, plan: &str) -> String {
    let provider = if harness == "codex" {
        "ChatGPT"
    } else {
        "Claude"
    };
    if plan.starts_with(provider) {
        plan.to_string()
    } else {
        format!("{provider} {plan}")
    }
}

#[derive(Debug)]
pub enum Unanswered {
    Spawn(std::io::Error),
    Closed,
    TimedOut,
}

impl Unanswered {
    pub fn message(self, agent: &str, bin: &Path) -> String {
        match self {
            Unanswered::Spawn(error) if error.kind() == std::io::ErrorKind::NotFound => {
                format!("{agent} isn't installed at {} anymore.", bin.display())
            }
            Unanswered::Spawn(error) => {
                format!("{agent} at {} couldn't start: {error}.", bin.display())
            }
            Unanswered::Closed => format!("{agent} exited without answering."),
            Unanswered::TimedOut => format!("{agent} didn't answer within 15 seconds."),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Read {
    Plan(Snapshot),
    NoPlan,
    Unsupported,
    Failed(String),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    pub plan: Option<String>,
    pub windows: Vec<PlanWindow>,
    pub credits: Option<PlanCredits>,
    pub extra_usage: Option<PlanExtraUsage>,
    pub resets: Option<PlanResets>,
}

pub fn remaining_percent(used: f64) -> f64 {
    (100.0 - used).clamp(0.0, 100.0)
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
        account: Option<(&str, Option<&str>)>,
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

    pub fn defer(&self, harness: &str, profile: Option<&str>, now: Instant) -> Option<Duration> {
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
        harness: &str,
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

    pub fn reader(&self, harness: &str, profile: Option<&str>) -> Option<Reader> {
        let state = self.0.lock().unwrap();
        let slot = state
            .slots
            .iter()
            .find(|slot| slot.reader.is(harness, profile))?;
        Some(slot.reader.clone())
    }

    pub fn finish(&self, reader: &Reader, read: Read, now: Instant, read_at: String) {
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(slot) = state
            .slots
            .iter_mut()
            .find(|slot| slot.reader.is(&reader.harness, reader.profile.as_deref()))
        else {
            return;
        };
        slot.reading = false;
        if !slot.reader.same_account(reader) {
            return;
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
                        Some(provider_plan(&reader.harness, &read))
                    }),
                    windows: snapshot.windows,
                    credits: snapshot.credits,
                    extra_usage: snapshot.extra_usage,
                    resets: snapshot.resets,
                    read_at: Some(read_at),
                    ..unread
                });
                return;
            }
            Read::NoPlan => {
                slot.usage = None;
                return;
            }
            Read::Unsupported => PlanError::Unsupported {
                version: reader.version.clone().unwrap_or_default(),
            },
            Read::Failed(message) => PlanError::Failed { message },
        };
        slot.usage.get_or_insert(unread).error = Some(error);
    }

    pub async fn read(&self, readers: Vec<Reader>, codex: &CodexHost) {
        futures::future::join_all(readers.iter().map(|reader| async move {
            let mut claim = Claim {
                plans: self,
                reader: Some(reader),
            };
            let read = reader.read(codex).await;
            claim.reader = None;
            self.finish(
                reader,
                read,
                Instant::now(),
                system::iso8601_utc(system::now_ms()),
            );
        }))
        .await;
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

pub fn observed(host: &Arc<Turns>, harness: &str, profile: Option<&str>) {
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
    let (host, harness, profile) = (
        host.clone(),
        harness.to_string(),
        profile.map(str::to_string),
    );
    tokio::spawn(async move {
        let claimed = match deferred {
            None => claimed,
            Some(mut wait) => loop {
                tokio::time::sleep(system::config::paced(wait)).await;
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
        PLANS.read(claimed, crate::local::codex::host()).await;
        host.emit(UiEvent::UsageChanged {});
    });
}

pub fn exhausted_until(harness: &str, profile: Option<&str>) -> Option<i64> {
    let plans = PLANS.report()?;
    let plan = plans
        .iter()
        .find(|plan| plan.harness == harness && plan.profile.as_deref() == profile)?;
    plan.windows
        .iter()
        .filter(|window| window.model.is_none() && window.remaining_percent <= 0.0)
        .filter_map(|window| crate::local::native_chats::parse_iso_ms(window.resets_at.as_deref()?))
        .max()
}
