#[derive(Clone, Copy, Debug)]
pub(crate) struct Range {
    pub lo_ms: f64,
    pub mid_ms: f64,
    pub hi_ms: f64,
}

#[derive(Clone, Debug)]
pub(crate) struct Phase {
    pub total: Option<f64>,
    pub prior: Option<Range>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Point {
    pub at: f64,
    pub done: f64,
}

#[derive(Clone, Copy, Debug)]
enum Spend {
    NeverReported,
    Reported { usd: f64, at_phase_start: f64 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum InputError {
    NonFinite {
        field: &'static str,
        index: Option<usize>,
        value: f64,
    },
    BelowMinimum {
        field: &'static str,
        index: Option<usize>,
        value: f64,
        minimum: f64,
    },
    AboveMaximum {
        field: &'static str,
        index: Option<usize>,
        value: f64,
        maximum: f64,
    },
    NonPositive {
        field: &'static str,
        index: Option<usize>,
        value: f64,
    },
}

impl std::fmt::Display for InputError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (field, index, value) = match *self {
            Self::NonFinite {
                field,
                index,
                value,
            }
            | Self::BelowMinimum {
                field,
                index,
                value,
                ..
            }
            | Self::AboveMaximum {
                field,
                index,
                value,
                ..
            }
            | Self::NonPositive {
                field,
                index,
                value,
            } => (field, index, value),
        };
        write!(f, "{field}")?;
        if let Some(index) = index {
            write!(f, "[{index}]")?;
        }
        write!(f, " = {value}: ")?;
        match self {
            Self::NonFinite { .. } => write!(f, "must be finite"),
            Self::BelowMinimum { minimum, .. } => write!(f, "must be at least {minimum}"),
            Self::AboveMaximum { maximum, .. } => write!(f, "must be at most {maximum}"),
            Self::NonPositive { .. } => write!(f, "must be positive"),
        }
    }
}

impl std::error::Error for InputError {}

fn bounded(
    field: &'static str,
    index: Option<usize>,
    value: f64,
    minimum: f64,
    maximum: f64,
) -> Result<(), InputError> {
    if !value.is_finite() {
        return Err(InputError::NonFinite {
            field,
            index,
            value,
        });
    }
    if value < minimum {
        return Err(InputError::BelowMinimum {
            field,
            index,
            value,
            minimum,
        });
    }
    if value > maximum {
        return Err(InputError::AboveMaximum {
            field,
            index,
            value,
            maximum,
        });
    }
    Ok(())
}

fn checked<T>(result: Result<T, InputError>, errors: &mut Vec<InputError>) -> Option<T> {
    match result {
        Ok(value) => Some(value),
        Err(error) => {
            errors.push(error);
            None
        }
    }
}

fn clock_time(field: &'static str, value: f64, at: f64) -> Result<f64, InputError> {
    if value.is_finite() && value > at && value - at <= 5000.0 {
        return Ok(at);
    }
    bounded(field, None, value, 0.0, at).map(|()| value)
}

#[derive(Clone, Debug)]
pub(crate) struct Input {
    pub now: f64,
    pub started_at: f64,
    /// Unknown when the phase began in bytes read after the fact.
    pub phase_started_at: Option<f64>,
    /// Last authoritative observation; freezes elapsed and cost during contact loss.
    pub as_of: f64,
    pub contact_lost: bool,
    pub phases: Vec<Phase>,
    pub current: usize,
    /// A phase may have started even when its start time is unknown.
    pub current_started: bool,
    /// Observed reports only, including resumed counts; never insert a phase origin.
    pub points: Vec<Point>,
    /// Whether `points` are placed in time. Unplaced points keep their durations, so a range
    /// is known, but where they lie, and so any stall, is not.
    pub placed: bool,
    pub ends_at: Option<f64>,
    pub machine_cost_unknown: bool,
    spend: Spend,
    /// `phases` is the run's declared plan, stages to come included: a stage's weight is its
    /// prior, so whole-run progress is unknown unless every stage has one, and a stage with no
    /// prior leaves time left a floor.
    pub planned: bool,
}

#[derive(Debug)]
pub(crate) struct Eta {
    pub range: Option<Range>,
    /// Last valid progress time, or `cost.at` when no timing is available.
    pub at: f64,
    pub pending: bool,
    /// Overrun from `cost.at`: `now` while live, `as_of` after contact loss.
    pub past_limit_ms: Option<f64>,
    /// The range leaves out a stage to come whose length is unknown: the time left is at least it.
    pub floor: bool,
}

#[derive(Debug)]
pub(crate) struct Segment {
    pub weight: f64,
    pub fill: Option<f64>,
}

#[derive(Debug)]
pub(crate) struct Cost {
    pub so_far: Option<f64>,
    pub projected: Option<f64>,
    pub spend: Option<f64>,
}

#[derive(Debug)]
pub(crate) struct Output {
    pub phase_fraction: Option<f64>,
    pub segments: Vec<Segment>,
    pub whole: Option<f64>,
    pub current_phase: Option<Eta>,
    pub estimate: Option<Eta>,
    pub completed_slices: usize,
    pub stall_ms: Option<f64>,
    pub errors: Vec<InputError>,
    pub cost: Cost,
}

fn median(values: &[f64]) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let n = sorted.len();
    if n == 0 {
        0.0
    } else {
        (sorted[(n - 1) / 2] + sorted[n / 2]) / 2.0
    }
}

fn deviation(values: &[f64], center: f64, floor: f64) -> f64 {
    let residuals: Vec<_> = values.iter().map(|v| (v - center).abs()).collect();
    (median(&residuals) * 1.4826).max(floor)
}

fn phase_range(
    total: Option<f64>,
    prior: Option<Range>,
    points: &[Point],
) -> (Option<Range>, usize) {
    let Some(total) = total else {
        return (None, 0);
    };
    let done = points.last().map_or(0.0, |p| p.done);
    let remaining = (1.0 - done / total).max(0.0);
    let prior = prior.map(|r| Range {
        lo_ms: (r.mid_ms * 0.75).min(r.lo_ms) * remaining,
        mid_ms: r.mid_ms * remaining,
        hi_ms: (r.mid_ms * 1.3).max(r.hi_ms) * remaining,
    });
    let bins = orx_signals::slice_count(total);
    let Some(first) = points.first() else {
        return (prior, 0);
    };
    let width = total / bins as f64;
    let mut crossings = Vec::new();
    let mut j = 0;
    let mut last_bin = 0;
    for k in 0..=bins {
        let goal = orx_signals::slice_boundary(total, k);
        if goal > done {
            break;
        }
        // A relative tolerance cannot turn a tiny partial slice into a full one.
        let tolerance = 4.0 * f64::EPSILON * goal.abs().max(first.done.abs());
        let at_first = (goal - first.done).abs() <= tolerance;
        if goal < first.done && !at_first {
            continue;
        }
        last_bin = k;
        if at_first {
            crossings.push(first.at);
            continue;
        }
        while j + 2 < points.len() && points[j + 1].done < goal {
            j += 1;
        }
        if j + 1 >= points.len() {
            break;
        }
        let a = points[j];
        let b = points[j + 1];
        let fraction = (goal - a.done) / (b.done - a.done);
        crossings.push(a.at + fraction * (b.at - a.at));
    }
    let durations: Vec<_> = crossings.windows(2).map(|p| p[1] - p[0]).collect();
    let n = durations.len();
    if done >= total {
        return (
            Some(Range {
                lo_ms: 0.0,
                mid_ms: 0.0,
                hi_ms: 0.0,
            }),
            n,
        );
    }
    let rates: Vec<_> = points
        .windows(2)
        .filter(|pair| pair[1].done > pair[0].done && pair[1].at > pair[0].at)
        .rev()
        .take(12)
        .map(|pair| (pair[1].at - pair[0].at) / (pair[1].done - pair[0].done))
        .collect();
    let live = (!rates.is_empty()).then(|| {
        let mid_ms = (total - done) * median(&rates);
        Range {
            lo_ms: mid_ms * 0.5,
            mid_ms,
            hi_ms: mid_ms * 1.6,
        }
    });
    // The partial first slice is absent; the first observed full slice is warm-up.
    let usable = &durations[1.min(n)..];
    if usable.is_empty() {
        return (prior.filter(|_| rates.len() < 4).or(live).or(prior), n);
    }
    let window = &usable[usable.len().saturating_sub(14)..];
    let center = median(window);
    let mad = deviation(window, center, center * 0.01);
    let level = window
        .iter()
        .map(|v| v.clamp(center - 3.0 * mad, center + 3.0 * mad))
        .sum::<f64>()
        / window.len() as f64;
    if level <= 0.0 {
        return (live.or(prior), n);
    }
    let mut slope = 0.0;
    let mut last_level = level;
    let mut noise = mad.max(level * 0.01);
    if window.len() >= 5 {
        let mut slopes = Vec::new();
        for (i, a) in window.iter().enumerate() {
            for (j, b) in window.iter().enumerate().skip(i + 1) {
                slopes.push((b - a) / (j - i) as f64);
            }
        }
        let trend = median(&slopes);
        let residuals: Vec<_> = window
            .iter()
            .enumerate()
            .map(|(i, y)| y - trend * i as f64)
            .collect();
        let intercept = median(&residuals);
        let spread = deviation(&residuals, intercept, level * 0.01);
        let tau = slopes
            .iter()
            .map(|v| if *v == 0.0 { 0.0 } else { v.signum() })
            .sum::<f64>()
            / slopes.len() as f64;
        if tau.abs() >= 0.6 && trend.abs() * (window.len() - 1) as f64 > 3.0 * spread {
            slope = trend;
            last_level = intercept + trend * (window.len() - 1) as f64;
            noise = spread;
        }
    }
    let sum = |trend: f64| {
        let predict =
            |k: usize| (0.3 * level).max(last_level + trend * (k as f64 - (last_bin as f64 - 1.0)));
        let partial =
            (1.0 - (done - orx_signals::slice_boundary(total, last_bin)) / width).clamp(0.0, 1.0);
        partial * predict(last_bin) + ((last_bin + 1)..bins).map(predict).sum::<f64>()
    };
    let mid_ms = sum(slope);
    let half = sum(slope / 2.0);
    let relative =
        (0.03 + 1.3 * (noise / level) / (window.len() as f64).sqrt() + 0.35 / (n + 1) as f64)
            .clamp(0.04, 0.60);
    let lo_ms = mid_ms.min(half) * (1.0 - relative);
    let hi_ms = mid_ms.max(half) * (1.0 + relative);
    (
        Some(Range {
            lo_ms,
            mid_ms,
            hi_ms,
        }),
        n,
    )
}

/// All timestamps and durations are milliseconds; observations belong to one phase occurrence.
pub(crate) fn estimate(input: &Input) -> Result<Output, InputError> {
    if input.current >= input.phases.len() {
        return Err(InputError::AboveMaximum {
            field: "current",
            index: None,
            value: input.current as f64,
            maximum: input.phases.len() as f64 - 1.0,
        });
    }
    bounded("now", None, input.now, 0.0, f64::INFINITY)?;
    bounded("as_of", None, input.as_of, 0.0, input.now)?;
    let at = if input.contact_lost {
        input.as_of
    } else {
        input.now
    };
    let mut errors = Vec::new();
    let started_at = checked(clock_time("started_at", input.started_at, at), &mut errors);
    let phase_started_at = input
        .phase_started_at
        .and_then(|start| checked(clock_time("phase_started_at", start, at), &mut errors));
    let elapsed = started_at.map(|start| at - start);
    let ends_at = input.ends_at.and_then(|end| {
        checked(
            bounded("ends_at", None, end, 0.0, f64::INFINITY),
            &mut errors,
        )
        .map(|()| end)
    });
    let mut phases = input.phases.clone();
    for (index, phase) in phases.iter_mut().enumerate() {
        if let Some(value) = phase.total {
            let result = if value == 0.0 {
                Err(InputError::NonPositive {
                    field: "total",
                    index: Some(index),
                    value,
                })
            } else {
                bounded("total", Some(index), value, 0.0, f64::INFINITY)
            };
            phase.total = checked(result, &mut errors).map(|()| value);
        }
        if let Some(r) = phase.prior {
            let mid = checked(
                bounded("prior.mid_ms", Some(index), r.mid_ms, 0.0, f64::INFINITY),
                &mut errors,
            );
            let lo = checked(
                bounded("prior.lo_ms", Some(index), r.lo_ms, 0.0, r.mid_ms),
                &mut errors,
            );
            let hi = checked(
                bounded("prior.hi_ms", Some(index), r.hi_ms, r.mid_ms, f64::INFINITY),
                &mut errors,
            );
            if mid.is_none() || lo.is_none() || hi.is_none() {
                phase.prior = None;
            }
        }
    }
    let mut points = Vec::<Point>::new();
    let mut previous_done = 0.0;
    let mut previous_at = 0.0;
    let mut points_valid = true;
    let mut progress_valid = true;
    let latest = if input.placed {
        input.as_of
    } else {
        f64::INFINITY
    };
    for (index, point) in input.points.iter().enumerate() {
        if checked(
            bounded(
                "points.done",
                Some(index),
                point.done,
                previous_done,
                f64::INFINITY,
            ),
            &mut errors,
        )
        .is_none()
        {
            progress_valid = false;
            points_valid = false;
        }
        if checked(
            bounded("points.at", Some(index), point.at, previous_at, latest),
            &mut errors,
        )
        .is_none()
        {
            points_valid = false;
        }
        previous_done = point.done;
        previous_at = point.at;
        if points.last().is_some_and(|last| last.at == point.at) {
            points.pop();
        }
        points.push(*point);
    }
    let (spend, spent_in_phase) = match input.spend {
        Spend::NeverReported => (None, None),
        Spend::Reported {
            usd,
            at_phase_start,
        } => {
            let amount = checked(
                bounded("spend.usd", None, usd, 0.0, f64::INFINITY),
                &mut errors,
            )
            .map(|()| usd);
            let baseline = checked(
                bounded(
                    "spend.at_phase_start",
                    None,
                    at_phase_start,
                    0.0,
                    f64::INFINITY,
                ),
                &mut errors,
            );
            let monotonic = checked(
                bounded("spend.usd", None, usd, at_phase_start, f64::INFINITY),
                &mut errors,
            );
            let spent_in_phase = baseline.and(monotonic).map(|()| usd - at_phase_start);
            (amount, spent_in_phase)
        }
    };
    let phase = &phases[input.current];
    let open = input.phases[input.current].total.is_none();
    let observed = input.points.last().map(|p| p.done);
    let done = observed.unwrap_or(0.0);
    let total = phase.total;
    let fraction = total
        .filter(|_| progress_valid)
        .zip(observed)
        .map(|(total, done)| (done / total).min(1.0));
    let limit_fill = elapsed
        .zip(ends_at)
        .zip(started_at)
        .and_then(|((elapsed, end), start)| {
            if end <= start {
                None
            } else {
                Some((elapsed / (end - start)).clamp(0.0, 1.0))
            }
        });
    // A stage in progress with no total is timed against its prior, when it has one.
    let prior_fill = phase
        .prior
        .zip(phase_started_at)
        .filter(|(prior, start)| input.planned && open && at - start < prior.mid_ms)
        .map(|(prior, start)| ((at - start) / prior.mid_ms).clamp(0.0, 1.0));
    let open_fill = if input.planned && phases.len() > 1 {
        prior_fill
    } else {
        prior_fill.or(limit_fill)
    };
    let weights_estimated = phases.iter().any(|p| p.prior.is_none());
    let weight_sum = if weights_estimated {
        phases.len() as f64
    } else {
        phases.iter().map(|p| p.prior.unwrap().mid_ms).sum()
    };
    let weights_estimated = weights_estimated || weight_sum == 0.0;
    let segments: Vec<_> = phases
        .iter()
        .enumerate()
        .map(|(i, p)| Segment {
            weight: if weights_estimated {
                1.0 / phases.len() as f64
            } else {
                p.prior.unwrap().mid_ms / weight_sum
            },
            fill: if i < input.current {
                Some(1.0)
            } else if i == input.current {
                if open {
                    open_fill
                } else {
                    fraction
                }
            } else {
                Some(0.0)
            },
        })
        .collect();
    // Without a plan the stages to come are unknown, so a share of the whole run is too.
    let whole = if phases.len() > 1 && (weights_estimated || !input.planned) {
        None
    } else if open && !(input.planned && phases.len() > 1) {
        open_fill
    } else {
        segments
            .iter()
            .try_fold(0.0, |sum, s| Some(sum + s.weight * s.fill?))
    };
    let mut gaps = Vec::new();
    let mut last_progress = points.first().map(|p| p.at);
    let mut last_report = None;
    for (index, pair) in input.points.windows(2).enumerate() {
        let progressed = pair[1].done > pair[0].done;
        if progressed {
            if let Some(previous) = last_report {
                let gap = pair[1].at - previous;
                if gap > 0.0 {
                    gaps.push(gap);
                }
            }
            last_progress = Some(pair[1].at);
        }
        if index == 0 || progressed {
            last_report = Some(pair[1].at);
        }
    }
    let cadence = if gaps.is_empty() {
        phase
            .prior
            .map(|prior| prior.mid_ms / total.map_or(1, orx_signals::slice_count) as f64)
    } else {
        Some(median(&gaps[gaps.len().saturating_sub(12)..]))
    };
    let silence = if input.placed {
        last_progress.or(phase_started_at)
    } else {
        phase_started_at.filter(|_| points.is_empty())
    }
    .map(|last| (at - last).max(0.0));
    let complete = progress_valid && total.is_some_and(|total| done >= total);
    let stall_ms = if complete {
        Some(0.0)
    } else if points_valid {
        cadence.zip(silence).map(|(gap, silence)| {
            if silence > 90_000.0_f64.max(4.0 * gap) {
                silence
            } else {
                0.0
            }
        })
    } else {
        None
    };
    // Repeated unchanged reports must not refit the last range during a stall.
    let timed = &points[..points
        .iter()
        .rposition(|p| Some(p.at) == last_progress)
        .map_or(0, |i| i + 1)];
    let unstarted_prior = phase.prior.filter(|_| !input.current_started);
    let timing_prior = phase.prior.filter(|_| {
        !input.current_started
            || timed
                .windows(2)
                .any(|pair| pair[1].done > pair[0].done && pair[1].at > pair[0].at)
    });
    let (current_range, completed_slices) = if points_valid {
        phase_range(phase.total, timing_prior, timed)
    } else {
        (None, 0)
    };
    // A stage not yet started can be timed from the earlier run.
    let current_range = current_range.or_else(|| {
        let prior = unstarted_prior.filter(|_| input.planned && open)?;
        Some(Range {
            lo_ms: prior.lo_ms.min(prior.mid_ms * 0.85),
            mid_ms: prior.mid_ms,
            hi_ms: prior.hi_ms.max(prior.mid_ms * 1.2),
        })
    });
    let estimate_at = if timed.is_empty() || !points_valid || !input.placed {
        at
    } else {
        last_progress.unwrap_or(at)
    };
    let finish = |remaining: f64| at + remaining;
    let eta = |range: Option<Range>, floor: bool| Eta {
        range,
        at: estimate_at,
        pending: range.is_none(),
        past_limit_ms: range
            .filter(|_| !floor)
            .and_then(|r| ends_at.map(|end| (finish(r.hi_ms) - end).max(0.0))),
        floor,
    };
    let later = |range: Range, prior: Range| Range {
        lo_ms: range.lo_ms + prior.lo_ms.min(prior.mid_ms * 0.85),
        mid_ms: range.mid_ms + prior.mid_ms,
        hi_ms: range.hi_ms + prior.hi_ms.max(prior.mid_ms * 1.2),
    };
    let mut total_range = current_range;
    // A plan's stage with no prior is left out, so what is left is at least the rest.
    let mut floor = false;
    if input.planned {
        if current_range.is_none() && open {
            floor = true;
            total_range = Some(Range {
                lo_ms: 0.0,
                mid_ms: 0.0,
                hi_ms: 0.0,
            });
        }
        for stage in phases.iter().skip(input.current + 1) {
            match stage.prior {
                Some(prior) => total_range = total_range.map(|r| later(r, prior)),
                None => floor = true,
            }
        }
    } else {
        for stage in phases.iter().skip(input.current + 1) {
            total_range = total_range
                .zip(stage.prior)
                .map(|(r, prior)| later(r, prior));
        }
    }
    let projected = total
        .zip(spend)
        .zip(spent_in_phase)
        .filter(|_| {
            !input.machine_cost_unknown
                && input.current + 1 == phases.len()
                && progress_valid
                && done > 0.0
        })
        .map(|((total, usd), spent_in_phase)| {
            usd + spent_in_phase / done * (total - done).max(0.0)
        });
    Ok(Output {
        phase_fraction: fraction,
        segments,
        whole: whole.filter(|_| !floor),
        current_phase: input.phases[input.current]
            .total
            .map(|_| eta(current_range, false)),
        estimate: if input.planned && !(input.current_started && open) {
            match total_range {
                Some(_) => Some(eta(total_range, floor)),
                // Pending only while the stage's own pace is still being learned.
                None => (input.phases[input.current].total.is_some() && current_range.is_none())
                    .then(|| eta(None, false)),
            }
        } else {
            input.phases[input.current]
                .total
                .map(|_| eta(total_range, false))
        },
        completed_slices,
        stall_ms,
        errors,
        cost: Cost {
            so_far: if input.machine_cost_unknown {
                None
            } else {
                spend.map(f64::abs)
            },
            projected,
            spend,
        },
    })
}

/// One stage of a run with a declared plan, as shown: one the run went through, one to come, or
/// one it skipped.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Stage {
    pub name: String,
    pub of: Option<f64>,
    pub unit: Option<String>,
    /// The index in the fold's phases of the occurrence that is this stage, once the run reached it.
    pub phase: Option<usize>,
    pub planned: bool,
    pub skipped: bool,
    /// How long an earlier run took over the same stage.
    pub prior: Option<Prior>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Prior {
    /// Scaled to this stage's total when both runs declared one.
    pub ms: f64,
    pub by: TimedBy,
    pub per_unit_ms: Option<f64>,
}

/// The run a stage's expected length comes from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum TimedBy {
    /// The experiment's own last run that finished.
    Earlier,
    Parent,
}

pub(crate) fn prior_scale(
    stage: &Stage,
    previous: &orx_signals::Phase,
) -> Result<f64, &'static str> {
    if stage
        .unit
        .as_deref()
        .zip(previous.unit.as_deref())
        .is_some_and(|(mine, theirs)| mine != theirs)
    {
        return Err("the parent counted a different unit");
    }

    match (stage.of, previous.of) {
        (None, None) => Ok(1.0),
        (Some(mine), Some(theirs)) if (mine <= 1.0) == (theirs <= 1.0) => Ok(mine / theirs),
        (Some(_), Some(_)) => Err("one run counts a single item and the other counts several"),
        _ => Err("only one run declares a total"),
    }
}

/// Lays a run's phase occurrences over its plan, in order. An occurrence is the next planned stage
/// of its name, and the planned stages it passed over were skipped; one the plan does not name is
/// unplanned, and the plan grows by it there; with no plan, every occurrence is unplanned. A run
/// that finished skipped the stages it never reached. A stage's prior is how long the first of
/// `timed` that went through that occurrence with a comparable count took over it; each comes with
/// whether that run finished.
pub(crate) fn stages(
    plan: &[orx_signals::Stage],
    signals: Option<&orx_signals::Snapshot>,
    finished: bool,
    timed: &[(&orx_signals::Snapshot, bool, TimedBy)],
) -> Vec<Stage> {
    let planned = |stage: &orx_signals::Stage, skipped: bool| Stage {
        name: stage.phase.clone(),
        of: stage.of.as_ref().and_then(serde_json::Number::as_f64),
        unit: stage.unit.clone(),
        phase: None,
        planned: true,
        skipped,
        prior: None,
    };
    let mut shown = Vec::new();
    let mut next = 0;
    for (index, occurrence) in signals.map_or(&[][..], |s| &s.phases).iter().enumerate() {
        let found = plan[next..]
            .iter()
            .position(|stage| stage.phase == occurrence.name);
        let stage = found.map(|offset| {
            shown.extend(plan[next..next + offset].iter().map(|s| planned(s, true)));
            next += offset + 1;
            &plan[next - 1]
        });
        shown.push(Stage {
            name: occurrence.name.clone(),
            of: occurrence
                .of
                .or(stage.and_then(|s| s.of.as_ref()?.as_f64())),
            unit: occurrence
                .unit
                .clone()
                .or_else(|| stage.and_then(|s| s.unit.clone())),
            phase: Some(index),
            planned: stage.is_some(),
            skipped: false,
            prior: None,
        });
    }
    shown.extend(plan[next..].iter().map(|s| planned(s, finished)));

    let mut counted: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for stage in &mut shown {
        let count = counted.entry(stage.name.clone()).or_default();
        stage.prior = timed.iter().find_map(|(run, finished, by)| {
            let (index, phase) = run
                .phases
                .iter()
                .enumerate()
                .filter(|(_, phase)| phase.name == stage.name)
                .nth(*count)?;
            let scale = prior_scale(stage, phase).ok()?;

            // The last stage of a run that finished ended with its log.
            let end = phase.ended_at.or(run
                .timing
                .last_log_at
                .filter(|_| *finished && index + 1 == run.phases.len()))?;
            let ms = (end - phase.started_at?) as f64;
            (ms > 0.0).then(|| Prior {
                ms: ms * scale,
                by: *by,
                per_unit_ms: phase.done.filter(|done| *done > 0.0).map(|done| ms / done),
            })
        });
        *count += 1;
    }
    shown
}

/// What the laptop knows of a run besides its signals, on the laptop's clock.
#[derive(Clone, Debug)]
pub(crate) struct Run {
    pub started_at: f64,
    pub contact_lost: bool,
    pub ends_at: Option<f64>,
    pub machine_cost_unknown: bool,
}

/// Evaluates a run in its host's time. `plan` is the run's stages as `stages` lays them, a
/// declared plan's or, with none, the occurrences timed from earlier runs. Every time in a checkpoint is on the clock that folded
/// it; `clock` is the `(host, laptop)` pair from the last successful collection, which maps the
/// laptop's `now` and the run's own times onto that clock, so skew of any size changes nothing
/// and output times are the host's. The pair's host time is what the data is known as of.
/// Without a pair the checkpoint is read on its own clock, at its last time once it has ended.
/// A report is placed only through the fold's anchor.
pub(crate) fn with_signals(
    run: Run,
    signals: &orx_signals::Snapshot,
    plan: &[Stage],
    clock: Option<(f64, f64)>,
    now: f64,
) -> Input {
    let (as_of, offset) = match clock {
        Some((host, laptop)) => (host, host - laptop),
        None => (signals.updated_at as f64, 0.0),
    };
    let ended = signals.extra.get("terminal") == Some(&serde_json::Value::Bool(true));
    let now = if clock.is_none() && ended {
        as_of
    } else {
        now + offset
    };
    let host = |laptop: f64| laptop + offset;
    let spend = match signals.spend {
        Some(usd) => Spend::Reported {
            usd,
            // An unknown baseline keeps the original diagnostic and blocks extrapolation.
            at_phase_start: if signals.phases.len() <= 1 {
                0.0
            } else {
                f64::NAN
            },
        },
        None => Spend::NeverReported,
    };
    let mut input = Input {
        now,
        started_at: host(run.started_at),
        phase_started_at: signals.timing.started_ms.map(|ms| ms as f64),
        as_of,
        contact_lost: run.contact_lost,
        phases: vec![Phase {
            total: None,
            prior: None,
        }],
        current: 0,
        current_started: false,
        points: Vec::new(),
        placed: true,
        ends_at: run.ends_at.map(host),
        machine_cost_unknown: run.machine_cost_unknown,
        spend,
        planned: false,
    };
    let prior = |stage: &Stage| {
        stage.prior.map(|prior| Range {
            lo_ms: prior.ms,
            mid_ms: prior.ms,
            hi_ms: prior.ms,
        })
    };
    // Stages to come and skipped ones have no reports; skipped ones take no time.
    let shown: Vec<&Stage> = plan.iter().filter(|stage| !stage.skipped).collect();
    let declared = plan.iter().any(|stage| stage.planned);
    let planned = |input: &mut Input| {
        input.phases = shown
            .iter()
            .map(|stage| Phase {
                total: stage.of,
                prior: prior(stage),
            })
            .collect();
        input.current = shown
            .iter()
            .position(|stage| {
                stage.phase.is_some() && stage.phase == signals.phases.len().checked_sub(1)
            })
            .unwrap_or(0);
        input.planned = true;
    };
    let Some(phase) = signals.phases.last() else {
        if declared {
            planned(&mut input);
        }
        return input;
    };

    input.current_started = true;

    // `t` gives only differences; the anchor's read time is what places them.
    let offset = if phase.timing_source == "observed" {
        Some(0.0)
    } else {
        signals
            .timing
            .anchor
            .filter(|anchor| anchor.0 == phase.occurrence)
            .map(|(_, t, at)| at as f64 - t * 1000.0)
    };
    let to_point = |&(_, t, done): &(usize, f64, f64)| Point {
        at: offset.map_or(t * 1000.0, |offset| (t * 1000.0 + offset).min(as_of)),
        done,
    };
    input.points = signals
        .timing
        .progress_points
        .iter()
        .filter(|point| point.0 == phase.occurrence)
        .map(to_point)
        .collect();
    input.placed = offset.is_some();

    let first_report = input.points.first().filter(|_| input.placed);
    input.phase_started_at = phase
        .started_at
        .map(|ms| ms as f64)
        .or(first_report.map(|point| point.at));
    // Several bars leave the whole run open: one stage that fills against its time limit, since
    // how many bars are still to come is unknown. So does a full bar or pattern-read counter on a
    // run still going.
    let full = matches!(phase.source.as_str(), "detected" | "pattern")
        && !ended
        && phase
            .of
            .zip(phase.done)
            .is_some_and(|(of, done)| done >= of);
    if signals.several_bars() || full {
        return input;
    }
    if declared {
        planned(&mut input);
        return input;
    }
    input.phases = signals
        .phases
        .iter()
        .enumerate()
        .map(|(index, occurrence)| Phase {
            total: occurrence.of,
            prior: plan
                .iter()
                .find(|stage| stage.phase == Some(index))
                .and_then(prior),
        })
        .collect();
    input.current = signals.phases.len() - 1;
    input
}
