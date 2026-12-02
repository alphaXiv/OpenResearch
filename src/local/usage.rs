//! `/api/usage`: what is left of the machine's agent plans, and what its
//! OpenResearch chats and runs spent over the last seven days.

use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{json, Value};

use crate::local::chat::ChatHost;
use crate::local::codex::CodexHost;

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UsageReport {
    /// None until the first read of this machine's sign-ins finishes; empty
    /// when none of them is on a plan.
    pub plans: Option<Vec<PlanUsage>>,
    /// The last seven days in the machine's local time, oldest first, as
    /// `YYYY-MM-DD`; today is last.
    pub days: Vec<String>,
    /// Spend of accounts not on one of `plans`; empty while `plans` is None.
    pub agents: Vec<AgentSpend>,
    pub compute: Vec<BackendSpend>,
    /// Accounts that refused a turn on their usage limit, and when each resets.
    pub limits: Vec<crate::store::UsageLimit>,
    /// The chat `?chat=` asked about.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat: Option<ChatSpend>,
}

/// One signed-in subscription: the user's own sign-in or an agent profile's.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PlanUsage {
    /// `claude-code` or `codex`.
    pub harness: String,
    /// The agent profile's id; None for the user's own sign-in.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// The plan's name as the provider gives it, such as "Claude Ultra".
    pub plan: Option<String>,
    /// The signed-in account's email.
    pub account: Option<String>,
    pub windows: Vec<PlanWindow>,
    /// Codex credits, only when the account has some.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credits: Option<PlanCredits>,
    /// Claude extra usage, only when it is turned on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extra_usage: Option<PlanExtraUsage>,
    /// Codex resets that refill the limits now, only when one is available.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resets: Option<PlanResets>,
    /// When `windows` were read, as RFC 3339.
    pub read_at: Option<String>,
    /// Why the latest read failed; `windows` then hold the values from `read_at`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<PlanError>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PlanWindow {
    /// The window's length in minutes, when the provider gives it.
    pub minutes: Option<u64>,
    /// The model a per-model window covers, as the provider names it; None
    /// for the plan-wide windows.
    pub model: Option<String>,
    /// What is left, 0 to 100: providers that report use are converted here
    /// and nowhere else.
    pub remaining_percent: f64,
    /// RFC 3339.
    pub resets_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PlanCredits {
    pub balance: Option<String>,
    pub unlimited: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PlanExtraUsage {
    pub used_micros: u64,
    pub limit_micros: Option<u64>,
    pub currency: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PlanResets {
    pub available: u64,
    /// The available ones the provider lists, which may be fewer than
    /// `available`; None when it gives only the count.
    pub credits: Option<Vec<ResetCredit>>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ResetCredit {
    pub id: String,
    pub title: Option<String>,
    pub description: Option<String>,
    /// RFC 3339.
    pub expires_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum PlanError {
    /// The installed agent is too old to report usage; `version` is empty when unknown.
    Unsupported {
        version: String,
    },
    Failed {
        message: String,
    },
}

/// One agent's spend in one currency at API prices, profiles folded in and accounts on a plan
/// left out.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AgentSpend {
    pub harness: String,
    /// ISO 4217.
    pub currency: String,
    /// Millionths of `currency` per day in `UsageReport::days`, of what has a price.
    pub day_micros: Vec<u64>,
    /// Days with tokens that neither the agent nor the price list put a price on.
    pub unpriced: u32,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BackendSpend {
    /// The run backend's kind, such as `modal_job`.
    pub backend: String,
    pub currency: String,
    pub day_micros: Vec<u64>,
    /// Runs in these days on this backend whose price couldn't be read.
    pub unpriced: u32,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatSpend {
    /// What the chat's agent has cost, per currency, largest first.
    pub agent: Vec<crate::store::Cost>,
    /// Runs the chat launched on backends that cost money.
    pub compute: Option<ChatCompute>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatCompute {
    pub runs: u32,
    pub cost_micros: u64,
    pub currency: String,
    /// One of the runs is still going, so `cost_micros` grows.
    pub running: bool,
    pub unpriced: u32,
}

/// A plan snapshot older than this is read again when someone asks for it.
pub const STALE_AFTER: Duration = Duration::from_secs(60);

/// The machine's plan snapshots, held by `orx up` and read by `/api/usage`.
pub static PLANS: LazyLock<Plans> = LazyLock::new(Plans::default);

/// A sign-in that may be on a plan: the user's own to a harness, or an agent
/// profile's, with what detection already knows about it.
#[derive(Debug, Clone, PartialEq)]
pub struct Reader {
    pub harness: String,
    pub profile: Option<String>,
    pub bin: PathBuf,
    pub version: Option<String>,
    pub plan: Option<String>,
    pub email: Option<String>,
    /// Signed in to a subscription, so a read that finds no limits still finds a plan.
    pub subscription: bool,
}

impl Reader {
    /// Another account only when both emails are known: detection can report a
    /// sign-in before it has read the email, and that is the same account.
    fn same_account(&self, other: &Reader) -> bool {
        match (&self.email, &other.email) {
            (Some(mine), Some(theirs)) => mine == theirs,
            _ => true,
        }
    }

    /// The entry's account when it might be on a plan. A signed-out agent, an
    /// API key or an agent turned off in Settings is known to have none; a
    /// sign-in orx couldn't check is read.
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
            // Detection keeps the whole `--version` line: "codex-cli 0.169.0".
            version: entry["version"].as_str().and_then(|line| {
                line.split_whitespace()
                    .find(|word| word.starts_with(|c: char| c.is_ascii_digit()))
                    .map(str::to_string)
            }),
            plan: entry["plan"]
                .as_str()
                .map(|plan| provider_plan(harness, plan)),
            email: entry["account"].as_str().map(str::to_string),
            // A login an environment credential overrides is not `ready`, and the API bills it.
            subscription: entry["authMethod"] == "oauth" && entry["authState"] == "ready",
        })
    }

    fn is(&self, harness: &str, profile: Option<&str>) -> bool {
        self.harness == harness && self.profile.as_deref() == profile
    }

    /// The profile's own agent home; None for the user's own sign-in.
    pub fn home(&self) -> crate::error::Result<Option<PathBuf>> {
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

/// The tier with its provider in front: "Ultra" reads as "Claude Ultra".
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

/// Why a throwaway agent child gave no answer.
#[derive(Debug)]
pub enum Unanswered {
    /// The binary is missing or couldn't start.
    Spawn(std::io::Error),
    /// It exited or closed its output before answering.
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

/// What one read of an account's plan found.
#[derive(Debug, Clone, PartialEq)]
pub enum Read {
    Plan(Snapshot),
    /// The account is on no plan: an API key or a provider without limits.
    NoPlan,
    /// The installed agent is too old to report usage.
    Unsupported,
    Failed(String),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    /// The plan's name as the read reported it, when it did.
    pub plan: Option<String>,
    pub windows: Vec<PlanWindow>,
    pub credits: Option<PlanCredits>,
    pub extra_usage: Option<PlanExtraUsage>,
    pub resets: Option<PlanResets>,
}

/// What is left of a window a provider reports as percent used.
pub fn remaining_percent(used: f64) -> f64 {
    (100.0 - used).clamp(0.0, 100.0)
}

#[derive(Default)]
pub struct Plans(Mutex<State>);

#[derive(Default)]
struct State {
    /// A sweep found every account and read each once.
    settled: bool,
    sweeping: bool,
    swept_at: Option<Instant>,
    slots: Vec<Slot>,
}

struct Slot {
    reader: Reader,
    /// None until a read finds a plan, and after one finds none.
    usage: Option<PlanUsage>,
    attempted_at: Option<Instant>,
    reading: bool,
    /// A re-read waits for the snapshot to turn stale; the next claim takes it.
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

    /// How long until the snapshot turns stale; a whole interval while a read is
    /// in flight, since that read may have asked before the limits moved.
    fn until_stale(&self, now: Instant) -> Duration {
        let since = match self.attempted_at {
            Some(at) if !self.reading => now.duration_since(at),
            _ => Duration::ZERO,
        };
        STALE_AFTER.saturating_sub(since)
    }
}

impl Plans {
    /// Every plan the machine's sign-ins are on; None until the first sweep
    /// ends, and while any account hasn't been read since it appeared: an
    /// account orx hasn't asked yet is unknown, not one without a plan.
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

    /// Claims the next sweep: one at a time, and only once the last is stale.
    /// The sweep ends when the returned guard drops, a panic included.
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

    /// Takes the sweep's accounts as the machine's: a new one is added, and one
    /// gone, signed out or removed, or now signed in as someone else drops its
    /// snapshot.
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

    /// Marks each account due for a read, or only `account` when given, as
    /// being read and returns it, so concurrent callers never read one
    /// account twice.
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

    /// Defers one re-read of the account to when its snapshot turns stale and
    /// returns how long that is; None when one is already deferred.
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

    /// How long a deferred read still has to wait: a read that finished while
    /// it waited freshened the snapshot again. None once it was claimed.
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

    /// The account's reader, whether or not a read of it is due.
    pub fn reader(&self, harness: &str, profile: Option<&str>) -> Option<Reader> {
        let state = self.0.lock().unwrap();
        let slot = state
            .slots
            .iter()
            .find(|slot| slot.reader.is(harness, profile))?;
        Some(slot.reader.clone())
    }

    /// Records a claimed read. A failed one keeps the last values and the
    /// time they were read; one of an account the slot no longer holds is
    /// dropped, and the slot read again.
    pub fn finish(&self, reader: &Reader, read: Read, now: Instant, read_at: String) {
        // Also called while a panicking read unwinds, when the lock may be poisoned.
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

    /// Reads every claimed account at once, each recorded as it finishes.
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
                crate::telemetry::iso8601_utc(crate::store::now_ms()),
            );
        }))
        .await;
    }
}

/// A sweep in progress; dropping it ends the sweep and settles the report.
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

/// A read that ends without being recorded, by a panic or a cancelled future,
/// frees its account for the next one.
struct Claim<'a> {
    plans: &'a Plans,
    reader: Option<&'a Reader>,
}

/// A read that ends without an answer, by a panic or by being dropped, is a
/// failed read: the panel then offers Try again instead of reading forever.
impl Drop for Claim<'_> {
    fn drop(&mut self) {
        if let Some(reader) = self.reader {
            let read = Read::Failed("The usage read stopped before it answered.".into());
            self.plans
                .finish(reader, read, Instant::now(), String::new());
        }
    }
}

/// A running session saw its account's limits move: re-read that account's
/// plan now, or once a fresh snapshot turns stale, then tell the dashboard.
pub fn observed(host: &Arc<ChatHost>, harness: &str, profile: Option<&str>) {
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
                tokio::time::sleep(crate::config::paced(wait)).await;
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
        PLANS.read(claimed, &host.codex).await;
        host.emit_event("usage.changed", json!({}));
    });
}

/// When the account's last plan read says its used-up windows all reset (epoch ms); None when it
/// has no read or no window is used up.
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
