//! A run's monitor: what its line, strip, monitor route and `orx exp status` read. One projection
//! from the fold's checkpoint, the estimator and the run's lifecycle, evaluated on the server and
//! numbered by `rev`, which only grows and survives restarts through `run_monitor_state`.
#![cfg_attr(dylint_lib = "untyped_json_index_lint", deny(untyped_json_index))]

use super::adapters::signals::{cached_status, REFOLD_FAILED};
use super::estimate;
use super::Phase;
use crate::error::{anyhow, Context, Result};
use crate::local::share::find_secret;
use crate::store::{Contact, Store, StoredRun};
use orx_signals::Snapshot;
use serde_json::{json, Number, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;
use typed::{read, Status};

mod typed;

/// Collection rewrites its time at most once a minute while nothing changes, so only a longer
/// silence means the laptop has not watched the run.
const STALE_AFTER_MS: i64 = 90_000;

const FINAL_LOG_GRACE_MS: i64 = 15_000;
const READING_FINAL_LOG: &str = "The final log is still being read.";

/// The monitor route's bound; larger series are paged.
const MAX_BODY: usize = 4 * 1024 * 1024;

const SENTINELS: [&str; 3] = ["NaN", "Infinity", "-Infinity"];
/// A stage on course to take this many times as long as the run that timed it is said to be slow.
const PACE_NOTED: f64 = 2.0;

fn interval(seconds: u64) -> i64 {
    crate::config::paced(Duration::from_secs(seconds)).as_millis() as i64
}

/// A run's checkpoint, or why it could not be read, and its collection status.
#[derive(Clone)]
struct Fold {
    snapshot: Option<Arc<Snapshot>>,
    error: Option<String>,
    /// Only what the projection reads of the status, so a rewrite that changes none of it is
    /// no change.
    status: Status,
}

type FileStamp = (u64, i128, u64);

fn stamp_of(path: &Path) -> Option<FileStamp> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as i128);
    #[cfg(unix)]
    let inode = std::os::unix::fs::MetadataExt::ino(&meta);
    #[cfg(not(unix))]
    let inode = 0;
    Some((meta.len(), modified, inode))
}

fn signal_paths(data: &Path, run: &str) -> [PathBuf; 2] {
    let directory = data.join("run-signals");
    [
        directory.join(format!("{run}.json")),
        directory.join(format!("{run}.status.json")),
    ]
}

type Received = HashMap<String, (Option<FileStamp>, Arc<Snapshot>)>;

/// Checkpoints the laptop has just published, each until the projection takes it.
fn received() -> &'static Mutex<Received> {
    static RECEIVED: OnceLock<Mutex<Received>> = OnceLock::new();
    RECEIVED.get_or_init(Mutex::default)
}

/// Hands a checkpoint the laptop has just written at `path` to the projection, which then never
/// reads it back. Best effort: one not taken is read from the file.
pub(crate) fn hand_over(path: &Path, snapshot: &Snapshot) {
    let Some(run) = path.file_stem().and_then(|stem| stem.to_str()) else {
        return;
    };
    let stamp = stamp_of(path);
    if let Ok(mut received) = received().lock() {
        // Runs the projection does not watch, such as in another data directory, are not kept.
        if received.len() >= 256 && !received.contains_key(run) {
            received.clear();
        }
        received.insert(run.to_owned(), (stamp, Arc::new(snapshot.clone())));
    }
}

/// A line for the developer's log about a run's monitor.
fn log(line: std::fmt::Arguments) {
    eprintln!("orx up: {line}");
}

/// The run's checkpoint as it is at `stamp`: the one held, the one just handed over, or else read
/// from its file.
fn fold_at(data: &Path, run: &str, stamp: Option<FileStamp>, held: Option<&Entry>) -> Fold {
    let held = held
        .filter(|held| held.live && held.stamps[0] == stamp)
        .map(|held| (held.fold.snapshot.clone(), held.fold.error.clone()));
    // Taken whether or not it is used, so one handed over mid-projection is not kept.
    let handed = received()
        .lock()
        .ok()
        .and_then(|mut received| received.remove(run))
        .filter(|(at, _)| stamp.is_some() && *at == stamp)
        .map(|(_, snapshot)| snapshot);
    let (snapshot, error) = match held {
        Some(held) => held,
        None => match handed {
            Some(snapshot) => (Some(snapshot), None),
            None => {
                let [path, _] = signal_paths(data, run);
                match super::adapters::local::signals::validate_run(run)
                    .and_then(|_| super::adapters::local::signals::load(&path))
                {
                    Ok(snapshot) => (snapshot.map(Arc::new), None),
                    Err(error) => (None, Some(format!("Read {}: {error}", path.display()))),
                }
            }
        },
    };
    let status = fold_status(data, run, snapshot.is_some(), error.clone());
    Fold {
        snapshot,
        error,
        status,
    }
}

/// What the projection reads of the run's collection status.
fn fold_status(data: &Path, run: &str, present: bool, error: Option<String>) -> Status {
    Status {
        // When collection retries is the store's to say.
        retry_at: None,
        ..read(&cached_status(data, run, present, error))
    }
}

/// What the store says of a run besides its signals, on the laptop's clock.
struct Lifecycle {
    run: StoredRun,
    phase: Option<Phase>,
    contact: Contact,
    started_at: Option<i64>,
    timeout_ms: Option<i64>,
    kind: String,
    /// What `orx runs` and `orx exp wait` print for this state too.
    state: String,
    retry_at: Option<i64>,
    slug: String,
    /// The experiment's run monitor settings as stored, the view's markup among them.
    settings: Option<String>,
    /// The parent experiment's run this one is compared with.
    parent: Option<StoredRun>,
    /// The experiment's own last run that finished before this one, which times its stages first.
    earlier: Option<StoredRun>,
    /// Why a failed run that recorded no message failed, as its log's last error says.
    log_error: Option<String>,
    /// The rules the run was launched with, or why they cannot be read.
    rules: std::result::Result<Vec<super::rules::Rule>, String>,
    /// Who stopped the run, once a cancel was accepted, or why that cannot be read.
    stop: std::result::Result<Option<crate::store::StopContext>, String>,
    /// The chat's agent is repairing the experiment after this run stopped.
    revising: bool,
    /// What the watcher said of the run, and whether and by what it is watched.
    watch: Value,
    /// The run's flags, oldest first, with what became of each.
    flags: Vec<Value>,
}

impl Lifecycle {
    fn read(store: &Store, row: &StoredRun) -> Result<Self> {
        let state = store
            .engine_run_state(&row.id)?
            .filter(|_| super::is_engine_row(row));
        let launch = state.as_ref().and_then(|state| state.launch.as_ref());
        let backend = crate::store::public_backend(&row.backend_json, launch).unwrap_or_default();
        let backend: typed::Backend = read(&backend);
        let run = crate::plane::Run::from_store(store, row)?;
        let state_word = run.display_status().into_owned();
        let experiment = store.get_local_experiment(&row.experiment_id)?;
        let parent = match experiment
            .as_ref()
            .and_then(|exp| exp.parent_experiment_id.as_deref())
        {
            Some(parent) => parent_run(store, parent)?,
            None => None,
        };
        let slug = experiment.map_or_else(|| row.experiment_id.clone(), |exp| exp.slug);
        let earlier = store
            .list_runs_by_experiment(&row.experiment_id)?
            .into_iter()
            .filter(|run| run.created_at < row.created_at)
            .take(32)
            .find(|run| Phase::parse(&run.status) == Some(Phase::Done));
        let mut flags = super::flags::read(store, row)?;
        if let Some(flag) = flags
            .iter_mut()
            .rev()
            .find(|flag| !super::flags::settled(flag))
        {
            let look = read::<typed::Flag>(flag)
                .look_id
                .and_then(|id| id.parse().ok());
            let rows = look
                .map(|id| store.watch_look_runs(id))
                .transpose()?
                .unwrap_or_default();
            if let Some(look) = rows.into_iter().find(|look| look.run_id == row.id) {
                flag["bindings"] = read::<typed::LookBasis>(&look.basis).bindings;
            }
        }
        Ok(Self {
            phase: Phase::parse(&row.status),
            contact: run.contact.clone(),
            started_at: state.as_ref().and_then(|state| state.started_at),
            timeout_ms: backend
                .timeout_secs
                .map(|secs| secs.saturating_mul(1000)),
            kind: backend.kind.unwrap_or_default(),
            state: state_word,
            retry_at: store.signal_collection_retry_at(&row.id)?,
            slug,
            settings: store.run_monitor_json(&row.experiment_id)?,
            parent,
            earlier,
            log_error: run.log_error,
            rules: super::rules::frozen(&row.id, store.run_monitor_config(&row.id)?.as_deref())
                .map_err(|error| format!("{error:#}")),
            stop: store
                .run_stop(&row.id)
                .map_err(|error| format!("{error:#}")),
            revising: store.run_revising(row)?,
            watch: super::watch::run_facts(store, row).unwrap_or_else(|error| {
                json!({
                    "state": "unknown", "model": null, "looks": [], "spentUsd": null,
                    "error": {"code": "unread", "message": format!("Couldn't read what the watcher said: {error:#}")},
                    "sentence": null, "counts": {},
                })
            }),
            flags,
            run: row.clone(),
        })
    }

    fn live(&self) -> bool {
        !self.phase.is_some_and(Phase::is_terminal)
    }

    fn started(&self) -> bool {
        !matches!(self.phase, None | Some(Phase::Submitting | Phase::Starting))
    }

    fn contact_lost(&self) -> bool {
        matches!(
            self.contact,
            Contact::Unreachable { .. } | Contact::NeedsAuth { .. } | Contact::Unreconciled { .. }
        )
    }

    fn start(&self) -> i64 {
        self.started_at.unwrap_or(self.run.created_at)
    }

    fn end(&self) -> i64 {
        self.run.ended_at.unwrap_or(self.run.updated_at)
    }

    fn final_log_warning_due(&self, now: i64) -> bool {
        self.retry_at.is_some()
            && !self.live()
            && now.saturating_sub(self.end()) >= FINAL_LOG_GRACE_MS
    }

    fn ends_at(&self) -> Option<i64> {
        self.timeout_ms
            .filter(|_| self.started())
            .map(|limit| self.start() + limit)
    }

    /// Changes whenever anything the projection reads from the store does.
    fn key(&self) -> String {
        format!(
            "{}|{}|{:?}|{:?}|{}|{:?}|{}|{:?}|{:?}|{:?}|{:?}|{}|{}|{:?}",
            self.run.updated_at,
            self.state,
            self.contact,
            self.started_at,
            self.slug,
            self.retry_at,
            super::view::etag(self.settings.as_deref()),
            self.parent.as_ref().map(|p| (&p.id, p.updated_at)),
            self.earlier.as_ref().map(|p| (&p.id, p.updated_at)),
            self.log_error,
            self.stop,
            self.revising,
            self.watch,
            self.flags,
        )
    }
}

/// The parent experiment's run a run is compared with: its latest that finished with signals,
/// else its newest with signals, including a checkpoint not yet projected into a summary.
fn parent_run(store: &Store, experiment: &str) -> Result<Option<StoredRun>> {
    let mut newest = None;
    for run in store
        .list_runs_by_experiment(experiment)?
        .into_iter()
        .take(32)
    {
        let published = store
            .run_monitor_state(&run.id)?
            .and_then(|state| Published::read(&state));
        let bound = match published {
            Some(p) => read::<typed::Summary>(&p.summary)
                .bindings
                .is_some_and(|b| b.values().any(|v| !v.is_null())),
            None => checkpoint(store, &run.id)?.is_some_and(|s| s.has_signals()),
        };
        if !bound {
            continue;
        }
        if Phase::parse(&run.status) == Some(Phase::Done) {
            return Ok(Some(run));
        }
        newest.get_or_insert(run);
    }
    Ok(newest)
}

/// The summary's tone in each lifecycle phase.
fn tone(phase: Option<Phase>) -> &'static str {
    match phase {
        Some(Phase::Submitting | Phase::Starting) | None => "starting",
        Some(Phase::Running) => "running",
        Some(Phase::Done) => "done",
        Some(Phase::Failed | Phase::Lost) => "failed",
        Some(Phase::Cancelled) => "stopped",
    }
}

/// How fresh what the projection shows is, with the reason when it is not.
fn availability(fold: &Fold, life: &Lifecycle, now: i64) -> (&'static str, Option<String>) {
    let status = &fold.status;
    let reason = status.reason.clone();
    let rebuilding = fold
        .snapshot
        .as_ref()
        .is_some_and(|s| s.coverage.reasons.iter().any(|r| r == "rebuilding"));
    match status.state.as_deref() {
        Some("unavailable") => ("unavailable", reason),
        Some(REFOLD_FAILED) => ("stale", reason),
        _ if rebuilding => (
            "rebuilding",
            Some("OpenResearch is reading the log again. The previous metrics are shown until it catches up.".into()),
        ),
        Some("stale") => ("stale", reason),
        Some("incomplete") => ("live", reason),
        _ if life.retry_at.is_some() => (
            "stale",
            life.final_log_warning_due(now).then(|| READING_FINAL_LOG.into()),
        ),
        _ => match status.last_collected_at {
            Some(at) if life.live() && now - at > STALE_AFTER_MS => (
                "stale",
                Some(format!("No update from the run since {}.", clock_text(at))),
            ),
            _ => ("live", None),
        },
    }
}

/// The result notice checks collection when its chat is ready to receive it.
pub(crate) fn terminal_signal_note(store: &Store, run: &str) -> Result<Option<String>> {
    let status = super::adapters::signals::read_availability(store.data_dir(), run)?;
    if let Some(reason) = status.and_then(|value| read::<Status>(&value).reason) {
        return Ok(Some(crate::store::RunNotice::terminal_signal_details(
            run, &reason,
        )));
    }
    Ok(store
        .signal_collection_pending(run)?
        .then(|| READING_FINAL_LOG.to_owned()))
}

/// The default view, derived from the order in which the run first reported each signal.
pub(crate) fn default_view(snapshot: Option<&Snapshot>) -> Value {
    let Some(snapshot) = snapshot else {
        return json!({"signals": {}, "headline": [], "blocks": []});
    };
    let order = &snapshot.signal_order;
    let measured = |name: &&String| {
        snapshot.latest.get(*name).is_some_and(|value| {
            value.is_number() || value.as_str().is_some_and(|s| SENTINELS.contains(&s))
        })
    };
    // The stage line already says the counter: "round" under "Round 12 of 24" is no headline.
    let counter = snapshot
        .progress()
        .map(|phase| counted(phase.unit.as_deref().unwrap_or_default()));
    let headline = |names: &mut dyn Iterator<Item = &String>| {
        names
            .filter(|name| counter.as_deref() != Some(counted(name).as_str()))
            .find(|name| measured(name))
            .cloned()
    };
    // A row's columns live in its table; what the run printed on its own heads the view.
    let columns: BTreeSet<&String> = snapshot.row_columns.values().flatten().collect();
    let own: Vec<&String> = order
        .iter()
        .filter(|name| !columns.contains(name))
        .collect();
    let own_headline = headline(&mut own.iter().copied());
    let signals: serde_json::Map<String, Value> = order
        .iter()
        .map(|name| (name.clone(), json!({"label": name})))
        .collect();
    let mut blocks = Vec::new();
    if let Some(headline) = &own_headline {
        blocks.push(json!({"chart": [headline], "ghost": "parent"}));
        let first_seen = |columns: &Vec<String>| {
            columns
                .iter()
                .filter_map(|column| order.iter().position(|name| name == column))
                .min()
        };
        let mut tables: Vec<(&String, &Vec<String>)> = snapshot
            .row_columns
            .iter()
            .filter(|(name, _)| snapshot.rows.contains_key(*name))
            .collect();
        tables.sort_by_key(|(_, columns)| first_seen(columns));
        for (name, columns) in tables {
            blocks.push(json!({"table": name, "columns": columns}));
        }
        let stats: Vec<&String> = own.into_iter().filter(|name| *name != headline).collect();
        if !stats.is_empty() {
            blocks.push(json!({"stats": stats}));
        }
        return json!({"signals": signals, "headline": [headline], "blocks": blocks});
    }
    // A run that reports only rows leads with the table its first value came in.
    let headline = headline(&mut order.iter());
    let table = order.first().and_then(|first| {
        snapshot
            .row_columns
            .iter()
            .find(|(_, columns)| columns.contains(first))
    });
    if let Some((name, columns)) = table {
        blocks.push(json!({"table": name, "columns": columns}));
    } else if let Some(headline) = &headline {
        blocks.push(json!({"chart": [headline], "ghost": "parent"}));
    }
    let rest: Vec<&String> = order
        .iter()
        .filter(|name| Some(*name) != headline.as_ref())
        .collect();
    if !rest.is_empty() || (blocks.is_empty() && headline.is_some()) {
        let stats: Vec<&String> = if blocks.is_empty() {
            order.iter().collect()
        } else {
            rest
        };
        blocks.push(json!({"stats": stats}));
    }
    json!({"signals": signals, "headline": headline.into_iter().collect::<Vec<_>>(), "blocks": blocks})
}

/// The view a run is drawn with, where it comes from, and why its experiment's saved view could
/// not be read: then the default one is drawn.
fn view_of(life: &Lifecycle, snapshot: Option<&Snapshot>) -> (Value, Value, Option<String>) {
    let experiment = &life.run.experiment_id;
    let problem = match super::view::stored(experiment, life.settings.as_deref()) {
        Ok(None) => None,
        Ok(Some(markup)) => match super::view::compile(&markup) {
            Ok(compiled) => {
                let from = json!({"experimentId": experiment, "markup": markup, "isDefault": false});
                return (compiled.tree, from, None);
            }
            Err(problem) => Some(problem.text(
                &format!("of {experiment}"),
                &format!("The default view is shown. Run `orx exp view set {experiment} --file PATH` with a view this orx reads."),
            )),
        },
        Err(error) => Some(format!("{error:#}")),
    };
    let tree = default_view(snapshot);
    let from = json!({"experimentId": experiment, "markup": super::view::markup(&tree), "isDefault": true});
    (tree, from, problem)
}

/// How a signal is compared with its parent's run: at the same stage and step, or with the value
/// the parent ended with.
#[derive(Clone, Copy, PartialEq)]
enum Compare {
    Step,
    Final,
}

/// Compare each directed signal at its latest reported step in the matching stage, or at the end.
fn versus(
    view: &typed::View,
    snapshot: Option<&Snapshot>,
    parent: Option<(&Snapshot, bool)>,
    by: Compare,
) -> serde_json::Map<String, Value> {
    let (Some(snapshot), Some((parent, ended))) = (snapshot, parent) else {
        return serde_json::Map::new();
    };
    if by == Compare::Final && !ended {
        return serde_json::Map::new();
    }
    let finite = |value: Option<&Value>| value.and_then(Value::as_f64).filter(|v| v.is_finite());
    let mut versus = serde_json::Map::new();
    // A table's column holds its last row, which is no result to compare.
    let columns: BTreeSet<&String> = snapshot.row_columns.values().flatten().collect();
    for (name, spec) in view.specs() {
        let directed = spec.better.as_ref().is_some_and(Value::is_string);
        if !directed || columns.contains(name) {
            continue;
        }
        let Some(value) = finite(snapshot.latest.get(name)) else {
            continue;
        };
        let (theirs, step) = match by {
            Compare::Step => {
                if !snapshot.series_stages.contains_key(name)
                    || !parent.series_stages.contains_key(name)
                    || !same_stage(snapshot, parent, name)
                {
                    continue;
                }
                let Some(&(x, point)) = snapshot.series.get(name).and_then(|points| points.last())
                else {
                    continue;
                };
                let report = snapshot
                    .metric_reports
                    .get(name)
                    .and_then(|r| r.tail.back());
                if point != Some(value) || report.is_some_and(|report| report.x != Some(x)) {
                    continue;
                }
                let Some(theirs) = parent
                    .series
                    .get(name)
                    .and_then(|points| parent_at(points, x))
                else {
                    continue;
                };
                (theirs, Some(x))
            }
            Compare::Final => {
                let Some(theirs) = finite(parent.latest.get(name)) else {
                    continue;
                };
                (theirs, None)
            }
        };
        if !theirs.is_finite() {
            continue;
        }
        let d = value - theirs;
        let size = (d * spec.scale.unwrap_or(1.0)).abs();
        let mag = match spec.digits.as_ref().and_then(Number::as_i64) {
            Some(digits) => {
                let unit = 10f64.powi(digits as i32);
                (size * unit).round() / unit
            }
            None => size,
        };
        let good = if spec.lower_is_better() {
            d < 0.0
        } else {
            d > 0.0
        };
        let mut compared =
            json!({"d": d, "good": good, "flat": mag == 0.0, "mag": mag, "parent": theirs});
        if let Some(step) = step {
            compared["step"] = json!(step);
        }
        versus.insert(name.clone(), compared);
    }
    versus
}

/// The parent's value at step `x` of its `points`, interpolated only between two steps it
/// reported; never extrapolated.
/// The stage a run's series on the step axis belongs to: its name, and how many stages of that
/// name came before it. A series with none yet counts in the stage the run reports steps in now.
pub(super) fn series_stage(run: &Snapshot, name: &str) -> Option<(String, usize)> {
    let at = match run.series_stages.get(name) {
        Some(occurrence) => run
            .phases
            .iter()
            .position(|p| p.occurrence == *occurrence)?,
        None => run.phases.iter().rposition(|p| p.done.is_some())?,
    };
    let stage = &run.phases[at].name;
    let before = run.phases[..at].iter().filter(|p| p.name == *stage).count();
    Some((stage.clone(), before))
}

/// The first counted stage or displayed point. An inner None means work preceded the retained stages.
fn first_work_stage(snapshot: &Snapshot, names: &[&str], planned: bool) -> Option<Option<usize>> {
    let point = names
        .iter()
        .filter_map(|name| snapshot.first_series_stages.get(*name).copied())
        .min();
    let count = snapshot.first_omitted_counted_stage.or_else(|| {
        snapshot
            .phases
            .iter()
            .find(|phase| {
                phase.has_reported_count()
                    || !planned && phase.source == "detected" && phase.done.is_some()
            })
            .map(|phase| phase.occurrence)
    });
    let first = point.into_iter().chain(count.map(Some)).min()?;
    Some(first.and_then(|occurrence| {
        snapshot
            .phases
            .iter()
            .position(|phase| phase.occurrence == occurrence)
    }))
}

/// Whether the parent's series `name` is of the same stage as the run's, so their steps can be
/// compared: the fold restarts a series at each stage, so a finished parent holds its last. A run
/// that reports no steps is placed by elapsed seconds, which never match another run's steps.
pub(super) fn same_stage(run: &Snapshot, parent: &Snapshot, name: &str) -> bool {
    let stepped = |snapshot: &Snapshot| snapshot.phases.iter().any(|p| p.done.is_some());
    let same_axis = stepped(run) == stepped(parent);

    same_axis
        && series_stage(run, name)
            .zip(series_stage(parent, name))
            .is_none_or(|(mine, theirs)| mine.0.is_empty() || theirs.0.is_empty() || mine == theirs)
}

pub(super) fn parent_at(points: &[orx_signals::Point], x: f64) -> Option<f64> {
    let after = points.iter().position(|point| point.0 >= x)?;
    let (x1, y1) = points[after];
    if x1 == x {
        return y1;
    }
    let (x0, y0) = points[after.checked_sub(1)?];
    let (y0, y1) = (y0?, y1?);
    Some(y0 + (y1 - y0) * (x - x0) / (x1 - x0))
}

/// The signal a run leads with. A value that went wrong is never hidden by the view's order: the
/// first non-finite one, else the first that fell to exactly zero where the parent's did not, among
/// the view's headline and then its other signals. Otherwise the first headline with a number,
/// else the first.
fn headline<'a>(
    view: &'a typed::View,
    latest: &BTreeMap<String, Value>,
    versus: &serde_json::Map<String, Value>,
) -> Option<&'a str> {
    let named: Vec<&str> = view.headline().collect();
    let others = view.names().filter(|name| !named.contains(name));
    let candidates: Vec<&str> = named.iter().copied().chain(others).collect();
    let non_finite = |name: &&str| {
        latest
            .get(*name)
            .and_then(Value::as_str)
            .is_some_and(|value| SENTINELS.contains(&value))
    };
    let collapsed = |name: &&str| {
        latest.get(*name).and_then(Value::as_f64) == Some(0.0)
            && versus
                .get(*name)
                .and_then(|vs| read::<typed::Compared>(vs).parent)
                .is_some_and(|parent| parent != 0.0)
    };
    candidates
        .iter()
        .copied()
        .find(non_finite)
        .or_else(|| candidates.iter().copied().find(collapsed))
        .or_else(|| {
            named
                .iter()
                .copied()
                .find(|name| latest.get(*name).is_some_and(Value::is_number))
        })
        .or(named.first().copied())
}

fn periodic_pause(run: &Snapshot, history: &Snapshot, silence: f64) -> bool {
    let Some(stage) = run.phases.last() else {
        return false;
    };
    let Some(done) = stage.done else { return false };
    let occurrence = run.phases.iter().filter(|p| p.name == stage.name).count() - 1;
    let Some(previous) = history
        .phases
        .iter()
        .filter(|p| p.name == stage.name)
        .nth(occurrence)
    else {
        return false;
    };
    let mut points: Vec<&(usize, f64, f64)> = Vec::new();
    for point in history
        .timing
        .progress_points
        .iter()
        .filter(|point| point.0 == previous.occurrence)
    {
        if points.last().is_none_or(|last| point.2 > last.2) {
            points.push(point);
        }
    }
    let mut gaps: Vec<_> = points
        .windows(2)
        .filter_map(|pair| {
            let gap = pair[1].1 - pair[0].1;
            (gap > 0.0 && pair[1].2 > pair[0].2).then_some(gap / (pair[1].2 - pair[0].2))
        })
        .collect();
    if gaps.len() < 4 {
        return false;
    }
    gaps.sort_by(f64::total_cmp);
    let typical = gaps[gaps.len() / 2];
    let pauses: Vec<_> = points
        .windows(2)
        .filter_map(|pair| {
            let step = pair[0].2;
            let gap = pair[1].1 - pair[0].1;
            (step > 0.0 && pair[1].2 > step && gap > 4.0 * typical * (pair[1].2 - step))
                .then_some((step, gap))
        })
        .collect();
    pauses.iter().enumerate().any(|(index, &(step, gap))| {
        let interval = pauses.get(index + 1).map_or(step, |next| next.0 - step);
        // A known pause earns at most twice its observed duration at its next interval.
        interval > 0.0
            && done >= interval
            && (done % interval).abs() < 1e-6
            && silence <= 2_000.0 * gap
    })
}

/// The estimator's inputs for this run, and the offset that maps its host times to the laptop.
fn estimate_input(
    fold: &Fold,
    life: &Lifecycle,
    stages: &[estimate::Stage],
    now: i64,
) -> (estimate::Input, i64) {
    let clock = fold.status.clock;
    let offset = clock.map_or(0, |(host, laptop)| host - laptop);
    let snapshot = fold.snapshot.as_deref();
    let run = estimate::Run {
        started_at: life.start() as f64,
        contact_lost: life.contact_lost(),
        ends_at: life.ends_at().map(|at| at as f64),
        machine_cost_unknown: matches!(
            life.kind.as_str(),
            "openresearch_job" | "hf_job" | "modal_job" | "vercel_job"
        ),
    };
    let empty;
    let signals = match snapshot {
        Some(snapshot) => snapshot,
        None => {
            empty = Snapshot::new(&life.run.id, "", "");
            &empty
        }
    };
    let clock = clock.map(|(host, laptop)| (host as f64, laptop as f64));
    let mut input = estimate::with_signals(run, signals, stages, clock, now as f64);
    if snapshot.is_none() {
        // Nothing reported: the run has been going since it started, on the laptop's clock.
        input.as_of = now as f64;
        input.now = now as f64;
    }
    // An ended run's last signals are often folded after it ended; it is evaluated at its end.
    input.as_of = input.as_of.min(input.now);
    (input, offset)
}

/// One evaluation: the summary and the monitor, without the numbers that publishing assigns.
struct Evaluated {
    summary: Value,
    body: Value,
    /// Slices of progress the estimate timed.
    slices: usize,
}

/// `parent` and `earlier` are the checkpoints of the runs `life` names so.
fn evaluate(
    fold: &Fold,
    life: &Lifecycle,
    parent: Option<&Snapshot>,
    earlier: Option<&Snapshot>,
    now: i64,
) -> Evaluated {
    let snapshot = fold.snapshot.as_deref();
    let (state, reason) = availability(fold, life, now);
    let last_collected = fold.status.last_collected_at;
    // Time the laptop did not watch is unknown: nothing advances past the last collection.
    let at = if !life.live() {
        life.end()
    } else if state == "live" {
        now
    } else {
        last_collected.unwrap_or(now).min(now)
    };
    // When the data last changed or was last confirmed, so a quiet run publishes nothing new.
    let known = last_collected.unwrap_or(0).max(life.run.updated_at);
    let as_of = if life.live() {
        known.min(at)
    } else {
        known.max(at)
    };
    // The run's own plan, when it declared one, else its experiment's.
    let (configured, plan_problem) =
        match super::view::stored_plan(&life.run.experiment_id, life.settings.as_deref()) {
            Ok(plan) => (plan, None),
            Err(error) => (Vec::new(), Some(format!("{error:#}"))),
        };
    let plan = snapshot
        .and_then(|s| s.plan.as_deref())
        .unwrap_or(&configured);
    let planned = !plan.is_empty();
    // A plan that counts work the run reports only as rows: its bar has no step to move by.
    let disagrees = snapshot
        .filter(|s| planned && !s.phases.iter().any(|phase| phase.done.is_some()))
        .and_then(|s| {
            let (table, rows) = s.rows.iter().max_by_key(|(_, rows)| rows.len())?;
            let stage = plan.iter().find(|stage| stage.of.is_some())?;
            Some(json!({
                "stage": stage.phase, "of": stage.of, "unit": stage.unit,
                "table": table, "rows": rows.len(),
            }))
        });
    let parent_done = life
        .parent
        .as_ref()
        .is_some_and(|p| Phase::parse(&p.status) == Some(Phase::Done));
    let timed: Vec<_> = earlier
        .map(|run| (run, true, estimate::TimedBy::Earlier))
        .into_iter()
        .chain(parent.map(|run| (run, parent_done, estimate::TimedBy::Parent)))
        .collect();
    let stages = estimate::stages(plan, snapshot, life.phase == Some(Phase::Done), &timed);
    let (input, offset) = estimate_input(fold, life, &stages, at);
    let laptop = |host: f64| (host - offset as f64).round() as i64;
    let output = estimate::estimate(&input);
    let reasons: Vec<String> = match &output {
        Ok(output) => output.errors.iter().map(ToString::to_string).collect(),
        Err(error) => vec![error.to_string()],
    };
    let mut output = output.ok();
    if let (Some(snapshot), Some(output)) = (snapshot, output.as_mut()) {
        if output.stall_ms.is_some_and(|silence| {
            silence > 0.0
                && std::iter::once(snapshot)
                    .chain(parent)
                    .any(|history| periodic_pause(snapshot, history, silence))
        }) {
            output.stall_ms = Some(0.0);
        }
    }
    let started = life.started();
    let last_phase = snapshot.and_then(|s| s.phases.len().checked_sub(1));
    // The stage the run is in, or with a plan its first before any began.
    let current = stages
        .iter()
        .position(|stage| stage.phase.is_some() && stage.phase == last_phase);
    // How many times as long a step of this stage takes as one of the run that timed it, once
    // four slices of its own pace are measured.
    let pace = (|| {
        let prior = stages.get(current?)?.prior?;
        output.as_ref().filter(|o| o.completed_slices >= 4)?;
        let (first, last) = (input.points.first()?, input.points.last()?);
        let mine = (last.at - first.at) / (last.done - first.done);
        let theirs = prior.per_unit_ms?;
        let times = mine / theirs;
        (life.live() && times.is_finite() && times >= PACE_NOTED).then(|| {
            let than = match prior.by {
                estimate::TimedBy::Earlier => "earlier",
                estimate::TimedBy::Parent => "parent",
            };
            json!({"times": (times * 2.0).round() / 2.0, "than": than})
        })
    })();

    // A run that finished did all it had to, however much that was.
    let done = life.phase == Some(Phase::Done);
    let finished = done && snapshot.and_then(Snapshot::progress).is_some();
    // Every stage of a plan that finished is done; the ones it skipped are not segments.
    let planned_done = done && planned;
    let finished = |fill: Option<f64>| {
        if planned_done {
            Some(1.0)
        } else {
            fill.or(finished.then_some(1.0))
        }
    };
    let segments: Vec<Value> = output.as_ref().map_or_else(Vec::new, |o| {
        if o.whole.is_none() {
            let fill = snapshot
                .and_then(Snapshot::progress)
                .and_then(|phase| Some(phase.done? / phase.of.filter(|of| *of > 0.0)?))
                .map(|fill| fill.clamp(0.0, 1.0))
                .or(o.phase_fraction);

            return vec![json!({"weight": 1.0, "fill": finished(fill)})];
        }
        o.segments
            .iter()
            .map(|s| json!({"weight": s.weight, "fill": finished(s.fill)}))
            .collect()
    });
    let progressed = snapshot.and_then(Snapshot::progress);
    let progress = if !planned {
        progressed.map(|phase| (last_phase.unwrap_or(0), phase.done))
    } else {
        Some((
            current.unwrap_or(0),
            current.and(snapshot.and_then(|s| s.phases.last()?.done)),
        ))
    };
    let stall_ms = output
        .as_ref()
        .and_then(|o| o.stall_ms)
        .map(|ms| ms.round() as i64);
    let progress = progress.map(|(index, done)| {
        let last_at = input
            .points
            .last()
            .filter(|_| input.placed)
            .map(|p| laptop(p.at));
        json!({
            "phase": index,
            "done": done,
            "segments": segments,
            "whole": finished(output.as_ref().and_then(|o| o.whole)),
            "lastAt": last_at,
            "stallMs": stall_ms,
        })
    });
    let whole = finished(output.as_ref().and_then(|o| o.whole)).filter(|_| started);
    // A bar or counter read from the log times only itself: more work may follow it, unless a
    // declared plan says what does.
    let floor = !planned
        && snapshot.is_some_and(|s| {
            s.progress().is_some_and(|phase| {
                !phase.name.is_empty() || matches!(phase.source.as_str(), "detected" | "pattern")
            }) && !s.several_bars()
        });
    let estimating = || {
        json!({
            "loMs": null, "midMs": null, "hiMs": null, "at": at, "pending": true,
            "pastLimitMs": null, "floor": floor,
        })
    };
    let estimate = match output.as_ref() {
        Some(output) => output
            .estimate
            .as_ref()
            .map(|eta| {
                let range = eta.range;
                let mut estimate = json!({
                    "loMs": range.map(|r| r.lo_ms.round() as i64),
                    "midMs": range.map(|r| r.mid_ms.round() as i64),
                    "hiMs": range.map(|r| r.hi_ms.round() as i64),
                    "at": laptop(eta.at),
                    "pending": eta.pending,
                    "pastLimitMs": eta.past_limit_ms.map(|ms| ms.round() as i64),
                    "floor": floor || eta.floor,
                });
                if eta.floor {
                    // The stages, this one or to come, that no earlier run timed.
                    let from = current.unwrap_or(0);
                    estimate["untimed"] = stages
                        .iter()
                        .enumerate()
                        .filter(|(index, stage)| {
                            !stage.skipped
                                && stage.prior.is_none()
                                && (*index > from || *index == from && stage.of.is_none())
                        })
                        .map(|(_, stage)| json!(stage.name))
                        .collect();
                }
                estimate
            })
            ,
        // Timing the estimator cannot read leaves the estimate pending, saying why.
        None => Some(estimating()),
    };
    let estimate = estimate.filter(|_| started && life.live());
    let rules = life.rules.as_deref().unwrap_or_default();
    let budget = rules.iter().find_map(|rule| match rule.when {
        super::rules::When::CostAbove { usd } => Some(usd),
        _ => None,
    });
    let cost = output.as_ref().map(|o| &o.cost).and_then(|cost| {
        (input.machine_cost_unknown || cost.spend.is_some()).then(|| {
            json!({
                "soFar": cost.so_far,
                "projected": cost.projected,
                "spend": cost.spend,
                "budget": budget,
            })
        })
    });
    let limit = life.ends_at().map(|ends_at| json!({"endsAt": ends_at}));
    let phases: Vec<Value> = if planned {
        let occurrences = snapshot.map_or(&[][..], |s| &s.phases);
        // A finished stage's end is when the next began; the last one of an ended run, its log's.
        let log_end = snapshot
            .and_then(|s| s.timing.last_log_at)
            .filter(|_| !life.live());
        stages
            .iter()
            .map(|stage| {
                let occurrence = stage.phase.and_then(|index| occurrences.get(index));
                let last = stage.phase.is_some() && stage.phase == last_phase;
                let ended = occurrence
                    .and_then(|o| o.ended_at)
                    .or(log_end.filter(|_| last));
                let mut entry = json!({
                    "name": stage.name,
                    "of": stage.of,
                    "unit": stage.unit,
                    "priorMs": stage.prior.map(|prior| prior.ms.round() as i64),
                    "startedAt": occurrence.and_then(|o| o.started_at).map(|ms| ms - offset),
                    "endedAt": ended.map(|ms| ms - offset),
                    "planned": stage.planned,
                });
                if stage.skipped {
                    entry["skipped"] = json!(true);
                }
                entry
            })
            .collect()
    } else {
        snapshot.map_or_else(Vec::new, |s| {
            s.phases
                .iter()
                .zip(&stages)
                .map(|(p, stage)| {
                    json!({
                        "name": p.name,
                        "of": p.of,
                        "unit": p.unit,
                        "priorMs": stage.prior.map(|prior| prior.ms.round() as i64),
                        "startedAt": p.started_at.map(|ms| ms - offset),
                        "endedAt": p.ended_at.map(|ms| ms - offset),
                    })
                })
                .collect()
        })
    };
    let (view, view_from, view_problem) = view_of(life, snapshot);
    let shown: typed::View = read(&view);
    let parent_ended = life
        .parent
        .as_ref()
        .is_some_and(|p| Phase::parse(&p.status).is_some_and(Phase::is_terminal));
    let compared = parent.map(|parent| (parent, parent_ended));
    let at_step = versus(&shown, snapshot, compared, Compare::Step);
    let at_end = if life.live() {
        serde_json::Map::new()
    } else {
        versus(&shown, snapshot, compared, Compare::Final)
    };
    // Each signal compares its own way, else at the same step while the run goes and with what the
    // parent ended with once it ended.
    let versus: serde_json::Map<String, Value> = shown
        .specs()
        .filter_map(|(name, spec)| {
            let step = match spec.vs.as_deref() {
                Some(vs) => vs == "step",
                None => life.live(),
            };
            let by = if step { &at_step } else { &at_end };
            by.get(name).map(|vs| (name.clone(), vs.clone()))
        })
        .collect();
    let stepped = snapshot.is_some_and(|s| s.phases.iter().any(|p| p.done.is_some()));
    let x_name = if stepped { "step" } else { "elapsed" };
    let x_max = snapshot
        .and_then(Snapshot::progress)
        .and_then(|p| p.of)
        .or(current.and_then(|index| stages[index].of))
        .filter(|_| stepped);
    let latest = snapshot.map_or_else(BTreeMap::new, |s| s.latest.clone());
    let blocks = &shown.blocks[..];
    let tables = |snapshot: Option<&Snapshot>, wanted: &dyn Fn(&typed::Block) -> bool| {
        blocks
            .iter()
            .filter(|block| wanted(block))
            .filter_map(typed::Block::rows)
            .filter_map(|name| snapshot.and_then(|s| s.rows.get_key_value(name)))
            .map(|(name, rows)| (name.clone(), json!(rows)))
            .collect::<serde_json::Map<String, Value>>()
    };
    let rows = tables(snapshot, &|_| true);
    let mut groups = BTreeMap::<&str, BTreeMap<&str, Value>>::new();
    for block in blocks {
        if let (Some(table), Some(by)) = (block.bars.as_deref(), block.by.as_deref()) {
            groups
                .entry(table)
                .or_default()
                .entry(by)
                .or_insert_with(|| {
                    let rows = snapshot
                        .and_then(|s| s.rows.get(table))
                        .map_or(&[][..], Vec::as_slice);
                    outcome_groups(rows, by)
                });
        }
    }
    let parent_body = life.parent.as_ref().zip(parent).map(|(run, parent)| {
        let phase = snapshot
            .and_then(|s| s.phases.last())
            .map(|p| p.name.as_str())
            .filter(|name| !name.is_empty() && parent.phases.iter().any(|p| p.name == *name));
        let ghosts: Vec<&str> = blocks
            .iter()
            .filter(|block| block.ghosts_parent() && block.from.is_none())
            .flat_map(typed::Block::chart)
            .collect();
        // On the step axis a line is one stage's: the parent's goes under the child's of the same
        // stage, and under any while either has none to say.
        let shown =
            |name: &str| x_name != "step" || snapshot.is_none_or(|s| same_stage(s, parent, name));
        let series: serde_json::Map<String, Value> = parent
            .series
            .iter()
            .filter(|(name, _)| ghosts.contains(&name.as_str()) && shown(name))
            .map(|(name, points)| (name.clone(), json!(points)))
            .collect();
        let rows = tables(Some(parent), &|block| {
            block.table.is_some() && block.vs.is_some()
                || block.ghosts_parent() && block.from.is_some()
        });
        json!({"runId": run.id, "phase": phase, "series": series, "rows": rows})
    });
    let best: serde_json::Map<String, Value> = shown
        .specs()
        .filter(|(_, spec)| spec.pick.as_deref() == Some("best"))
        .filter_map(|(name, spec)| {
            let snapshot = snapshot?;
            let values = snapshot
                .series
                .get(name)
                .into_iter()
                .flatten()
                .filter_map(|point| point.1)
                .chain(snapshot.latest.get(name).and_then(Value::as_f64))
                .filter(|value| value.is_finite());
            let best = if spec.lower_is_better() {
                values.min_by(f64::total_cmp)
            } else {
                values.max_by(f64::total_cmp)
            };
            best.map(|best| (name.clone(), json!(best)))
        })
        .collect();
    let source = snapshot.and_then(|s| {
        s.phases
            .last()
            .map(|p| p.source.clone())
            .or_else(|| (!s.latest.is_empty()).then(|| "declared".to_owned()))
    });
    let generation = snapshot.map_or("", |s| s.generation.as_str());
    let is_default = read::<typed::ViewFrom>(&view_from).is_default == Some(true);
    let prior_view = (is_default && blocks.is_empty())
        .then(|| read::<typed::View>(&default_view(earlier.or(parent))));
    let timing_view = prior_view.as_ref().unwrap_or(&shown);
    let planned_signal_blocks = blocks.iter().filter_map(|block| {
        let phase = block.phase.as_deref()?;
        let chart = block.chart.is_some() && block.from.is_none();
        let stats = block.stats.is_some();
        (chart || stats).then_some((phase, block))
    });
    let displayed: Vec<&str> = timing_view
        .headline()
        .chain(timing_view.blocks.iter().flat_map(|block| {
            block
                .chart()
                .chain(block.series.iter().filter_map(|series| series.y.as_deref()))
        }))
        .chain(
            planned_signal_blocks
                .clone()
                .filter(|(phase, _)| plan.iter().any(|stage| stage.phase == *phase))
                .flat_map(|(_, block)| block.stats()),
        )
        .collect();
    let first_work = snapshot.and_then(|snapshot| first_work_stage(snapshot, &displayed, planned));
    let first_observed = first_work.and_then(|phase| match phase {
        None => Some(0),
        Some(phase) => stages.iter().position(|stage| stage.phase == Some(phase)),
    });
    let has_work = first_work.is_some();
    let matching_stage = |prior: &Snapshot, index: usize| {
        let name = &prior.phases[index].name;
        let occurrence = prior.phases[..index]
            .iter()
            .filter(|phase| phase.name == *name)
            .count();
        stages
            .iter()
            .enumerate()
            .filter(|(_, stage)| stage.name == *name)
            .nth(occurrence)
            .map(|(index, _)| index)
    };
    let guess = if life.live() {
        let historical = timed.iter().find_map(|(prior, _, _)| {
            let Some(first) = first_work_stage(prior, &displayed, planned)? else {
                return Some(0);
            };
            matching_stage(prior, first)
        });
        let viewed = stages.iter().position(|stage| {
            stage.planned
                && !stage.skipped
                && planned_signal_blocks
                    .clone()
                    .any(|(phase, _)| stage.name == phase)
        });
        historical.into_iter().chain(viewed).min().map(|first| {
            if planned {
                first.max(current.unwrap_or(0))
            } else {
                first
            }
        })
    } else {
        None
    };
    let setup = (started && life.live() && fold.error.is_none() && !has_work).then(|| {
        let line = snapshot
            .map(|s| s.last_line.as_str())
            .filter(|line| !line.is_empty() && find_secret(line).is_none());
        let stage = snapshot
            .and_then(|s| s.phases.last())
            .map(|phase| phase.name.as_str())
            .filter(|name| !name.is_empty());
        let current_end = || {
            let Some(current) = current else {
                return Some(life.start() as f64);
            };
            if let Some(eta) = output.as_ref().and_then(|o| o.current_phase.as_ref()) {
                if let Some(range) = eta.range {
                    return Some(laptop(eta.at) as f64 + range.mid_ms);
                }
            }
            let prior = stages[current].prior?;
            let end = if let Some(point) = input.points.last() {
                let total = input.phases[input.current].total?;
                let remaining = (1.0 - point.done / total).clamp(0.0, 1.0);
                let anchor = if input.placed { laptop(point.at) } else { at };
                anchor as f64 + prior.ms * remaining
            } else {
                laptop(snapshot?.phases.last()?.started_at? as f64) as f64 + prior.ms
            };
            (end > at as f64).then_some(end)
        };
        let starts_at = if planned {
            guess.and_then(|first| {
                if current == Some(first) {
                    let began = snapshot?.phases.last()?.started_at;
                    return Some(began.map_or(at, |ms| laptop(ms as f64)) as f64);
                }
                let from = current.map_or(0, |current| current + 1);
                let future: Option<f64> = stages[from..first]
                    .iter()
                    .map(|stage| {
                        if stage.skipped {
                            Some(0.0)
                        } else {
                            stage.prior.map(|prior| prior.ms)
                        }
                    })
                    .sum();
                Some(current_end()? + future?)
            })
        } else {
            // Without a plan, only the earlier run knows which stages lie ahead.
            timed.iter().find_map(|(prior, _, _)| {
                let first = first_work_stage(prior, &displayed, planned)?.unwrap_or(0);
                let from = if let Some(current) = current {
                    let index = (0..prior.phases.len())
                        .find(|index| matching_stage(prior, *index) == Some(current))?;
                    if index >= first {
                        return Some(at as f64);
                    }
                    index + 1
                } else {
                    0
                };
                let future: Option<f64> = prior.phases[..first]
                    .iter()
                    .enumerate()
                    .skip(from)
                    .map(|(index, phase)| {
                        matching_stage(prior, index)
                            .and_then(|index| stages[index].prior.map(|prior| prior.ms))
                            .or_else(|| Some((phase.ended_at? - phase.started_at?) as f64))
                    })
                    .sum();
                Some(current_end()? + future?)
            })
        };
        let starts_at = starts_at
            .filter(|starts_at| starts_at.is_finite())
            .map(|starts_at| starts_at.round() as i64);
        json!({ "line": line, "stage": stage, "startsAt": starts_at })
    });

    let first_data = first_observed.or(guess);
    let stage_order = json!({
        "index": current,
        "count": planned.then_some(stages.len()),
        "first": first_data,
    });

    let headline_name = headline(&shown, &latest, &versus);
    let headline = headline_name.map(|name| {
        let label = shown.spec(name).label;
        json!({
            "name": name,
            "label": label.as_deref().unwrap_or(name),
            "value": latest.get(name),
        })
    });
    let mut referenced: serde_json::Map<String, Value> = shown
        .names()
        .filter_map(|name| {
            latest
                .get(name)
                .map(|value| (name.to_owned(), value.clone()))
        })
        .collect();
    for (name, spec) in shown.specs() {
        if spec.better.is_some() {
            let comparison = versus.get(name).cloned().unwrap_or(Value::Null);
            referenced.insert(format!("{name}.vs"), comparison);
        }
    }
    let said: typed::Watch = read(&life.watch);
    let counts = said.counts.unwrap_or_default();
    for (pattern, count) in &counts {
        referenced.insert(
            format!("count:{}", Value::from(pattern.as_str())),
            count.clone(),
        );
    }
    let open = super::flags::open(&life.flags);
    let open_flag = open.map(read::<typed::Flag>);
    let mut watch = life.watch.clone();
    let flag_look = open_flag.as_ref().and_then(|flag| flag.look_id.as_deref());
    let said_sentence: typed::Sentence = read(&said.sentence);
    let sentence = if has_work && said_sentence.setup == Some(true)
        || flag_look.is_some() && flag_look == said_sentence.look_id.as_deref()
    {
        watch["sentence"] = Value::Null;
        Value::Null
    } else {
        said.sentence
    };
    let stage = json!(current.map(|index| {
        let stage = &stages[index];
        json!({"name": stage.name, "done": progressed.and_then(|phase| phase.done), "of": stage.of, "unit": stage.unit})
    }));
    let bindings = Value::Object(referenced);
    let summary_estimate = estimate
        .as_ref()
        .and_then(Value::as_object)
        .map(|estimate| {
            let mut estimate = estimate.clone();
            estimate.remove("pastLimitMs");
            estimate
        });
    // A flag no one settled waits after the run ends too; it colours a run that finished.
    let flagged = open.is_some() && (life.live() || life.phase == Some(Phase::Done));
    let mut summary = json!({
        "tone": match (life.revising, flagged) {
            (true, _) => "revising",
            (false, true) => "flag",
            (false, false) => tone(life.phase),
        },
        "whole": whole,
        "stageOrder": stage_order,
        "stage": stage,
        "headline": headline,
        "logError": life.log_error,
        "sentence": sentence,
        "bindings": bindings,
        "signals": shown.signals,
        "estimate": summary_estimate,
        "limitEndsAt": life.ends_at(),
        "flag": open.zip(open_flag.as_ref()).map(|(flag, fields)| {
            let mut summary = json!({
                "id": fields.id, "state": fields.state, "template": fields.template,
                "text": super::flags::sentence(flag), "bindings": fields.bindings,
            });
            if let Some(handback) = flag.get("handback") {
                summary["handback"] = handback.clone();
            }
            summary
        }),

        "setup": setup,
        "generation": generation,
        "asOf": as_of,
    });
    if matches!(state, "stale" | "rebuilding") {
        summary["availability"] = json!({"state": state, "reason": reason});
    } else if state == "unavailable" {
        let message = if fold.error.is_some() {
            SIGNALS_UNREADABLE
        } else {
            reason.as_deref().unwrap_or(SIGNALS_UNREADABLE)
        };
        summary["unavailable"] = json!(message);
    }
    // A plan's stages, so a line's underline is segmented without the full monitor.
    if started && (planned && stages.len() > 1 || whole.is_none()) {
        summary["segments"] = json!(segments);
    }
    let text = status_text(
        life,
        fold,
        &watch,
        &StatusFacts {
            signals: &shown.signals,
            whole,
            estimate: estimate.as_ref(),
            estimate_reasons: &reasons,
            cost: cost.as_ref(),
            stall_ms: stall_ms.filter(|_| progress.is_some()),
            degraded: state != "live",
            at,
            versus: &versus,
            view_problem: view_problem.as_deref().or(plan_problem.as_deref()),
            disagrees: disagrees.as_ref(),
            stages: planned.then(|| (&phases[..], current)),
            stage: &stage,
            stage_position: current
                .zip(first_observed)
                .filter(|(index, first)| planned && life.live() && index >= first)
                .map(|(index, first)| (index - first + 2, phases.len() - first + 1)),
            pace: pace.as_ref(),
            setup: setup.as_ref(),
            bindings: &bindings,
        },
    );
    let mut body = json!({
        "runId": life.run.id,
        "generation": generation,
        "asOf": as_of,
        "availability": {
            "state": state,
            "reason": reason,
            "omitted": snapshot.map_or_else(BTreeMap::new, |s| s.omitted.clone()),
        },
        "view": view,
        "viewFrom": view_from,
        "source": source,
        "phases": phases,
        "stageOrder": stage_order,
        "progress": progress,
        "x": {"name": x_name, "max": x_max},
        "latest": latest,
        "parent": parent_body,
        "headline": headline_name,
        "logError": life.log_error,
        "pace": pace,
        "versus": {"step": at_step, "final": at_end},
        "rows": rows,
        "groups": groups,
        "counts": counts,
        "estimate": estimate,
        "limit": limit,
        "cost": cost,
        "watch": watch_body(&watch),
        "sentence": sentence,
        "flagId": open_flag.as_ref().map(|flag| &flag.id),
        "flags": life.flags,
        "setup": setup,
        "disagrees": disagrees,
        "revising": life.revising,
        "brief": brief(life.settings.as_deref()),
        "rules": rules.iter().map(super::rules::Rule::shown).collect::<Vec<_>>(),
        "statusText": text,
    });
    if !life.live() && fold.status.state.as_deref() == Some("incomplete") {
        body["availability"]["collectionIncomplete"] = json!(true);
    }
    if !snapshot.is_some_and(|s| s.phases.iter().any(|p| !p.name.is_empty())) {
        let view = body.get_mut("view");
        let blocks = view.and_then(|view| view.get_mut("blocks"));
        if let Some(blocks) = blocks.and_then(Value::as_array_mut) {
            for block in blocks.iter_mut().filter_map(Value::as_object_mut) {
                block.remove("phase");
            }
        }
    }
    if !best.is_empty() {
        body["best"] = json!(best);
    }
    Evaluated {
        summary,
        body,
        slices: output.as_ref().map_or(0, |o| o.completed_slices),
    }
}

/// What the experiment's config tells the watcher, label by label in the brief's own order.
fn brief(settings: Option<&str>) -> Value {
    let settings: Value = settings
        .and_then(|raw| serde_json::from_str(raw).ok())
        .unwrap_or(Value::Null);
    let brief = read::<typed::Settings>(&settings).brief;
    super::view::BRIEF_LABELS
        .iter()
        .filter_map(|label| {
            let text = brief.get(label).and_then(Value::as_str)?.trim();
            (!text.is_empty()).then(|| json!({"label": label, "text": text}))
        })
        .collect()
}

/// The watch as the page reads it: everything but the sentence and the counts, which it reads
/// beside it.
fn watch_body(watch: &Value) -> Value {
    let mut body = watch.clone();
    if let Some(body) = body.as_object_mut() {
        body.remove("sentence");
        body.remove("counts");
    }
    body
}

/// The revisions, lifecycle phase and summary last published, which list an ended run
/// without reading its checkpoint.
#[derive(Clone)]
struct Published {
    generation: String,
    phase: Option<Phase>,
    fold_rev: u64,
    rev: u64,
    series_rev: u64,
    hash: String,
    summary: Value,
}

impl Published {
    /// Whatever of the pointer in a run's monitor `state` can be read; the counters only grow from
    /// what was stored.
    fn read(state: &Value) -> Option<Self> {
        let published = read::<typed::MonitorState>(state).published;
        published.is_object().then(|| {
            let stored: typed::StoredPublished = read(&published);
            let summary: typed::Summary = read(&stored.summary);
            Self {
                generation: summary.generation.unwrap_or_default(),
                phase: stored.phase.as_deref().and_then(Phase::parse),
                fold_rev: stored.fold_rev.unwrap_or_default(),
                rev: summary.rev.unwrap_or_default(),
                series_rev: stored.series_rev.unwrap_or_default(),
                hash: stored.hash.unwrap_or_default(),
                summary: stored.summary,
            }
        })
    }

    fn json(&self) -> Value {
        json!({
            "phase": self.phase.map(Phase::as_str),
            "foldRev": self.fold_rev,
            "seriesRev": self.series_rev,
            "hash": self.hash,
            "summary": self.summary,
        })
    }
}

/// A run's monitor at one `rev`.
pub(crate) struct Projection {
    summary: Value,
    /// Null for an ended run listed from its stored summary, until it is opened.
    body: Value,
    snapshot: Option<Arc<Snapshot>>,
    published: Published,
    slices: usize,
}

impl Projection {
    pub(crate) fn summary(&self) -> &Value {
        &self.summary
    }

    /// The checkpoint the projection read.
    pub(crate) fn snapshot(&self) -> Option<&Snapshot> {
        self.snapshot.as_deref()
    }

    pub(crate) fn etag(&self) -> String {
        format!("\"{}:{}\"", self.published.generation, self.published.rev)
    }

    /// The whole monitor, with every series point the checkpoint keeps.
    pub(crate) fn monitor(&self) -> Value {
        let mut monitor = self.body.clone();
        monitor["series"] = series_json(self.snapshot.as_deref(), None);
        monitor
    }
}

fn series_json(snapshot: Option<&Snapshot>, from: Option<&BTreeMap<String, usize>>) -> Value {
    let Some(snapshot) = snapshot else {
        return json!({});
    };
    let series: serde_json::Map<String, Value> = snapshot
        .series
        .iter()
        .filter_map(|(name, points)| {
            let start = from.map_or(0, |lens| lens.get(name).copied().unwrap_or(0));
            let points = points.get(start..).filter(|p| !p.is_empty())?;
            Some((name.clone(), json!(points)))
        })
        .collect();
    Value::Object(series)
}

/// The rows of the view's table after `from` of them.
fn rows_after(body: &Value, snapshot: Option<&Snapshot>, from: &BTreeMap<String, usize>) -> Value {
    let Some(snapshot) = snapshot else {
        return json!({});
    };
    let rows: serde_json::Map<String, Value> = typed::Body::of(body)
        .rows
        .as_object()
        .into_iter()
        .flat_map(|rows| rows.keys())
        .filter_map(|name| {
            let start = from.get(name).copied().unwrap_or(0);
            let rows = snapshot
                .rows
                .get(name)?
                .get(start..)
                .filter(|r| !r.is_empty())?;
            Some((name.clone(), json!(rows)))
        })
        .collect();
    Value::Object(rows)
}

pub(super) const MAX_OUTCOME_GROUPS: usize = 32;

fn outcome_groups(rows: &[orx_signals::Signals], by: &str) -> Value {
    let mut groups = BTreeMap::<String, (usize, usize)>::new();
    for row in rows.iter().rev() {
        let key = match row.get(by) {
            Some(Value::String(key)) if !key.trim().is_empty() => key.clone(),
            Some(Value::Number(key)) => key.to_string(),
            _ => continue,
        };
        if groups.len() == MAX_OUTCOME_GROUPS && !groups.contains_key(&key) {
            continue;
        }
        let (ok, n) = groups.entry(key).or_default();
        match row.get("outcome").map(super::view::outcome) {
            Some("correct") => {
                *ok += 1;
                *n += 1;
            }
            Some("wrong" | "error") => *n += 1,
            _ => {}
        }
    }
    Value::Array(
        groups
            .into_iter()
            .map(|(key, (ok, n))| json!({"key": key, "ok": ok, "n": n}))
            .collect(),
    )
}

/// How long each series and row table is, and how many rows the fold has dropped in all.
#[derive(Clone, PartialEq, Default)]
struct Lengths {
    series: BTreeMap<String, usize>,
    rows: BTreeMap<String, usize>,
    rows_dropped: u64,
}

impl Lengths {
    fn of(snapshot: Option<&Snapshot>) -> Self {
        let Some(snapshot) = snapshot else {
            return Self::default();
        };
        Self {
            series: snapshot
                .series
                .iter()
                .map(|(name, points)| (name.clone(), points.len()))
                .collect(),
            rows: snapshot
                .rows
                .iter()
                .map(|(name, rows)| (name.clone(), rows.len()))
                .collect(),
            rows_dropped: snapshot.omitted.get("rows").copied().unwrap_or(0),
        }
    }

    /// How many rows left the front of each table when `later` only adds to these, its tables
    /// past the fold's row cap sliding forward; `was` and `now` are the checkpoints they measure.
    fn slid(
        &self,
        later: &Self,
        was: Option<&Snapshot>,
        now: Option<&Snapshot>,
    ) -> Option<BTreeMap<String, usize>> {
        let series_grew = self
            .series
            .iter()
            .all(|(name, len)| later.series.get(name).is_some_and(|later| later >= len));
        if !series_grew {
            return None;
        }
        let dropped = later.rows_dropped.checked_sub(self.rows_dropped)?;
        let mut slid = BTreeMap::new();
        for (name, &len) in &self.rows {
            let left = if dropped == 0 {
                (later.rows.get(name).copied().unwrap_or(0) >= len).then_some(0)?
            } else {
                let old = was?.rows.get(name).map_or(&[][..], Vec::as_slice);
                let new = now?.rows.get(name).map_or(&[][..], Vec::as_slice);
                let most = len.min(usize::try_from(dropped).unwrap_or(usize::MAX));
                (0..=most).find(|&k| new.get(..len - k) == old.get(k..))?
            };
            if left > 0 {
                slid.insert(name.clone(), left);
            }
        }
        Some(slid)
    }
}

fn hash(evaluated: &Evaluated, snapshot: Option<&Snapshot>) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(evaluated.summary.to_string());
    hasher.update(evaluated.body.to_string());
    if let Some(s) = snapshot {
        hasher.update(format!("{}:{}:{}", s.generation, s.rev, s.series_rev));
    }
    format!("{:x}", hasher.finalize())[..16].to_owned()
}

#[derive(Clone)]
struct Entry {
    projection: Arc<Projection>,
    /// The checkpoint's and the status file's stamps when last read.
    stamps: [Option<FileStamp>; 2],
    /// The checkpoint is held only while the run is live.
    fold: Fold,
    live: bool,
    life_key: String,
    evaluated_at: i64,
    lengths: Lengths,
    fold_series_rev: u64,
    /// Why its last projection failed, as logged; the projection shown then says it failed.
    failed: Option<String>,
}

/// One run's place in the cache. `turn` is held by the one projecting it, across the read, the
/// store write and the event, and is never waited on while there is a projection to show.
#[derive(Default)]
struct Slot {
    held: Mutex<Option<Arc<Entry>>>,
    turn: Mutex<()>,
}

impl Slot {
    fn held(&self) -> Result<Option<Arc<Entry>>> {
        Ok(self
            .held
            .lock()
            .map_err(|_| anyhow!("A run monitor is poisoned"))?
            .clone())
    }
}

type Key = (PathBuf, String);

/// What a reader is told while a run's projection fails; why is logged.
const MONITOR_FAILED: &str = "Couldn't update this run's progress. OpenResearch is trying again.";
const SIGNALS_UNREADABLE: &str =
    "Couldn't read the progress saved for this run. Its log shows what it printed.";

const MONITOR_UNREAD: &str = "Couldn't load this run's progress. Try again in a moment.";
const SERIES_MOVING: &str =
    "This run's progress changed each time it was read. Try again in a moment.";

/// Ended runs whose projection stays in memory after they were last opened.
const ENDED_HELD: usize = 32;

#[derive(Default)]
struct Cache {
    slots: HashMap<Key, Arc<Slot>>,
    /// Ended runs held, least recently projected first.
    ended: std::collections::VecDeque<Key>,
}

fn cache() -> Result<std::sync::MutexGuard<'static, Cache>> {
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    CACHE
        .get_or_init(Mutex::default)
        .lock()
        .map_err(|_| anyhow!("The run monitor cache is poisoned"))
}

fn key(store: &Store, run: &str) -> Key {
    (store.data_dir().to_path_buf(), run.to_owned())
}

fn slot(store: &Store, run: &str) -> Result<Arc<Slot>> {
    Ok(cache()?.slots.entry(key(store, run)).or_default().clone())
}

/// Keeps every live run in the cache and only the most recently projected ended ones.
fn remember(store: &Store, run: &str, live: bool) -> Result<()> {
    let key = key(store, run);
    let mut cache = cache()?;
    cache.ended.retain(|held| *held != key);
    if live {
        return Ok(());
    }
    cache.ended.push_back(key);
    while cache.ended.len() > ENDED_HELD {
        let unused = cache
            .ended
            .iter()
            .position(|key| Arc::strong_count(&cache.slots[key]) == 1);
        let Some(oldest) = unused.and_then(|i| cache.ended.remove(i)) else {
            break;
        };
        cache.slots.remove(&oldest);
    }
    Ok(())
}

/// Drops a deleted run's slot once nobody is using it.
fn forget(store: &Store, run: &str) -> Result<()> {
    let key = key(store, run);
    let mut cache = cache()?;
    cache.ended.retain(|held| *held != key);
    if let Some(slot) = cache.slots.get(&key) {
        if Arc::strong_count(slot) == 1 {
            cache.slots.remove(&key);
        } else {
            cache.ended.push_front(key);
        }
    }
    Ok(())
}

type Read = HashMap<Key, (Option<FileStamp>, Arc<Snapshot>)>;

/// A run's checkpoint, read at most once while it is unchanged: the one a live run's projection
/// holds, else its file, kept for the few ended runs that others are compared with.
pub(crate) fn checkpoint(store: &Store, run: &str) -> Result<Option<Arc<Snapshot>>> {
    static READ: OnceLock<Mutex<Read>> = OnceLock::new();
    let read = || {
        READ.get_or_init(Mutex::default)
            .lock()
            .map_err(|_| anyhow!("The run checkpoint cache is poisoned"))
    };
    let key = key(store, run);
    let slot = cache()?.slots.get(&key).cloned();
    let held = slot.map(|slot| slot.held()).transpose()?.flatten();
    if let Some(snapshot) = held.and_then(|held| held.fold.snapshot.clone()) {
        return Ok(Some(snapshot));
    }
    let [path, _] = signal_paths(store.data_dir(), run);
    let stamp = stamp_of(&path);
    if stamp.is_none() {
        return Ok(None);
    }
    if let Some((at, snapshot)) = read()?.get(&key) {
        if *at == stamp {
            return Ok(Some(snapshot.clone()));
        }
    }
    let snapshot = super::adapters::local::signals::validate_run(run)
        .and_then(|_| super::adapters::local::signals::load(&path))
        .with_context(|| format!("read run {run}'s signals from {}", path.display()))?;
    let Some(snapshot) = snapshot.map(Arc::new) else {
        return Ok(None);
    };
    let mut read = read()?;
    if read.len() >= ENDED_HELD && !read.contains_key(&key) {
        if let Some(oldest) = read.keys().next().cloned() {
            read.remove(&oldest);
        }
    }
    read.insert(key, (stamp, snapshot.clone()));
    Ok(Some(snapshot))
}

/// The checkpoints of the runs `life` is compared with and timed from, parent and earlier; one that
/// cannot be read is no comparison and no timing, and its own run says why.
fn related_checkpoints(store: &Store, life: &Lifecycle) -> [Option<Arc<Snapshot>>; 2] {
    [&life.parent, &life.earlier].map(|run| {
        let run = run.as_ref()?;
        checkpoint(store, &run.id).unwrap_or_else(|error| {
            log(format_args!(
                "run {} beside {}: {error:#}",
                life.run.id, run.id
            ));
            None
        })
    })
}

type Sink = Box<dyn Fn(String, Arc<Value>) + Send + Sync>;
static SINK: OnceLock<Sink> = OnceLock::new();

/// Where `run.monitor` events go once published: the engine's bus, in `orx up`.
pub(crate) fn install_events(sink: impl Fn(String, Arc<Value>) + Send + Sync + 'static) {
    let _ = SINK.set(Box::new(sink));
}

/// The run's monitor as last published. A live run this process has not projected is projected
/// now, and so is an ended one whose summary says less than its lifecycle, or whose last projection
/// failed; any other ended run is listed from the summary it last published, and its checkpoint is
/// read only when it is opened. `None` for an ended run that never published a monitor.
pub(crate) fn current(store: &Store, run: &StoredRun) -> Result<Option<Arc<Projection>>> {
    let now = crate::store::now_ms();
    let ended = Phase::parse(&run.status).filter(|phase| phase.is_terminal());
    let settled = |published: &Published| {
        if ended.is_none() {
            return true;
        }
        if published.phase != ended {
            return false;
        }
        let summary: typed::Summary = read(&published.summary);
        // Projection reports any errors reading the state behind a flag or revision.
        match summary.tone.as_deref() {
            Some("revising") => store.run_revising(run).is_ok_and(|revising| revising),
            Some("flag") => super::flags::read(store, run).is_ok_and(|flags| {
                let saved: typed::Flag = read(&summary.flag);
                super::flags::open(&flags).is_some_and(|flag| {
                    let flag: typed::Flag = read(flag);
                    flag.id == saved.id
                        && flag.state == saved.state
                        && flag.handback == saved.handback
                })
            }),
            said => said == Some(tone(ended)),
        }
    };
    let slot = cache()?.slots.get(&key(store, &run.id)).cloned();
    if let Some(held) = slot.map(|slot| slot.held()).transpose()?.flatten() {
        let reusable = if held.failed.is_some() {
            now - held.evaluated_at < interval(1)
                && (ended.is_none()
                    || read::<typed::Summary>(held.projection.summary())
                        .tone
                        .as_deref()
                        == Some(tone(ended)))
        } else {
            settled(&held.projection.published)
        };
        if reusable {
            return Ok(Some(held.projection.clone()));
        }
        return reprojected(store, run, now).map(Some);
    }
    if ended.is_none() {
        return reprojected(store, run, now).map(Some);
    }
    let published = store
        .run_monitor_state(&run.id)?
        .and_then(|state| Published::read(&state))
        .filter(|published| published.summary.is_object());
    let Some(published) = published else {
        return Ok(None);
    };
    if !settled(&published) {
        return reprojected(store, run, now).map(Some);
    }
    Ok(Some(Arc::new(Projection {
        summary: published.summary.clone(),
        body: Value::Null,
        snapshot: None,
        published,
        slices: 0,
    })))
}

/// [`advance`], or what it showed when it failed: a projection that says so.
fn reprojected(store: &Store, run: &StoredRun, now: i64) -> Result<Arc<Projection>> {
    advance(store, run, now).or_else(|error| match slot(store, &run.id)?.held()? {
        Some(held) if held.failed.is_some() => Ok(held.projection.clone()),
        _ => Err(error),
    })
}

/// Keeps every live run's monitor current: projected each second, and at once when its lifecycle
/// changes. A run stays watched after it ends through final collection and pending flag reviews.
pub(crate) async fn keep_current(
    engine: Arc<super::Engine>,
    mut stop: tokio::sync::watch::Receiver<()>,
) {
    use super::bus::RunEvent;
    use tokio::sync::broadcast::error::RecvError;
    let sink = engine.clone();
    install_events(move |run_id, event| sink.bus.publish(RunEvent::Monitor { run_id, event }));
    let mut events = engine.bus.subscribe();
    let mut tick = tokio::time::interval(crate::config::paced(Duration::from_secs(1)));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut watched = BTreeSet::new();
    let mut store = None;
    loop {
        let changed = tokio::select! {
            _ = stop.changed() => return,
            _ = tick.tick() => None,
            event = events.recv() => match event {
                Ok(RunEvent::Changed { run_id, .. } | RunEvent::LogCollection { run_id } | RunEvent::FlagReview { run_id }) => Some(run_id),
                Err(RecvError::Closed) => return,
                _ => continue,
            },
        };
        // A pass that fails keeps watching what it held.
        let held = watched.clone();
        let engine = engine.clone();
        let pass = tokio::task::spawn_blocking(move || {
            let store = match store {
                Some(store) => store,
                None => Store::open()?,
            };
            let next = watch(&store, changed, held, Some(&engine));
            Ok::<_, crate::error::Error>((store, next))
        })
        .await;
        match pass {
            Ok(Ok((held, next))) => {
                store = Some(held);
                match next {
                    Ok(next) => watched = next,
                    Err(error) => eprintln!("orx up: run monitors: {error:#}"),
                }
            }
            Ok(Err(error)) => {
                store = None;
                eprintln!("orx up: opening the run monitors' store: {error:#}");
            }
            Err(error) => {
                store = None;
                eprintln!("orx up: run monitors: {error}");
            }
        }
    }
}

/// One pass of [`keep_current`]: projects the run that `changed`, or else every run `held`, live or
/// awaiting collection, checks each live run's rules, and returns the runs to watch next. A run
/// whose projection failed stays. Without an `engine`, a rule's stop is recorded in the store
/// alone.
fn watch(
    store: &Store,
    changed: Option<String>,
    held: BTreeSet<String>,
    engine: Option<&super::Engine>,
) -> Result<BTreeSet<String>> {
    let ids = match changed {
        Some(id) => std::iter::once(id).collect(),
        None => {
            let mut ids = held.clone();
            ids.extend(store.list_active_runs()?.into_iter().map(|run| run.id));
            ids.extend(store.pending_signal_collections(false, 1024)?);
            ids.extend(store.pending_flag_review_runs()?);
            ids
        }
    };
    let mut next = held;
    for id in ids {
        let Some(run) = store.get_run(&id)? else {
            next.remove(&id);
            forget(store, &id)?;
            continue;
        };
        // A failure is logged where it happens, once.
        let now = crate::store::now_ms();
        let advanced = advance(store, &run, now);
        if let Ok(projection) = &advanced {
            let checked = check_rules(store, engine, &run, projection, crate::store::now_ms());
            let mut failing = rule_errors().lock().unwrap_or_else(PoisonError::into_inner);
            match checked {
                Ok(()) => {
                    failing.remove(&run.id);
                }
                Err(error) => {
                    let cause = format!("{error:#}");
                    if failing.get(&run.id) != Some(&cause) {
                        log(format_args!("run {} rules: {cause}", run.id));
                        failing.insert(run.id.clone(), cause);
                    }
                }
            }
        }
        let failed = advanced.is_err();
        let ended = Phase::parse(&run.status).is_some_and(Phase::is_terminal);
        // A finished run can still change when the agent's turn ends.
        let agent_work = advanced.as_ref().is_ok_and(|projection| {
            let summary: typed::Summary = read(&projection.summary);
            summary.tone.as_deref() == Some("revising")
                || matches!(
                    read::<typed::Flag>(&summary.flag).state.as_str(),
                    Some("raised" | "asking" | "waking" | "agent_looking")
                )
        });
        if ended && !failed && !agent_work && store.signal_collection_retry_at(&id)?.is_none() {
            next.remove(&id);
        } else {
            next.insert(id);
        }
    }
    Ok(next)
}

/// Why each run's rules last failed to be checked, so a lasting failure is logged once.
fn rule_errors() -> &'static Mutex<HashMap<String, String>> {
    static ERRORS: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    ERRORS.get_or_init(Mutex::default)
}

/// Checks a live run's rules against what it reported since they last looked, and acts on any
/// that tripped: an `ask` wakes the run's chats, a `stop` cancels the run through the engine and
/// keeps who stopped it. Nothing is checked on data that is not live, or while a stop is pending.
fn check_rules(
    store: &Store,
    engine: Option<&super::Engine>,
    run: &StoredRun,
    projection: &Arc<Projection>,
    now: i64,
) -> Result<()> {
    use super::rules::{Does, Facts};
    let body = &projection.body;
    let parts = typed::Body::of(body);
    let Some(snapshot) = projection.snapshot.as_deref() else {
        return Ok(());
    };
    if Phase::parse(&run.status) != Some(Phase::Running)
        || run.cancel_requested
        || read::<typed::Availability>(parts.availability)
            .state
            .as_deref()
            != Some("live")
    {
        return Ok(());
    }
    let rules = super::rules::frozen(&run.id, store.run_monitor_config(&run.id)?.as_deref())?;
    if rules.is_empty() {
        return Ok(());
    }
    let Some(held) = slot(store, &run.id)?
        .held()?
        .filter(|held| Arc::ptr_eq(&held.projection, projection))
    else {
        return Ok(());
    };
    let status = &held.fold.status;
    let Some(sample_at) = status.sample.at else {
        return Ok(());
    };
    let folded = status.sample.checkpoint.as_deref().unwrap_or_default();
    if status.state.as_deref() != Some("cached")
        || folded.first().and_then(Value::as_str) != Some(snapshot.generation.as_str())
        || folded.get(1).and_then(Value::as_u64) != Some(snapshot.rev)
        || snapshot
            .coverage
            .reasons
            .iter()
            .any(|reason| reason != "truncated")
    {
        return Ok(());
    }
    let paths = signal_paths(store.data_dir(), &run.id);
    let checked_at = crate::store::now_ms();
    let current = || {
        let at = now.saturating_add(crate::store::now_ms().saturating_sub(checked_at));
        (0..=STALE_AFTER_MS).contains(&at.saturating_sub(sample_at))
            && paths
                .iter()
                .zip(held.stamps)
                .all(|(path, stamp)| stamp_of(path) == stamp)
    };
    if !current() {
        return Ok(());
    }
    let Some(state) = store
        .engine_run_state(&run.id)?
        .filter(|state| state.contact == Contact::Live && state.cancel_accepted_at.is_none())
    else {
        return Ok(());
    };
    let parent = match read::<typed::Parent>(parts.parent).run_id {
        Some(parent) => checkpoint(store, &parent)?,
        None => None,
    };
    let facts = Facts {
        snapshot,
        parent: parent.as_deref(),
        body,
        slices: projection.slices,
        started_at: state.started_at.unwrap_or(run.created_at),
        now: sample_at,
    };
    let counts = store
        .run_monitor_state(&run.id)?
        .and_then(|state| state.get("ruleState").cloned());
    let Some(checked) = super::rules::check(&rules, counts.as_ref(), &facts) else {
        return Ok(());
    };
    let stop = checked
        .trips
        .iter()
        .find(|trip| trip.rule.does == Does::Stop);
    let mut flags = Vec::new();
    if stop.is_none() {
        for trip in &checked.trips {
            let whole = read::<typed::Summary>(&projection.summary).whole;
            let flag = super::rules::flag(trip, whole, now);
            flags.push(super::flags::new_flag(store, run, flag, false)?);
        }
    }
    let stop = stop.map(|trip| {
        let stopped = super::rules::stopped(trip);
        let context = crate::store::StopContext {
            reason: Some(trip.evidence.clone()),
            rule: Some(trip.rule.json()),
            ..crate::store::StopContext::by(crate::store::StopBy::Rule)
        };
        (stopped, context)
    });
    let woken: Vec<String> = flags
        .iter()
        .flat_map(|flag| flag.wakes.iter().map(|(chat, _)| chat.clone()))
        .collect();
    let record = |store: &Store| {
        store.record_rules(
            run,
            &checked.counts,
            &flags,
            stop.as_ref()
                .map(|(reason, context)| (reason.as_str(), context)),
            |settings| {
                let patterns = super::view::stored_patterns(&run.experiment_id, settings)?;
                Ok(patterns.hash() == snapshot.config_hash && current())
            },
        )
    };
    match engine {
        Some(engine) if stop.is_some() => {
            engine.accept_stop(&run.id, record)?;
        }
        _ => {
            record(store)?;
        }
    }
    crate::commands::up::api_v2::notices_queued(woken);
    Ok(())
}

/// Re-projects the run when anything it reads changed, at most once a second, and publishes a
/// new `rev` with its event when the result differs. Time alone re-evaluates a live run every
/// ten seconds, so a stall, the limit and the cost advance without new reports.
pub(crate) fn advance(store: &Store, run: &StoredRun, now: i64) -> Result<Arc<Projection>> {
    publish(store, run, now, SINK.get()).map(|(projection, _)| projection)
}

/// [`advance`], sending to `sink`: the projection, and its event when it published a new `rev`.
fn publish(
    store: &Store,
    run: &StoredRun,
    now: i64,
    sink: Option<&Sink>,
) -> Result<(Arc<Projection>, Option<Value>)> {
    let slot = slot(store, &run.id)?;
    // Another projection of this run is under way: what it last showed stands until it lands.
    let _turn = match slot.turn.try_lock() {
        Ok(turn) => turn,
        Err(std::sync::TryLockError::WouldBlock) => match slot.held()? {
            Some(held) => return Ok((held.projection.clone(), None)),
            None => slot.turn.lock().unwrap_or_else(PoisonError::into_inner),
        },
        Err(std::sync::TryLockError::Poisoned(turn)) => turn.into_inner(),
    };
    let held = slot.held()?;
    let projected = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        project(store, run, now, sink, &slot)
    }));
    let was = held.as_ref().and_then(|held| held.failed.clone());
    let cause = match projected {
        Ok(Ok(Some(projected))) => {
            if was.is_some() {
                log(format_args!("run {} monitor recovered", run.id));
            }
            return Ok(projected);
        }
        Ok(Ok(None)) => return Err(anyhow!(MONITOR_UNREAD)),
        Ok(Err(error)) => format!("{error:#}"),
        Err(panic) => panic
            .downcast_ref::<&str>()
            .map(|why| (*why).to_owned())
            .or_else(|| panic.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "a panic".into()),
    };
    if was.as_ref() != Some(&cause) {
        log(format_args!(
            "run {} ({}) monitor failed: {cause}",
            run.id, run.status
        ));
    } // Until a projection succeeds, every reader is told it failed, never shown the last one as if
      // it were live.
    let published = match held.as_ref() {
        Some(held) => Some(held.projection.published.clone()),
        None => store
            .run_monitor_state(&run.id)
            .ok()
            .flatten()
            .and_then(|state| Published::read(&state)),
    };
    let mut summary = published
        .as_ref()
        .map(|p| p.summary.clone())
        .filter(Value::is_object)
        .unwrap_or_else(|| {
            json!({
                "whole": null, "stage": null, "headline": null, "sentence": null,
                "stageOrder": {"index": null, "count": null, "first": null},
                "bindings": {}, "signals": {}, "limitEndsAt": null, "flag": null,
                "etaFloor": false, "setup": null, "logError": null,
                "generation": "", "asOf": run.updated_at, "rev": 0,
            })
        });
    summary["tone"] = json!(tone(Phase::parse(&run.status)));
    summary["estimate"] = Value::Null;
    summary["unavailable"] = json!(MONITOR_FAILED);
    let mut body = held
        .as_ref()
        .map_or(Value::Null, |held| held.projection.body.clone());
    if body.is_object() {
        body["availability"]["state"] = json!("unavailable");
        body["availability"]["reason"] = json!(MONITOR_FAILED);
    }
    let published = published.unwrap_or_else(|| Published {
        generation: String::new(),
        phase: None,
        fold_rev: 0,
        rev: 0,
        series_rev: 0,
        hash: String::new(),
        summary: Value::Null,
    });
    let failed = Projection {
        summary,
        body,
        snapshot: held
            .as_ref()
            .and_then(|held| held.projection.snapshot.clone()),
        published: published.clone(),
        slices: 0,
    };
    let entry = match held.as_deref() {
        Some(held) => Entry {
            projection: Arc::new(failed),
            evaluated_at: now,
            failed: Some(cause),
            ..held.clone()
        },
        None => Entry {
            projection: Arc::new(failed),
            stamps: [None, None],
            fold: Fold {
                snapshot: None,
                error: None,
                status: Status::default(),
            },
            live: false,
            life_key: String::new(),
            evaluated_at: now,
            lengths: Lengths::default(),
            fold_series_rev: 0,
            failed: Some(cause),
        },
    };
    *slot.held.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(entry));
    if let Some(sink) = sink.filter(|_| was.is_none()) {
        let reread = json!({
            "runId": run.id,
            "rev": published.rev,
            "generation": published.generation,
            "reset": true,
        });
        sink(run.id.clone(), Arc::new(reread));
    }
    Err(anyhow!(MONITOR_FAILED))
}

/// One projection under the run's turn, or `None` if another publisher advanced its revision.
fn project(
    store: &Store,
    run: &StoredRun,
    now: i64,
    sink: Option<&Sink>,
    slot: &Slot,
) -> Result<Option<(Arc<Projection>, Option<Value>)>> {
    let poisoned = || anyhow!("Run {}'s monitor is poisoned", run.id);
    let held = slot.held()?;
    let life = Lifecycle::read(store, run)?;
    let life_key = life.key();
    let [checkpoint, status] = signal_paths(store.data_dir(), &run.id);
    let stamps = [stamp_of(&checkpoint), stamp_of(&status)];
    // What a failed projection showed is never kept as if nothing changed.
    let same_life = held.as_ref().filter(|held| {
        held.failed.is_none()
            && held.life_key == life_key
            && life.final_log_warning_due(held.evaluated_at) == life.final_log_warning_due(now)
    });
    let media = same_life.map(|held| {
        let view = typed::Body::of(&held.projection.body).view;
        super::media::project(store, run, &life.kind, view)
    });
    let same_media =
        same_life.filter(|held| media.as_ref() == typed::Body::of(&held.projection.body).media);
    if let Some(held) = same_media {
        let recent = now - held.evaluated_at < interval(1);
        let idle = !life.live() || now - held.evaluated_at < interval(10);
        // New points wait for the next second; losing or recovering a checkpoint does not.
        let throttle = life.live()
            && stamps[0].is_some()
            && held.fold.status.state.as_deref() != Some("unavailable");
        if (recent || idle) && held.stamps == stamps || recent && throttle {
            return Ok(Some((held.projection.clone(), None)));
        }
    }
    // The status file was rewritten with nothing the projection reads changed: checked without
    // reading the checkpoint, which an ended run no longer holds.
    let rewritten = same_media.filter(|held| {
        // Only a checkpoint gives a projection its generation; without one there is none to read.
        !held.projection.published.generation.is_empty()
            && held.stamps[0] == stamps[0]
            && (!life.live() || now - held.evaluated_at < interval(10))
            && held.fold.status
                == fold_status(store.data_dir(), &run.id, true, held.fold.error.clone())
    });
    if let Some(held) = rewritten {
        *slot.held.lock().map_err(|_| poisoned())? = Some(Arc::new(Entry {
            stamps,
            ..Entry::clone(held)
        }));
        return Ok(Some((held.projection.clone(), None)));
    }
    let fold = fold_at(store.data_dir(), &run.id, stamps[0], held.as_deref());
    let [parent, earlier] = related_checkpoints(store, &life);
    let mut evaluated = evaluate(&fold, &life, parent.as_deref(), earlier.as_deref(), now);
    let media = media.unwrap_or_else(|| {
        let view = typed::Body::of(&evaluated.body).view;
        super::media::project(store, run, &life.kind, view)
    });
    evaluated.body["media"] = media;
    let snapshot = fold.snapshot.as_deref();
    let hash = hash(&evaluated, snapshot);
    let previous = match held.as_ref() {
        Some(held) => Some(held.projection.published.clone()),
        None => store
            .run_monitor_state(&run.id)?
            .and_then(|state| Published::read(&state)),
    };
    let generation = snapshot.map_or("", |s| s.generation.as_str()).to_owned();
    let fold_rev = snapshot.map_or(0, |s| s.rev);
    let lengths = Lengths::of(snapshot);
    let fold_series_rev = snapshot.map_or(0, |s| s.series_rev);

    let slices = evaluated.slices;
    let mut summary = evaluated.summary;
    let mut body = evaluated.body;
    // A recovery is published, so readers told of the failure hear it ended.
    let unchanged = previous.as_ref().filter(|p| {
        p.phase == life.phase
            && p.hash == hash
            && held.as_ref().is_none_or(|held| held.failed.is_none())
    });
    let (published, event) = match unchanged {
        Some(previous) => (previous.clone(), None),
        None => {
            let base = previous.clone().unwrap_or(Published {
                generation: String::new(),
                phase: None,
                fold_rev: 0,
                rev: 0,
                series_rev: 0,
                hash: String::new(),
                summary: Value::Null,
            });
            let parts = typed::Body::of(&body);
            // Points and rows extend what this process published only on the same basis.
            let basis = held.as_ref().and_then(|held| {
                let was = typed::Body::of(&held.projection.body);
                let same = held.projection.published.generation == generation
                    && held.fold_series_rev == fold_series_rev
                    && was.view == parts.view
                    && was.parent == parts.parent;
                let slid = held
                    .lengths
                    .slid(&lengths, held.fold.snapshot.as_deref(), snapshot);
                slid.filter(|_| same).map(|slid| (held, slid))
            });
            let append = basis
                .as_ref()
                .map(|(held, _)| series_json(snapshot, Some(&held.lengths.series)));
            let append_rows = basis.as_ref().map(|(held, slid)| {
                let kept = held
                    .lengths
                    .rows
                    .iter()
                    .map(|(name, len)| (name.clone(), len - slid.get(name).unwrap_or(&0)))
                    .collect();
                rows_after(&body, snapshot, &kept)
            });
            let drop_rows: serde_json::Map<String, Value> = basis
                .iter()
                .flat_map(|(_, slid)| slid)
                .filter(|(name, _)| parts.rows.get(name.as_str()).is_some())
                .map(|(name, left)| (name.clone(), json!(left)))
                .collect();
            let added = |value: &Option<Value>| {
                value
                    .as_ref()
                    .is_some_and(|v| v.as_object().is_some_and(|v| !v.is_empty()))
            };
            let grew = added(&append) || added(&append_rows) || !drop_rows.is_empty();
            let series_rev = if basis.is_some() && !grew {
                base.series_rev
            } else {
                base.series_rev + 1
            };
            let rev = base.rev + 1;
            summary["rev"] = json!(rev);
            let published = Published {
                generation: generation.clone(),
                phase: life.phase,
                fold_rev,
                rev,
                series_rev,
                hash: hash.clone(),
                summary: summary.clone(),
            };
            if !store.set_run_monitor_published(&run.id, &published.json())? {
                *slot.held.lock().map_err(|_| poisoned())? = None;
                log(format_args!(
                    "run {} monitor revision {} changed before publication",
                    run.id, base.rev
                ));
                return Ok(None);
            }
            let fields = body.as_object().expect("monitor body is an object");
            let mut event = Value::Object(
                fields
                    .iter()
                    .filter(|(name, _)| !matches!(name.as_str(), "view" | "parent" | "rows"))
                    .map(|(name, value)| (name.clone(), value.clone()))
                    .collect(),
            );
            event["rev"] = json!(rev);
            event["seriesRev"] = json!(series_rev);
            event["appendFrom"] = json!(base.series_rev);
            event["append"] = append.unwrap_or_else(|| json!({}));
            event["appendRows"] = append_rows.unwrap_or_else(|| json!({}));
            event["dropRows"] = json!(drop_rows);
            if basis.is_none() {
                event["reset"] = json!(true);
            }
            (published, Some(event))
        }
    };

    summary["rev"] = json!(published.rev);
    body["rev"] = json!(published.rev);
    body["seriesRev"] = json!(published.series_rev);
    let live = life.live();
    let projection = Arc::new(Projection {
        summary,
        body,
        // An ended run's series are read again when asked for, never held for every past run.
        snapshot: fold.snapshot.clone().filter(|_| live),
        published,
        slices,
    });
    *slot.held.lock().map_err(|_| poisoned())? = Some(Arc::new(Entry {
        projection: projection.clone(),
        stamps,
        fold: Fold {
            snapshot: fold.snapshot.filter(|_| live),
            ..fold
        },
        live,
        life_key,
        evaluated_at: now,
        lengths,
        fold_series_rev,
        failed: None,
    }));
    remember(store, &run.id, live)?;
    // Sent before the turn ends, so each run's events leave in the order of their revs.
    if let (Some(event), Some(sink)) = (event.as_ref(), sink) {
        sink(run.id.clone(), Arc::new(event.clone()));
    }
    Ok(Some((projection, event)))
}

/// The run's whole monitor at its current `rev`, with series read again for an ended run.
pub(crate) fn monitor(store: &Store, run: &StoredRun) -> Result<(Arc<Projection>, Value)> {
    for _ in 0..3 {
        let projection = advance(store, run, crate::store::now_ms()).context(MONITOR_UNREAD)?;
        if projection.snapshot.is_some() || projection.published.generation.is_empty() {
            let monitor = projection.monitor();
            return Ok((projection, monitor));
        }
        let path = &signal_paths(store.data_dir(), &run.id)[0];
        let snapshot = super::adapters::local::signals::load(path)
            .with_context(|| format!("read run {}'s series from {}", run.id, path.display()))
            .context(SIGNALS_UNREADABLE)?;
        if let Some(snapshot) = snapshot.filter(|s| {
            s.generation == projection.published.generation
                && s.rev == projection.published.fold_rev
        }) {
            let mut monitor = projection.body.clone();
            monitor["series"] = series_json(Some(&snapshot), None);
            return Ok((projection, monitor));
        }
    }
    Err(anyhow!(SERIES_MOVING))
}

/// What a `--json` status or a stopped server reads: the same projection, published by nothing.
pub(crate) fn offline(store: &Store, run: &StoredRun, now: i64) -> Result<Value> {
    let life = Lifecycle::read(store, run)?;
    let [checkpoint, _] = signal_paths(store.data_dir(), &run.id);
    let fold = fold_at(store.data_dir(), &run.id, stamp_of(&checkpoint), None);
    let [parent, earlier] = related_checkpoints(store, &life);
    let evaluated = evaluate(&fold, &life, parent.as_deref(), earlier.as_deref(), now);
    let published = store
        .run_monitor_state(&run.id)?
        .and_then(|state| Published::read(&state));
    let mut monitor = evaluated.body;
    let media = super::media::project(store, run, &life.kind, typed::Body::of(&monitor).view);
    monitor["media"] = media;
    monitor["rev"] = json!(published.as_ref().map_or(0, |p| p.rev));
    monitor["seriesRev"] = json!(published.as_ref().map_or(0, |p| p.series_rev));
    monitor["series"] = series_json(fold.snapshot.as_deref(), None);
    Ok(monitor)
}

/// Shares `MAX_BODY` fairly among the series, keeping the newest points.
pub(crate) fn bounded(mut monitor: Value) -> Value {
    let size = monitor.to_string().len();
    if size <= MAX_BODY {
        return monitor;
    }
    let Some(Value::Object(mut series)) = monitor.get_mut("series").map(Value::take) else {
        return monitor;
    };
    let fixed = monitor.to_string().len();
    let points: usize = series
        .values()
        .map(|p| p.as_array().map_or(0, Vec::len))
        .sum();
    let per_point = (size - fixed).max(1) / points.max(1) + 1;
    let share = (MAX_BODY.saturating_sub(fixed) / per_point / series.len().max(1)).max(1);
    for points in series.values_mut().filter_map(Value::as_array_mut) {
        points.drain(..points.len().saturating_sub(share));
    }
    monitor["series"] = Value::Object(series);
    monitor
}

/// Up to `limit` points of one series after `after`, from the run's current checkpoint.
pub(crate) fn series_page(
    monitor: &Value,
    name: &str,
    after: Option<f64>,
    limit: usize,
) -> Option<Value> {
    let monitor = typed::Body::of(monitor);
    let points = monitor.series.get(name)?.as_array()?;
    let start = after.map_or(0, |after| {
        points.partition_point(|p| p[0].as_f64().is_some_and(|x| x <= after))
    });
    let page: Vec<&Value> = points[start..].iter().take(limit.min(2048)).collect();
    Some(json!({
        "runId": monitor.run_id,
        "rev": monitor.rev,
        "generation": monitor.generation,
        "seriesRev": monitor.series_rev,
        "name": name,
        "points": page,
    }))
}

// --- `orx exp status` ------------------------------------------------------

struct StatusFacts<'a> {
    /// The view's signals, whose declared sign and unit the values are printed with.
    signals: &'a Value,
    whole: Option<f64>,
    estimate: Option<&'a Value>,
    estimate_reasons: &'a [String],
    cost: Option<&'a Value>,
    stall_ms: Option<i64>,
    degraded: bool,
    at: i64,
    versus: &'a serde_json::Map<String, Value>,
    /// Why the experiment's saved view could not be read.
    view_problem: Option<&'a str>,
    /// Where the plan counts work the run reports only as rows.
    disagrees: Option<&'a Value>,
    setup: Option<&'a Value>,
    /// A plan's stages as the monitor lists them, and the one the run is in.
    stages: Option<(&'a [Value], Option<usize>)>,
    stage: &'a Value,
    stage_position: Option<(usize, usize)>,
    /// How much slower than the run that timed it the stage is going, when it is.
    pace: Option<&'a Value>,
    /// What the run's sentence reads now.
    bindings: &'a Value,
}

fn status_text(life: &Lifecycle, fold: &Fold, watch: &Value, facts: &StatusFacts) -> String {
    let snapshot = fold.snapshot.as_deref();
    let mut lines = Vec::new();
    let mut first = format!("{}  {}", life.slug, life.state);
    if let Some(whole) = facts.whole.filter(|_| life.started()) {
        first.push_str(&format!("  {:.0}%", (whole * 100.0).clamp(0.0, 100.0)));
    }
    let stage: typed::Stage = read(facts.stage);
    if let Some(name) = stage.name.as_deref() {
        let unit = stage.unit.as_deref().unwrap_or_default();
        let count = stage.done.map(|done| count_words(done, stage.of, unit));
        let stage = match facts.stage_position {
            Some((position, total)) if !name.is_empty() => {
                format!("{name} ({position}/{total})")
            }
            _ if count.is_some() && counted(name) != counted(unit) => name.to_owned(),
            _ if count.is_none() && life.live() && facts.setup.is_none() => name.to_owned(),
            _ => String::new(),
        };
        match (stage.is_empty(), count) {
            (false, Some(count)) => first.push_str(&format!("  {stage} · {count}")),
            (false, None) => first.push_str(&format!("  {stage}")),
            (true, Some(count)) => first.push_str(&format!("  {count}")),
            (true, None) => {}
        }
    }
    first.push_str(&format!("  [run {}]", life.run.id));
    lines.push(first);
    if let Some(stop) = stop_text(life) {
        lines.push(format!("stop     {stop}"));
    }
    if life.revising {
        lines.push("revising The agent is repairing this experiment and will run it again.".into());
    }
    lines.extend(super::watch::status_lines(
        watch,
        facts.bindings,
        facts.signals,
    ));
    if let Some(flag) = super::flags::open(&life.flags).or(life.flags.last()) {
        lines.push(super::flags::status_line(flag));
    }
    if let Some(eta) = eta_text(life, snapshot, facts) {
        lines.push(format!("eta      {eta}"));
    }
    if let Some((stages, current)) = facts.stages {
        lines.push(format!("stages   {}", stages_text(life, stages, current)));
    }
    match &life.rules {
        Ok(rules) if rules.is_empty() => {}
        Ok(rules) => lines.push(format!(
            "rules    {}",
            rules
                .iter()
                .map(|rule| {
                    let does = match rule.does {
                        super::rules::Does::Stop => "stops the run",
                        super::rules::Does::Ask => "wakes the agent",
                    };
                    match rule.when {
                        super::rules::When::CostAbove { usd } => {
                            format!("{} {does} past ${usd:.2}", rule.name)
                        }
                        _ => format!("{} {does}", rule.name),
                    }
                })
                .collect::<Vec<_>>()
                .join(" \u{b7} ")
        )),
        Err(error) => lines.push(format!("rules    {error}")),
    }
    if let Some(snapshot) = snapshot.filter(|s| !s.latest.is_empty()) {
        let values = snapshot
            .signal_order
            .iter()
            .filter_map(|name| {
                let spec: typed::Spec = facts.signals.get(name).map(read).unwrap_or_default();
                let value = snapshot.latest.get(name)?;
                let label = spec.label.as_deref().unwrap_or(name);
                let mut text = format!("{label} {}", value_as(value, &spec));
                if let Some(unit) = spec.unit.as_deref().filter(|unit| *unit != "%") {
                    text.push_str(&format!(" {unit}"));
                }
                if let Some(vs) = facts.versus.get(name) {
                    let vs: typed::Compared = read(vs);
                    let unsigned = typed::Spec::default();
                    let parent = match vs.step {
                        Some(step) => format!("parent at step {}", number(step)),
                        None => "parent's final value".to_owned(),
                    };
                    text.push_str(&if vs.flat == Some(true) {
                        format!(" (level with {parent})")
                    } else {
                        let mag = vs.mag.unwrap_or_default();
                        let mag = match spec.digits.as_ref().and_then(Number::as_u64) {
                            Some(digits) => fixed_as(mag, digits as usize, &unsigned),
                            None => measure_as(mag, &unsigned),
                        };
                        let word = if vs.good == Some(true) {
                            "better"
                        } else {
                            "worse"
                        };
                        format!(" ({mag} {word} than {parent})")
                    });
                }
                Some(text)
            })
            .collect::<Vec<_>>()
            .join(" · ");
        lines.push(format!("signals  {values}"));
    }
    if let Some(problem) = facts.view_problem {
        lines.push(format!("view     {problem}"));
    }
    if let Some(disagrees) = facts.disagrees {
        lines.push(format!("plan     {}", disagreement(disagrees)));
    }
    let reading = life.retry_at.is_some() || life.live();
    let status = Status {
        retry_at: life.retry_at.map(|at| at.max(facts.at)),
        ..fold.status.clone()
    };
    if life.started() {
        for note in signal_notes(&life.run.id, reading, &status, snapshot) {
            lines.push(format!("signals  {note}"));
        }
    }
    if let Some(count) = snapshot
        .map(|s| s.diagnostics.counts.values().sum::<u64>())
        .filter(|count| *count > 0)
    {
        lines.push(format!(
            "signals  {count} log diagnostics; inspect `orx logs {}`.",
            life.run.id
        ));
    }
    lines.join("\n")
}

/// Who stopped the run and why, in the lead the page gives it, once a stop was accepted.
fn stop_text(life: &Lifecycle) -> Option<String> {
    use crate::store::StopBy;
    let stop = match &life.stop {
        Ok(stop) => stop.as_ref()?,
        Err(error) => return Some(error.clone()),
    };
    let ended = life.phase == Some(Phase::Cancelled);
    let because = |words: &str| match &stop.reason {
        Some(reason) if reason.ends_with(['.', '!', '?']) => format!("{words}: {reason}"),
        Some(reason) => format!("{words}: {reason}."),
        None => format!("{words}."),
    };
    Some(match (stop.by, ended) {
        (StopBy::User, true) => because("Stopped by the user"),
        (StopBy::User, false) => because("The user asked to stop it"),
        (StopBy::Agent, true) => because("Auto-stopped by the agent"),
        (StopBy::Agent, false) => because("The agent asked to stop it"),
        (StopBy::Rule, _) => {
            let rule = stop.rule.as_ref().map(read::<typed::StopRule>);
            let name = rule.as_ref().and_then(|rule| rule.name.as_deref());
            let lead = if ended {
                "Auto-stopped by rule"
            } else {
                "Stopping by rule"
            };
            format!(
                "{} No model was involved.",
                because(&format!("{lead} {}", name.unwrap_or("?")))
            )
        }
    })
}

/// Where the plan and the run disagree, and how to make them agree, as `orx` says it.
pub(crate) fn disagreement(disagrees: &Value) -> String {
    let disagrees: typed::Disagrees = read(disagrees);
    let unit = disagrees.unit.as_deref().unwrap_or("steps");
    format!(
        "the plan counts {} {unit} in {}, but the run reported {} rows in {} and no step, so its bar cannot move: report each finished one as a step (`\"step\": n`, or `p.step(n)` after `p.row(…)`), or declare the stage the run has",
        disagrees.of,
        disagrees.stage.as_deref().unwrap_or_default(),
        disagrees.rows,
        disagrees.table.as_deref().unwrap_or_default(),
    )
}

/// A plan's stages on one line: `✓ download 2m · ● train · ○ eval about 11m · – export skipped`.
fn stages_text(life: &Lifecycle, stages: &[Value], current: Option<usize>) -> String {
    stages
        .iter()
        .enumerate()
        .map(|(index, stage)| {
            let stage: typed::PlanStage = read(stage);
            let name = stage.name.as_deref().unwrap_or_default();
            let unplanned = if stage.planned == Some(false) {
                " (unplanned)"
            } else {
                ""
            };
            if stage.skipped == Some(true) {
                return format!("\u{2013} {name} skipped");
            }
            let reached = current.is_some_and(|current| index <= current);
            let here = current == Some(index);
            if reached && !(here && life.live()) && (!here || life.phase == Some(Phase::Done)) {
                let took = stage
                    .started_at
                    .zip(stage.ended_at)
                    .map(|(from, to)| format!(" {}", short(to - from)))
                    .unwrap_or_default();
                return format!("\u{2713} {name}{took}{unplanned}");
            }
            if here || current.is_none() && index == 0 && life.live() {
                let mark = if life.live() { '\u{25cf}' } else { '\u{2717}' };
                return format!("{mark} {name}{unplanned}");
            }
            match stage.prior_ms.filter(|_| life.live()) {
                Some(prior) => format!("\u{25cb} {name} about {}", short(prior)),
                None => format!("\u{25cb} {name}"),
            }
        })
        .collect::<Vec<_>>()
        .join(" \u{b7} ")
}

fn eta_text(life: &Lifecycle, snapshot: Option<&Snapshot>, facts: &StatusFacts) -> Option<String> {
    let elapsed = |end: i64| short((end - life.start()).max(0));
    match life.phase? {
        Phase::Submitting | Phase::Starting => return Some("Not started".into()),
        Phase::Done => return Some(format!("Done in {}", elapsed(life.end()))),
        Phase::Failed => return Some(format!("Failed at {}", elapsed(life.end()))),
        Phase::Cancelled => return Some(format!("Stopped at {}", elapsed(life.end()))),
        Phase::Lost => return None,
        Phase::Running => {}
    }
    if life.contact_lost() || facts.degraded {
        let phase = snapshot.and_then(Snapshot::progress)?;
        let mut seen = format!("Last seen at step {}", number(phase.done?));
        if let Some(total) = phase.of {
            seen.push_str(&format!(" of {}", number(total)));
        }
        seen.push('.');
        return Some(with_cost(seen, facts.cost, true));
    }
    let now = facts.at;
    let text = match facts.estimate.map(read::<typed::Estimate>) {
        Some(estimate) if estimate.pending == Some(true) => {
            // Only bad timing keeps an estimate pending; a cost input degrades the cost alone.
            let timing = [
                "now",
                "as_of",
                "current",
                "started_at",
                "phase_started_at",
                "points",
            ];
            let why = facts
                .estimate_reasons
                .iter()
                .map(String::as_str)
                .find(|reason| timing.iter().any(|field| reason.starts_with(field)));
            format!("Estimating… ({})", why.unwrap_or("needs timed progress"))
        }
        Some(estimate) => {
            let gone = now - estimate.at.unwrap_or(now);
            let left = |ms: Option<i64>| short((ms.unwrap_or(0) - gone).max(0));
            let (lo, hi) = (left(estimate.lo_ms), left(estimate.hi_ms));
            let floor = estimate.floor == Some(true);
            let untimed: Vec<&str> = estimate
                .untimed
                .iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            // A run that reports in chunks can pass its midpoint between reports.
            let mid = estimate.mid_ms.unwrap_or(0);
            let mid_left = mid - gone;
            if !floor && mid > 0 && mid <= gone {
                let hi = estimate.hi_ms.unwrap_or(mid);
                if facts.stall_ms.is_none_or(|ms| ms <= 0) && hi > gone {
                    return Some(with_cost("Almost done".into(), facts.cost, false));
                }
                let due = now - gone + mid;
                return Some(with_cost(
                    format!(
                        "No progress for {} (was due about {})",
                        short(gone),
                        clock_text(due)
                    ),
                    facts.cost,
                    false,
                ));
            }
            // A floor counted down to nothing promises nothing: what is left is unknown.
            if floor && mid_left < 1_000 {
                return Some(with_cost(
                    if untimed.is_empty() {
                        "No estimate (timed from progress in the log; more work may follow it)"
                            .to_owned()
                    } else {
                        format!("No estimate (no earlier run timed {})", untimed.join(", "))
                    },
                    facts.cost,
                    false,
                ));
            }
            // A range whose ends read alike says nothing the time left does not.
            let mut detail: Vec<String> = if !untimed.is_empty() {
                vec![format!("no earlier run timed {}", untimed.join(", "))]
            } else if floor {
                vec!["timed from progress in the log; more work may follow it".to_owned()]
            } else {
                (lo != hi)
                    .then(|| format!("{lo} to {hi}"))
                    .into_iter()
                    .collect()
            };
            if let Some(pace) = facts.pace.map(read::<typed::Pace>) {
                let than = if pace.than.as_deref() == Some("earlier") {
                    "this experiment's last run"
                } else {
                    "the parent"
                };
                detail.push(format!(
                    "{}\u{d7} slower than {than} at this stage",
                    number(pace.times.unwrap_or_default())
                ));
            }
            if let Some(past) = estimate.past_limit_ms.filter(|ms| *ms > 0) {
                detail.push(format!("up to {} past the limit", short(past)));
            }
            if let Some(stall) = facts.stall_ms.filter(|ms| *ms > 0) {
                detail.push(format!(
                    "no progress for at least {}; assumes it resumes",
                    short(stall)
                ));
            }
            // A floor that every later stage is missing from counts only the stage the run is in.
            let stage = facts.stages.and_then(|(stages, current)| {
                let current = current?;
                let name = read::<typed::PlanStage>(stages.get(current)?)
                    .name
                    .filter(|name| !name.is_empty())?;
                let later = stages.len() - current - 1;
                (later > 0 && untimed.len() == later && !untimed.contains(&name.as_str()))
                    .then_some(name)
            });
            let duration = short(mid_left.max(1_000));
            let left = match stage {
                Some(stage) if floor => format!("{duration} of {stage} left"),
                _ if floor => format!("At least {duration} left"),
                _ => format!("{duration} left"),
            };
            if detail.is_empty() {
                left
            } else {
                format!("{left} ({})", detail.join("; "))
            }
        }
        None => match life.ends_at() {
            Some(end) => format!(
                "{} to the limit (ends by {})",
                short((end - now).max(0)),
                clock_text(end)
            ),
            None => match snapshot
                .and_then(Snapshot::progress)
                .filter(|p| p.done.is_some())
            {
                None if let Some(setup) = facts.setup.map(read::<typed::Setup>) => {
                    let state = setup.stage.as_deref().map_or_else(
                        || "Setting up".to_owned(),
                        |stage| format!("{stage} started"),
                    );
                    match setup.line.as_deref() {
                        Some(line) => format!("{state} · {line}"),
                        None => state,
                    }
                }
                // Most runs never report progress, so nothing is promised that may never come.
                None => "No estimate (no progress found in the log)".to_owned(),
                // A bar with a total says how much of it is left, never how much of the run.
                Some(phase) if phase.of.is_some() => {
                    "No estimate (how much is left is unknown)".to_owned()
                }
                Some(_) => "No estimate (no total or time limit)".to_owned(),
            },
        },
    };
    Some(with_cost(text, facts.cost, false))
}

fn with_cost(text: String, cost: Option<&Value>, last_seen: bool) -> String {
    let Some(cost) = cost else {
        return text;
    };
    let cost: typed::Cost = read(cost);
    let usd = |usd: Option<f64>| usd.map(|usd| format!("${usd:.2}"));
    let detail = if last_seen {
        usd(cost.so_far).map(|so_far| format!("{so_far} when last seen"))
    } else {
        usd(cost.so_far).map(|so_far| match usd(cost.projected) {
            Some(total) => format!("{so_far} so far, about {total} in all"),
            None => format!("{so_far} so far"),
        })
    };
    match detail {
        Some(detail) => format!("{text}  ·  {detail}"),
        None => text,
    }
}

/// A duration as the page writes it (`fmtDuration`), rounded down: "45s", "12m", "1h 0m", "2d 3h".
pub(crate) fn short(ms: i64) -> String {
    let seconds = ms.max(0) / 1000;
    let (minutes, hours) = (seconds / 60, seconds / 3600);
    match (hours, minutes) {
        (_, 0) => format!("{seconds}s"),
        (0, m) => format!("{m}m"),
        (h, m) if h < 24 => format!("{h}h {}m", m % 60),
        (h, _) => format!("{}d {}h", h / 24, h % 24),
    }
}

/// `HH:MM UTC`: status prints for agents and logs, which carry no time zone.
pub(crate) fn clock_text(ms: i64) -> String {
    let iso = crate::telemetry::iso8601_utc(ms);
    format!("{} UTC", &iso[11..16])
}

/// One measurement the way its view declared it, as the page's `fmtSignal` writes it: the word
/// `labels` gives its raw value, else as a duration, compactly, or scaled and rounded to `digits`.
pub(crate) fn value_text(value: &Value, spec: &Value) -> String {
    value_as(value, &read(spec))
}

fn value_as(value: &Value, spec: &typed::Spec) -> String {
    let raw = match value {
        Value::Number(n) => n.as_f64().map(|n| n.to_string()),
        Value::String(text) => Some(text.clone()),
        _ => None,
    };
    let word = |raw: String| spec.labels.get(raw).and_then(Value::as_str);
    if let Some(word) = raw.and_then(word) {
        return word.to_owned();
    }
    match value {
        Value::String(text) => text.clone(),
        Value::Number(n) => n.as_f64().map_or_else(
            || number(value),
            |value| match spec.shown_as.as_deref() {
                Some("duration") => short((value * 1000.0) as i64),
                Some("compact") => compact(value),
                _ => {
                    let scaled = value * spec.scale.unwrap_or(1.0);
                    match spec.digits.as_ref().and_then(Number::as_u64) {
                        Some(_) if scaled.abs() >= 1000.0 => fixed_as(scaled, 0, spec),
                        Some(digits) => fixed_as(scaled, digits as usize, spec),
                        None => measure_as(scaled, spec),
                    }
                }
            },
        ),
        Value::Null => "—".into(),
        other => other.to_string(),
    }
}

/// `value` to exactly `digits` places, rounded half away from zero on its shortest decimal, with
/// grouping and the sign and `%` its view declares, as `Intl.NumberFormat` writes it.
pub(crate) fn fixed(value: f64, digits: usize, spec: &Value) -> String {
    fixed_as(value, digits, &read(spec))
}

fn fixed_as(value: f64, digits: usize, spec: &typed::Spec) -> String {
    let shortest = value.abs().to_string();
    let (whole, fraction) = shortest.split_once('.').unwrap_or((&shortest, ""));
    let mut kept: Vec<u8> = whole
        .bytes()
        .chain(fraction.bytes().chain(std::iter::repeat(b'0')).take(digits))
        .collect();
    if fraction.as_bytes().get(digits).is_some_and(|d| *d >= b'5') {
        match kept.iter().rposition(|d| *d != b'9') {
            Some(at) => {
                kept[at] += 1;
                kept[at + 1..].fill(b'0');
            }
            None => {
                kept.fill(b'0');
                kept.insert(0, b'1');
            }
        }
    }
    let point = kept.len() - digits;
    let text = String::from_utf8(kept).expect("ASCII digits");
    let (whole, fraction) = text.split_at(point);
    let whole = whole.trim_start_matches('0');
    let mut text = number(if whole.is_empty() { "0" } else { whole });
    if digits > 0 {
        text.push('.');
        text.push_str(fraction);
    }
    let zero = text.bytes().all(|b| matches!(b, b'0' | b'.' | b','));
    let sign = if spec.sign == Some(true) {
        match () {
            _ if zero => "",
            _ if value < 0.0 => "-",
            _ => "+",
        }
    } else if value.is_sign_negative() && value != 0.0 {
        "-"
    } else {
        ""
    };
    let unit = if spec.percent() { "%" } else { "" };
    format!("{sign}{text}{unit}")
}

/// `value` in the page's compact notation: 1.2K, 12K, 123M, to two significant figures and never
/// fewer than its whole part.
fn compact(value: f64) -> String {
    let size = value.abs();
    let mut group = 0;
    while group < 4 && size >= 1000f64.powi(group + 1) {
        group += 1;
    }
    let text = loop {
        let scaled = size / 1000f64.powi(group);
        let (digits, power) = if scaled == 0.0 {
            ("0".to_owned(), 0)
        } else {
            significant(scaled, |power| (power + 1).max(2) as usize)
        };
        if power >= 3 && group < 4 {
            group += 1;
            continue;
        }
        let plain = match usize::try_from(power).map(|power| power + 1) {
            Ok(whole) if digits.len() <= whole => format!("{digits:0<whole$}"),
            Ok(whole) => format!("{}.{}", &digits[..whole], &digits[whole..]),
            Err(_) => format!("0.{}{digits}", "0".repeat((-power - 1) as usize)),
        };
        break plain;
    };
    let suffix = ["", "K", "M", "B", "T"][group as usize];
    let sign = if value < 0.0 { "-" } else { "" };
    format!("{sign}{text}{suffix}")
}

fn count_words(done: f64, of: Option<f64>, unit: &str) -> String {
    let done = number(done);
    let word = match unit {
        "" | "step" | "steps" => Some("step"),
        "round" | "rounds" => Some("round"),
        _ => None,
    };
    match (of.map(number), word) {
        (Some(of), Some(word)) => format!("{word} {done} of {of}"),
        (Some(of), None) => format!("{done} of {of} {unit}"),
        (None, _) if unit.is_empty() => format!("step {done}"),
        (None, _) => format!("{done} {unit}"),
    }
}

/// What a stage counts in, singular and lower case: "rounds" and "Round" are both "round", and no
/// unit is "step".
fn counted(text: &str) -> String {
    let text = if text.is_empty() { "step" } else { text };
    let text = text.to_lowercase();
    text.strip_suffix('s')
        .map_or_else(|| text.clone(), str::to_owned)
}

/// How a run's signals fall short of current and whole, in the words of the state they are in.
/// `reading` is whether anything will still read this run's log.
fn signal_notes(
    run: &str,
    reading: bool,
    availability: &Status,
    snapshot: Option<&Snapshot>,
) -> Vec<String> {
    let mut notes = Vec::new();
    let reported = snapshot.is_some_and(Snapshot::has_signals);
    if let Some(reason) = availability.reason.as_deref() {
        if availability.state.as_deref() == Some(REFOLD_FAILED) {
            notes.push(reason.to_owned());
            if let Some(at) = availability.retry_at {
                notes.push(format!(
                    "Reading the saved log again at {}.",
                    crate::telemetry::iso8601_utc(at)
                ));
            }
        } else {
            notes.push(match availability.state.as_deref() {
                Some("incomplete") => format!(
                "Signal collection could not finish. Read any saved output with `orx logs {run}`."
            ),
                Some("unavailable") => format!(
                    "Signal data could not be read. Read any saved output with `orx logs {run}`."
                ),
                _ => match availability.retry_at {
                    Some(at) => format!(
                        "Final signal collection is retrying; next attempt at {}.",
                        crate::telemetry::iso8601_utc(at)
                    ),
                    None => "Signal collection is delayed; orx keeps retrying.".to_owned(),
                },
            });
            notes.push(format!("Error details: {reason}"));
        }
    } else if availability.retry_at.is_some() {
        notes.push(READING_FINAL_LOG.to_owned());
    } else if !reported && reading {
        notes.push("No metrics found in the log yet.".to_owned());
    }
    if !reported {
        return notes;
    }
    if let Some(collected) = availability.last_collected_at {
        notes.push(format!(
            "Last collected at {}.",
            crate::telemetry::iso8601_utc(collected)
        ));
    }
    let Some(snapshot) = snapshot else {
        return notes;
    };
    notes.push(format!(
        "Data as of {}.",
        crate::telemetry::iso8601_utc(snapshot.updated_at)
    ));
    // A settled collection marks the checkpoint too, unless a collection held it then.
    let settled = (availability.state.as_deref() == Some("incomplete"))
        .then_some("collection_incomplete")
        .filter(|settled| !snapshot.coverage.reasons.iter().any(|r| r == settled));
    let reasons = snapshot.coverage.reasons.iter().map(String::as_str);
    for reason in reasons.chain(settled) {
        let text = match reason {
            "catching_up" | "rebuilding" | "log_replaced" if !reading => continue,
            "catching_up" | "rebuilding" | "log_replaced" => "Signal history is still being read",
            "truncated" => "Some signal history exceeded the retention limits",
            "missing_prefix" => "The beginning of the log is unavailable",
            "collection_incomplete" => "The run ended before all signals could be kept",
            "log_missing" => "The raw log is unavailable",
            "missing_middle" => "The saved log is missing bytes between its retained ranges",
            "missing_suffix" => "The end of the saved log is unavailable",
            _ => "Signal coverage is partial",
        };
        notes.push(format!("{text}. Inspect `orx logs {run}`."));
    }
    notes
}

/// A number no view gave digits, as the page writes it (`fmtMeasure`): to three significant
/// figures and never fewer than its whole part, and one too small or too large for that as
/// `3e-4`, with the sign and the `%` its view declares. A nonzero value never reads as zero.
pub(crate) fn measure(value: f64, spec: &Value) -> String {
    measure_as(value, &read(spec))
}

fn measure_as(value: f64, spec: &typed::Spec) -> String {
    let size = value.abs();
    let text = if size == 0.0 {
        "0".to_owned()
    } else if (1e-3..1e15).contains(&size) {
        let (digits, power) = significant(size, |power| (power + 1).max(3) as usize);
        let plain = match usize::try_from(power).map(|power| power + 1) {
            Ok(whole) if digits.len() <= whole => format!("{digits:0<whole$}"),
            Ok(whole) => format!("{}.{}", &digits[..whole], &digits[whole..]),
            Err(_) => format!("0.{}{digits}", "0".repeat((-power - 1) as usize)),
        };
        number(plain)
    } else {
        let (digits, power) = significant(size, |_| 3);
        let (first, rest) = digits.split_at(1);
        let point = if rest.is_empty() { "" } else { "." };
        format!("{first}{point}{rest}e{power}")
    };
    let sign = if value < 0.0 {
        "-"
    } else if value > 0.0 && spec.sign == Some(true) {
        "+"
    } else {
        ""
    };
    let unit = if spec.percent() { "%" } else { "" };
    format!("{sign}{text}{unit}")
}

/// A positive `size`'s shortest decimal, rounded half away from zero to the count of significant
/// digits `count` gives for its power of ten, as `Intl.NumberFormat` rounds: the digits without
/// trailing zeros, and the power of ten of the first.
fn significant(size: f64, count: impl Fn(i32) -> usize) -> (String, i32) {
    let shortest = format!("{size:e}");
    let (mantissa, power) = shortest.split_once('e').expect("exponent form");
    let mut power: i32 = power.parse().expect("an exponent");
    let all: Vec<u8> = mantissa.bytes().filter(u8::is_ascii_digit).collect();
    let count = count(power);
    let mut kept = all[..count.min(all.len())].to_vec();
    if all.get(count).is_some_and(|digit| *digit >= b'5') {
        match kept.iter().rposition(|digit| *digit != b'9') {
            Some(at) => {
                kept[at] += 1;
                kept.truncate(at + 1);
            }
            None => {
                kept = vec![b'1'];
                power += 1;
            }
        }
    }
    let kept = String::from_utf8(kept).expect("ASCII digits");
    (kept.trim_end_matches('0').to_owned(), power)
}

pub(super) fn number(value: impl std::fmt::Display) -> String {
    let raw = value.to_string();
    if raw.contains(['e', 'E']) {
        return raw;
    }
    let (integer, fraction) = raw
        .split_once('.')
        .map_or((raw.as_str(), None), |(a, b)| (a, Some(b)));
    let sign = if integer.starts_with('-') { "-" } else { "" };
    let digits = integer.trim_start_matches('-');
    let mut out = String::from(sign);
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    if let Some(fraction) = fraction {
        out.push('.');
        out.push_str(fraction);
    }
    out
}
