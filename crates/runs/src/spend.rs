use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::time::Duration;

use crate::db::BilledRun;
use crate::db::RunsDb;
use compute::backend::Quote;
use compute::jobs::modal;
use store::Store;
use system::error::Result;
use system::usage::Cost;

#[derive(Debug, Clone, serde::Serialize, PartialEq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BackendSpend {
    pub backend: String,
    pub currency: String,
    pub day_micros: Vec<u64>,
    pub unpriced: u32,
}

#[derive(Debug, Clone, serde::Serialize, PartialEq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChatCompute {
    pub runs: u32,
    pub cost_micros: u64,
    pub currency: String,
    pub running: bool,
    pub unpriced: u32,
}

#[derive(Debug, Clone, serde::Serialize, PartialEq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentSpend {
    pub harness: agents::Harness,
    pub currency: String,
    pub day_micros: Vec<u64>,
    pub unpriced: u32,
}

pub struct Week {
    pub days: Vec<String>,
    pub agents: Vec<AgentSpend>,
    pub compute: Vec<BackendSpend>,
}

const HOUR: i64 = 3_600_000;
const BILL_SETTLE: i64 = HOUR;
const REPORT_SPAN: i64 = 7 * 24 * HOUR;
const BILL_WINDOW: i64 = REPORT_SPAN - 24 * HOUR;

const UNPRICED_CURRENCY: &str = "USD";

fn compute_days(store: &Store, now: i64, midnights: &[i64]) -> Result<Vec<BackendSpend>> {
    let (from, to) = (midnights[0], midnights[7]);
    let mut backends: BTreeMap<(String, String), [u64; 7]> = BTreeMap::new();
    let mut unpriced: BTreeMap<String, u32> = BTreeMap::new();
    for run in RunsDb(store).billed_runs::<Quote>(&compute::handle::BILLED, from, None)? {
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

    Ok(compute)
}

pub fn chat_compute(store: &Store, chat_id: &str, now: i64) -> Result<Option<ChatCompute>> {
    let runs =
        RunsDb(store).billed_runs::<Quote>(&compute::handle::BILLED, i64::MIN, Some(chat_id))?;
    if runs.is_empty() {
        return Ok(None);
    }
    let mut spent: BTreeMap<String, u64> = BTreeMap::new();
    let mut unpriced = 0;
    for run in &runs {
        match run_cost(run, now) {
            Some(Cost { currency, micros }) => *spent.entry(currency).or_default() += micros,
            None if run.finished || run.started_at.is_some() => unpriced += 1,
            None => {}
        }
    }
    let largest = spent.into_iter().max_by_key(|(_, micros)| *micros);
    Ok(Some(ChatCompute {
        runs: runs.len() as u32,
        cost_micros: largest.as_ref().map_or(0, |(_, micros)| *micros),
        currency: largest.map_or_else(|| UNPRICED_CURRENCY.into(), |(currency, _)| currency),
        running: runs.iter().any(|run| !run.finished),
        unpriced,
    }))
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ComputeSpendUsd {
    pub micros: u64,
    pub unpriced: u32,
    pub running: bool,
}

pub fn compute_spend_usd(
    store: &Store,
    chat_id: &str,
    since: i64,
    now: i64,
) -> Result<ComputeSpendUsd> {
    let mut spend = ComputeSpendUsd::default();
    for run in RunsDb(store)
        .billed_runs::<Quote>(&compute::handle::BILLED, since, Some(chat_id))?
        .into_iter()
        .filter(|run| run.created_at >= since)
    {
        if !run.finished {
            spend.running = true;
        }
        match run_cost(&run, now) {
            Some(Cost { currency, micros }) if currency == "USD" => spend.micros += micros,
            Some(_) => {}
            None if run.finished || run.started_at.is_some() => spend.unpriced += 1,
            None => {}
        }
    }
    Ok(spend)
}

pub fn live_costs(store: &Store, now: i64) -> Result<HashMap<String, Cost>> {
    Ok(RunsDb(store)
        .billed_runs::<Quote>(&compute::handle::BILLED, now, None)?
        .into_iter()
        .filter(|run| !run.finished)
        .filter_map(|run| Some((run.id.clone(), run_cost(&run, now)?)))
        .collect())
}

fn run_cost(run: &BilledRun<Quote>, now: i64) -> Option<Cost> {
    match (&run.billed, running_time(run, now), &run.quote) {
        (Some(billed), ..) => Some(Cost {
            currency: billed.currency.clone(),
            micros: billed.micros,
        }),
        (None, Some((start, end)), Some(quote)) => Some(Cost {
            currency: quote.currency.clone(),
            micros: cost(quote, end - start),
        }),
        _ => None,
    }
}

fn running_time(run: &BilledRun<Quote>, now: i64) -> Option<(i64, i64)> {
    let start = run.started_at?;
    let end = if run.finished { run.ended_at? } else { now };
    Some((start, end.max(start)))
}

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

pub async fn read_modal_bills(data_dir: &Path, now: i64) -> Result<bool> {
    let settled = (now - BILL_SETTLE).div_euclid(HOUR) * HOUR;
    let runs: Vec<_> = RunsDb(&Store::open_at(data_dir.to_path_buf())?)
        .unbilled_runs(modal::KIND, now - BILL_WINDOW)?
        .into_iter()
        .filter(|run| run.ended_at < settled && run.app == Some(modal::run_app(&run.id)))
        .collect();
    let Some(since) = runs.iter().map(|run| run.created_at).min() else {
        return Ok(false);
    };
    modal::ensure_env().await?;
    let billed = modal::billed_by_app(since.max(now - REPORT_SPAN + HOUR)).await?;
    let store = Store::open_at(data_dir.to_path_buf())?;
    let mut recorded = false;
    for run in runs {
        let Some(&micros) = run.app.and_then(|app| billed.get(&app)) else {
            continue;
        };
        let cost = Cost {
            micros,
            currency: "USD".into(),
        };
        recorded |= RunsDb(&store).record_run_bill(&run.id, &cost)?;
    }
    Ok(recorded)
}

pub async fn keep_modal_bills(data_dir: std::path::PathBuf, bus: super::bus::Bus) {
    loop {
        let wait = match read_modal_bills(&data_dir, system::now_ms()).await {
            Ok(recorded) => {
                if recorded {
                    bus.publish(super::bus::RunEvent::Spend);
                }
                Duration::from_secs(15 * 60)
            }
            Err(error) => {
                eprintln!("orx up: could not read what Modal billed: {error:#}");
                Duration::from_secs(6 * 60 * 60)
            }
        };
        tokio::time::sleep(system::clock::paced(wait)).await;
    }
}

pub fn cost(quote: &Quote, millis: i64) -> u64 {
    let micros = u128::from(quote.amount_micros) * millis.max(0) as u128;
    let per = u128::from(quote.per.millis());
    ((micros + per / 2) / per) as u64
}

pub fn seven_days(
    owners: store::Owners,
    store: &Store,
    now: i64,
    plans: Option<&[agents::usage::PlanUsage]>,
) -> Result<Week> {
    let mut days = Vec::new();
    let mut midnights = Vec::new();
    for offset in -6..=1 {
        let (day, midnight) = RunsDb(store).local_day(now, offset)?;
        days.push(day);
        midnights.push(midnight);
    }
    days.pop();
    let (from, to) = (midnights[0], midnights[7]);

    let mut agent_days: BTreeMap<(agents::Harness, String), [u64; 7]> = BTreeMap::new();
    let mut unpriced_days: BTreeSet<(agents::Harness, usize)> = BTreeSet::new();
    let billed = RunsDb(store)
        .spent_samples(owners, from, to)?
        .into_iter()
        .filter(|sample| {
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

    let compute = compute_days(store, now, &midnights)?;

    Ok(Week {
        days,
        agents,
        compute,
    })
}
