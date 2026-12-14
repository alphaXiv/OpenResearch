use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::Serialize;
use serde_json::{Map, Value};

#[derive(JsonSchema)]
#[serde(untagged)]
pub enum SignalValue {
    Number(f64),
    Text(String),
}

#[derive(JsonSchema)]
pub struct Versus {
    pub d: f64,
    pub good: bool,
    pub flat: bool,
    pub mag: f64,
    pub parent: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<f64>,
}

#[derive(JsonSchema)]
#[serde(untagged)]
pub enum Binding {
    Versus(Versus),
    Value(Option<SignalValue>),
}

#[derive(JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum VersusBy {
    Step,
    Final,
}

#[derive(JsonSchema)]
pub struct Sentence {
    pub template: String,
    pub t: i64,
}

#[derive(JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Better {
    Lower,
    Higher,
}

#[derive(JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum SignalFormat {
    Duration,
    Compact,
}

#[derive(JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum SignalPick {
    Latest,
    Best,
}

#[derive(JsonSchema)]
pub struct SignalSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digits: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub better: Option<Better>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub smooth: Option<f64>,
    #[serde(rename = "as", default, skip_serializing_if = "Option::is_none")]
    pub format: Option<SignalFormat>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sign: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pick: Option<SignalPick>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vs: Option<VersusBy>,
}

#[derive(JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FlagState {
    Raised,
    Waking,
    AgentLooking,
    Waiting,
    Asking,
}

#[derive(JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum MonitorTone {
    Starting,
    Running,
    Flag,
    Done,
    Failed,
    Stopped,
    Revising,
}

#[derive(Clone, Copy, Serialize, JsonSchema)]
pub struct StageOrder {
    pub index: Option<usize>,
    pub count: Option<usize>,
    pub first: Option<usize>,
}

#[derive(Serialize, JsonSchema)]
pub struct SummaryStage<'a> {
    pub name: &'a str,
    pub done: Option<f64>,
    pub of: Option<f64>,
    pub unit: Option<&'a str>,
}

#[derive(Serialize, JsonSchema)]
pub struct Headline<'a> {
    pub name: &'a str,
    pub label: &'a str,
    #[schemars(with = "Option<SignalValue>")]
    pub value: Option<&'a Value>,
}

#[derive(Clone, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Estimate {
    pub lo_ms: Option<i64>,
    pub mid_ms: Option<i64>,
    pub hi_ms: Option<i64>,
    pub at: i64,
    pub pending: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(extend("x-nullable" = true))]
    pub past_limit_ms: Option<Option<i64>>,
    pub floor: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub untimed: Option<Vec<String>>,
}

#[derive(Serialize, JsonSchema)]
pub struct FlagSummary {
    #[schemars(with = "String")]
    pub id: Value,
    #[schemars(with = "FlagState")]
    pub state: Value,
    #[schemars(with = "Option<String>")]
    pub template: Value,
    pub text: Option<String>,
    #[schemars(with = "Option<BTreeMap<String, Binding>>")]
    pub bindings: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<i64>", extend("x-nullable" = true))]
    pub handback: Option<Value>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Setup<'a> {
    pub line: Option<&'a str>,
    pub stage: Option<&'a str>,
    pub starts_at: Option<i64>,
}

#[derive(JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum DegradedState {
    Stale,
    Rebuilding,
}

#[derive(Serialize, JsonSchema)]
pub struct SummaryAvailability {
    #[schemars(with = "DegradedState")]
    pub state: &'static str,
    pub reason: Option<String>,
}

#[derive(Serialize, JsonSchema)]
pub struct Segment {
    pub weight: f64,
    pub fill: Option<f64>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(transform = published_rev)]
pub struct RunMonitorSummary<'a> {
    #[schemars(with = "MonitorTone")]
    pub tone: &'static str,
    pub whole: Option<f64>,
    pub stage_order: StageOrder,
    pub stage: Option<SummaryStage<'a>>,
    pub headline: Option<Headline<'a>>,
    pub log_error: Option<&'a str>,
    #[schemars(with = "Option<Sentence>")]
    pub sentence: Value,
    #[schemars(with = "BTreeMap<String, Binding>")]
    pub bindings: Map<String, Value>,
    #[schemars(with = "BTreeMap<String, SignalSpec>")]
    pub signals: &'a Value,
    pub estimate: Option<Estimate>,
    pub limit_ends_at: Option<i64>,
    pub flag: Option<FlagSummary>,
    #[schemars(with = "Option<Setup<'static>>")]
    pub setup: Option<&'a Value>,
    pub generation: &'a str,
    pub as_of: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub availability: Option<SummaryAvailability>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub segments: Option<&'a [Segment]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "u64")]
    pub rev: Option<u64>,
}

fn published_rev(schema: &mut schemars::Schema) {
    if let Some(Value::Array(required)) = schema.get_mut("required") {
        required.push("rev".into());
    }
}
