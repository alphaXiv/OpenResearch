use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use agents::usage::PlanUsage;
use runs::db::RunsDb;
use runs::spend::{compute_days, BackendSpend, ChatCompute, UNPRICED_CURRENCY};
use store::Store;
use system::error::Result;

#[derive(Debug, Clone, Default, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UsageReport {
    #[schemars(schema_with = "system::schema::nullable::<Vec<PlanUsage>>")]
    pub plans: Option<Vec<PlanUsage>>,
    pub days: Vec<String>,
    pub agents: Vec<AgentSpend>,
    pub compute: Vec<BackendSpend>,
    pub limits: Vec<chats::commands::UsageLimit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat: Option<ChatSpend>,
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
pub struct ChatSpend {
    pub agent: Vec<system::usage::Cost>,
    #[schemars(schema_with = "system::schema::nullable::<ChatCompute>")]
    pub compute: Option<ChatCompute>,
}

pub fn seven_days(store: &Store, now: i64, plans: Option<&[PlanUsage]>) -> Result<UsageReport> {
    let mut days = Vec::new();
    let mut midnights = Vec::new();
    for offset in -6..=1 {
        let (day, midnight) = RunsDb(store).local_day(now, offset)?;
        days.push(day);
        midnights.push(midnight);
    }
    days.pop();
    let (from, to) = (midnights[0], midnights[7]);

    let mut agent_days: BTreeMap<(String, String), [u64; 7]> = BTreeMap::new();
    let mut unpriced_days: BTreeSet<(String, usize)> = BTreeSet::new();
    let billed = RunsDb(store)
        .spent_samples(from, to)?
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

    Ok(UsageReport {
        days,
        agents,
        compute,
        ..Default::default()
    })
}
