//! What OpenResearch's chats and runs spent: agent cost per day, and compute
//! cost from what the provider billed, else from the price each run was quoted.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Duration;

use crate::error::Result;
use crate::jobs::modal;
use crate::local::usage::{AgentSpend, BackendSpend, ChatCompute, PlanUsage, UsageReport};
use crate::store::{BilledRun, Cost, Store};

/// Backends that bill for running time and have a price to read. The user's own machines and
/// clusters cost nothing orx can see; Vercel and Tinker have no per-run price.
pub(crate) const BILLED: [&str; 3] = ["openresearch_job", "hf_job", "modal_job"];

/// Billed backends whose price is a list price, still readable after a run ends; a box's price
/// went with the box.
pub(crate) const LIST_PRICED: [&str; 2] = ["hf_job", "modal_job"];

const HOUR: i64 = 3_600_000;
/// How long after an hour ends Modal's report is read for it, since it can lag.
const BILL_SETTLE: i64 = HOUR;
/// The longest span Modal's hourly report covers.
const REPORT_SPAN: i64 = 7 * 24 * HOUR;
/// Runs that ended longer ago keep their estimate, since a sandbox runs at most a day.
const BILL_WINDOW: i64 = REPORT_SPAN - 24 * HOUR;

/// The currency of a row with nothing priced in it: every price source orx reads is in dollars.
const UNPRICED_CURRENCY: &str = "USD";

/// The seven days up to `now`'s and what was spent in them; the plans and the chat are the
/// caller's to fill. Agent spend leaves out accounts on one of `plans`, whose cost is only
/// what the tokens would have cost at API prices, and is empty while `plans` are unknown.
pub fn seven_days(store: &Store, now: i64, plans: Option<&[PlanUsage]>) -> Result<UsageReport> {
    let mut days = Vec::new();
    let mut midnights = Vec::new();
    for offset in -6..=1 {
        let (day, midnight) = store.local_day(now, offset)?;
        days.push(day);
        midnights.push(midnight);
    }
    days.pop();
    let (from, to) = (midnights[0], midnights[7]);

    let mut agent_days: BTreeMap<(String, String), [u64; 7]> = BTreeMap::new();
    let mut unpriced_days: BTreeSet<(String, usize)> = BTreeSet::new();
    let billed = store.spent_samples(from, to)?.into_iter().filter(|sample| {
        plans.is_some_and(|plans| {
            !plans
                .iter()
                .any(|plan| plan.harness == sample.harness && plan.profile == sample.profile)
        })
    });
    for sample in billed {
        let Some(day) = days.iter().position(|day| *day == sample.day) else {
            continue;
        };
        match sample.cost {
            Some(cost) => {
                agent_days
                    .entry((sample.harness, cost.currency))
                    .or_default()[day] += cost.micros;
            }
            None if sample.usage.total().is_some_and(|total| total > 0) => {
                unpriced_days.insert((sample.harness, day));
            }
            None => {}
        }
    }
    for (harness, _) in &unpriced_days {
        if !agent_days.keys().any(|(priced, _)| priced == harness) {
            agent_days.insert((harness.clone(), UNPRICED_CURRENCY.into()), [0; 7]);
        }
    }
    let mut agents: Vec<AgentSpend> = agent_days
        .into_iter()
        .map(|((harness, currency), micros)| AgentSpend {
            unpriced: unpriced_days
                .iter()
                .filter(|(unpriced, _)| *unpriced == harness)
                .count() as u32,
            day_micros: micros.to_vec(),
            harness,
            currency,
        })
        .collect();
    agents.sort_by_key(|agent| std::cmp::Reverse(agent.day_micros.iter().sum::<u64>()));

    let mut backends: BTreeMap<(String, String), [u64; 7]> = BTreeMap::new();
    let mut unpriced: BTreeMap<String, u32> = BTreeMap::new();
    for run in store.billed_runs(&BILLED, from, None)? {
        let running = running_time(&run, now);
        let Some((start, end)) = running.or(run.ended_at.map(|end| (end, end))) else {
            continue;
        };
        if start >= to || end <= from {
            continue;
        }
        let (currency, micros) = match (&run.billed, running, &run.quote) {
            (Some(billed), ..) => (billed.currency.clone(), billed.micros),
            (None, Some(_), Some(quote)) => (quote.currency.clone(), cost(quote, end - start)),
            _ => {
                *unpriced.entry(run.backend).or_default() += 1;
                continue;
            }
        };
        let row = backends.entry((run.backend, currency)).or_default();
        for (day, spent) in row.iter_mut().enumerate() {
            *spent += share(micros, (start, end), (midnights[day], midnights[day + 1]));
        }
    }
    let mut compute: Vec<BackendSpend> = backends
        .into_iter()
        .map(|((backend, currency), micros)| BackendSpend {
            backend,
            currency,
            day_micros: micros.to_vec(),
            unpriced: 0,
        })
        .collect();
    for (backend, count) in unpriced {
        match compute.iter_mut().find(|row| row.backend == backend) {
            Some(row) => row.unpriced = count,
            None => compute.push(BackendSpend {
                backend,
                currency: UNPRICED_CURRENCY.into(),
                day_micros: vec![0; 7],
                unpriced: count,
            }),
        }
    }
    compute.sort_by_key(|row| std::cmp::Reverse(row.day_micros.iter().sum::<u64>()));

    Ok(UsageReport {
        days,
        agents,
        compute,
        ..Default::default()
    })
}

/// The runs `chat_id` launched on backends that bill, over their whole running time.
pub fn chat_compute(store: &Store, chat_id: &str, now: i64) -> Result<Option<ChatCompute>> {
    let runs = store.billed_runs(&BILLED, i64::MIN, Some(chat_id))?;
    if runs.is_empty() {
        return Ok(None);
    }
    let mut spent: BTreeMap<String, u64> = BTreeMap::new();
    let mut unpriced = 0;
    for run in &runs {
        match (&run.billed, running_time(run, now), &run.quote) {
            (Some(billed), ..) => {
                *spent.entry(billed.currency.clone()).or_default() += billed.micros
            }
            (None, Some((start, end)), Some(quote)) => {
                *spent.entry(quote.currency.clone()).or_default() += cost(quote, end - start)
            }
            (None, None, _) if !run.finished => {}
            _ => unpriced += 1,
        }
    }
    // The contract carries one currency; runs priced in another are left out of the sum.
    let largest = spent.into_iter().max_by_key(|(_, micros)| *micros);
    Ok(Some(ChatCompute {
        runs: runs.len() as u32,
        cost_micros: largest.as_ref().map_or(0, |(_, micros)| *micros),
        currency: largest.map_or_else(|| UNPRICED_CURRENCY.into(), |(currency, _)| currency),
        running: runs.iter().any(|run| !run.finished),
        unpriced,
    }))
}

/// From the payload's start to its end, or to now while it runs; None before it starts, and for
/// a run first seen after it finished, whose running time is unknown.
fn running_time(run: &BilledRun, now: i64) -> Option<(i64, i64)> {
    let start = run.started_at?;
    let end = if run.finished { run.ended_at? } else { now };
    Some((start, end.max(start)))
}

/// The part of `micros`, spent evenly over `[start, end)`, that falls in `[from, to)`; all of it
/// at `start` when the run took no time orx saw.
fn share(micros: u64, (start, end): (i64, i64), (from, to): (i64, i64)) -> u64 {
    if start == end {
        return if (from..to).contains(&start) {
            micros
        } else {
            0
        };
    }
    let overlap = (end.min(to) - start.max(from)).max(0) as u128;
    let span = (end - start) as u128;
    ((u128::from(micros) * overlap + span / 2) / span) as u64
}

/// Reads what Modal billed each finished run that had an app of its own, once Modal has
/// settled its last hour. A run whose app the report doesn't name, as when the token now reaches
/// another workspace, keeps its estimate.
pub(crate) async fn read_modal_bills(data_dir: &Path, now: i64) -> Result<()> {
    let settled = (now - BILL_SETTLE).div_euclid(HOUR) * HOUR;
    let runs: Vec<_> = Store::open_at(data_dir.to_path_buf())?
        .unbilled_runs("modal_job", now - BILL_WINDOW)?
        .into_iter()
        .filter(|run| run.ended_at < settled && run.app == Some(modal::run_app(&run.id)))
        .collect();
    let Some(since) = runs.iter().map(|run| run.created_at).min() else {
        return Ok(());
    };
    let billed = modal::billed_by_app(since.max(now - REPORT_SPAN + HOUR)).await?;
    let store = Store::open_at(data_dir.to_path_buf())?;
    for run in runs {
        let Some(&micros) = run.app.and_then(|app| billed.get(&app)) else {
            continue;
        };
        let cost = Cost {
            micros,
            currency: "USD".into(),
        };
        store.record_run_bill(&run.id, &cost)?;
    }
    Ok(())
}

/// Reads Modal's bills while `orx up` runs; a plan without billing reports keeps estimates.
pub(crate) async fn keep_modal_bills(data_dir: std::path::PathBuf) {
    loop {
        let wait = match read_modal_bills(&data_dir, crate::store::now_ms()).await {
            Ok(()) => Duration::from_secs(15 * 60),
            Err(error) => {
                eprintln!("orx up: could not read what Modal billed: {error:#}");
                Duration::from_secs(6 * 60 * 60)
            }
        };
        tokio::time::sleep(crate::config::paced(wait)).await;
    }
}

/// What `millis` of running time costs at `quote`, in micros.
pub(crate) fn cost(quote: &crate::store::Quote, millis: i64) -> u64 {
    let micros = u128::from(quote.amount_micros) * millis.max(0) as u128;
    let per = u128::from(quote.per.millis());
    ((micros + per / 2) / per) as u64
}
