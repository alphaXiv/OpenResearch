use std::path::{Path, PathBuf};

use serde::Serialize;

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
    pub(crate) fn same_account(&self, other: &Reader) -> bool {
        match (&self.email, &other.email) {
            (Some(mine), Some(theirs)) => mine == theirs,
            _ => true,
        }
    }

    pub(crate) fn is(&self, harness: &str, profile: Option<&str>) -> bool {
        self.harness == harness && self.profile.as_deref() == profile
    }
}

pub(crate) fn provider_plan(provider: &str, plan: &str) -> String {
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
