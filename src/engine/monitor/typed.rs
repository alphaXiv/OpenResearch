//! The JSON the monitor reads, as types: each key is spelled once, here, and a field holds what
//! `Value::as_str` and its kin gave. A key that is missing, or holds another type, is `None`.

use serde::de::{DeserializeOwned, Deserializer};
use serde::Deserialize;
use serde_json::{Map, Number, Value};

/// `value` as `T`. Anything but an object has no fields.
pub(super) fn read<T: DeserializeOwned + Default>(value: &Value) -> T {
    if !value.is_object() {
        return T::default();
    }
    // Every field is lenient, so an object always reads.
    T::deserialize(value).unwrap_or_default()
}

fn lax<'de, D: Deserializer<'de>, T: DeserializeOwned>(field: D) -> Result<Option<T>, D::Error> {
    Ok(serde_json::from_value(Value::deserialize(field)?).ok())
}

/// A field that is there, `null` included.
fn raw<'de, D: Deserializer<'de>>(field: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(field).map(Some)
}

fn nested<'de, D, T>(field: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned + Default,
{
    Ok(read(&Value::deserialize(field)?))
}

fn each<'de, D, T>(field: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned + Default,
{
    let items: Option<Vec<Value>> = lax(field)?;
    Ok(items.iter().flatten().map(read).collect())
}

/// A run's collection status, as `cached_status` gives it.
#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Status {
    #[serde(deserialize_with = "lax")]
    pub(super) state: Option<String>,
    #[serde(deserialize_with = "lax")]
    pub(super) reason: Option<String>,
    #[serde(deserialize_with = "lax")]
    pub(super) last_collected_at: Option<i64>,
    /// The host's clock and the laptop's at one moment.
    #[serde(deserialize_with = "lax")]
    pub(super) clock: Option<(i64, i64)>,
    #[serde(deserialize_with = "nested")]
    pub(super) sample: Sample,
    #[serde(deserialize_with = "lax")]
    pub(super) retry_at: Option<i64>,
}

#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub(super) struct Sample {
    #[serde(deserialize_with = "lax")]
    pub(super) at: Option<i64>,
    /// The generation and `rev` of the checkpoint the sample was folded into.
    #[serde(deserialize_with = "lax")]
    pub(super) checkpoint: Option<Vec<Value>>,
}

/// A run's backend as `public_backend` shows it.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Backend {
    #[serde(deserialize_with = "lax")]
    pub(super) timeout_secs: Option<i64>,
    #[serde(deserialize_with = "lax")]
    pub(super) kind: Option<String>,
}

/// A flag, stored or as a summary carries it.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Flag {
    #[serde(deserialize_with = "lax")]
    pub(super) look_id: Option<String>,
    pub(super) id: Value,
    pub(super) state: Value,
    pub(super) template: Value,
    pub(super) bindings: Value,
    pub(super) handback: Value,
}

/// What a watcher's look of a run was based on.
#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct LookBasis {
    pub(super) bindings: Value,
}

/// A compiled view.
#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct View {
    pub(super) signals: Value,
    #[serde(deserialize_with = "lax")]
    headline: Option<Vec<Value>>,
    #[serde(deserialize_with = "each")]
    pub(super) blocks: Vec<Block>,
}

impl View {
    pub(super) fn specs(&self) -> impl Iterator<Item = (&String, Spec)> {
        let signals = self.signals.as_object().into_iter().flatten();
        signals.map(|(name, spec)| (name, read(spec)))
    }

    pub(super) fn names(&self) -> impl Iterator<Item = &str> {
        let signals = self.signals.as_object().into_iter().flatten();
        signals.map(|(name, _)| name.as_str())
    }

    pub(super) fn spec(&self, name: &str) -> Spec {
        self.signals.get(name).map(read).unwrap_or_default()
    }

    pub(super) fn headline(&self) -> impl Iterator<Item = &str> {
        self.headline.iter().flatten().filter_map(Value::as_str)
    }
}

/// How a view declares one signal.
#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Spec {
    #[serde(deserialize_with = "raw")]
    pub(super) better: Option<Value>,
    #[serde(deserialize_with = "lax")]
    pub(super) scale: Option<f64>,
    #[serde(deserialize_with = "lax")]
    pub(super) digits: Option<Number>,
    #[serde(deserialize_with = "lax")]
    pub(super) vs: Option<String>,
    #[serde(deserialize_with = "lax")]
    pub(super) pick: Option<String>,
    #[serde(deserialize_with = "lax")]
    pub(super) label: Option<String>,
    #[serde(deserialize_with = "lax")]
    pub(super) unit: Option<String>,
    /// The word for each raw value.
    pub(super) labels: Value,
    #[serde(rename = "as", deserialize_with = "lax")]
    pub(super) shown_as: Option<String>,
    #[serde(deserialize_with = "lax")]
    pub(super) sign: Option<bool>,
}

impl Spec {
    pub(super) fn lower_is_better(&self) -> bool {
        self.better.as_ref().and_then(Value::as_str) == Some("lower")
    }

    pub(super) fn percent(&self) -> bool {
        self.unit.as_deref() == Some("%")
    }
}

/// One block of a view.
#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Block {
    #[serde(deserialize_with = "raw")]
    pub(super) table: Option<Value>,
    #[serde(deserialize_with = "raw")]
    pub(super) from: Option<Value>,
    #[serde(deserialize_with = "lax")]
    pub(super) cells: Option<String>,
    #[serde(deserialize_with = "lax")]
    pub(super) bars: Option<String>,
    #[serde(deserialize_with = "lax")]
    pub(super) by: Option<String>,
    #[serde(deserialize_with = "lax")]
    pub(super) ghost: Option<String>,
    #[serde(deserialize_with = "lax")]
    pub(super) chart: Option<Vec<Value>>,
    #[serde(deserialize_with = "each")]
    pub(super) series: Vec<Series>,
    #[serde(deserialize_with = "lax")]
    pub(super) stats: Option<Vec<Value>>,
    #[serde(deserialize_with = "lax")]
    pub(super) phase: Option<String>,
    #[serde(deserialize_with = "raw")]
    pub(super) vs: Option<Value>,
}

impl Block {
    /// The table the block draws its rows from.
    pub(super) fn rows(&self) -> Option<&str> {
        let table = self.table.as_ref().and_then(Value::as_str);
        let from = self.from.as_ref().and_then(Value::as_str);
        table.or(from).or(self.cells.as_deref())
    }

    pub(super) fn ghosts_parent(&self) -> bool {
        self.ghost.as_deref() == Some("parent")
    }

    pub(super) fn chart(&self) -> impl Iterator<Item = &str> {
        self.chart.iter().flatten().filter_map(Value::as_str)
    }

    pub(super) fn stats(&self) -> impl Iterator<Item = &str> {
        self.stats.iter().flatten().filter_map(Value::as_str)
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Series {
    #[serde(deserialize_with = "lax")]
    pub(super) y: Option<String>,
}

/// Where a run's view comes from.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct ViewFrom {
    #[serde(deserialize_with = "lax")]
    pub(super) is_default: Option<bool>,
}

/// One signal beside its parent's.
#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Compared {
    #[serde(deserialize_with = "lax")]
    pub(super) parent: Option<f64>,
    #[serde(deserialize_with = "lax")]
    pub(super) step: Option<f64>,
    #[serde(deserialize_with = "lax")]
    pub(super) flat: Option<bool>,
    #[serde(deserialize_with = "lax")]
    pub(super) mag: Option<f64>,
    #[serde(deserialize_with = "lax")]
    pub(super) good: Option<bool>,
}

/// What the watcher said of a run.
#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Watch {
    #[serde(deserialize_with = "lax")]
    pub(super) counts: Option<Map<String, Value>>,
    pub(super) sentence: Value,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Sentence {
    #[serde(deserialize_with = "lax")]
    pub(super) look_id: Option<String>,
    #[serde(deserialize_with = "lax")]
    pub(super) setup: Option<bool>,
}

/// An experiment's run monitor settings.
#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Settings {
    pub(super) brief: Value,
}

/// A run's stored monitor state.
#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct MonitorState {
    pub(super) published: Value,
}

/// The pointer `Published::json` stores.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct StoredPublished {
    pub(super) summary: Value,
    #[serde(deserialize_with = "lax")]
    pub(super) phase: Option<String>,
    #[serde(deserialize_with = "lax")]
    pub(super) fold_rev: Option<u64>,
    #[serde(deserialize_with = "lax")]
    pub(super) series_rev: Option<u64>,
    #[serde(deserialize_with = "lax")]
    pub(super) hash: Option<String>,
}

/// What is read back of a summary.
#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Summary {
    #[serde(deserialize_with = "lax")]
    pub(super) generation: Option<String>,
    #[serde(deserialize_with = "lax")]
    pub(super) rev: Option<u64>,
    #[serde(deserialize_with = "lax")]
    pub(super) tone: Option<String>,
    pub(super) flag: Value,
    #[serde(deserialize_with = "lax")]
    pub(super) bindings: Option<Map<String, Value>>,
    pub(super) whole: Value,
}

/// The parts of a monitor's body read back from it. Borrowed: its rows and its parent's series
/// are too large to copy.
pub(super) struct Body<'a> {
    pub(super) view: &'a Value,
    pub(super) parent: &'a Value,
    pub(super) rows: &'a Value,
    pub(super) media: Option<&'a Value>,
    pub(super) availability: &'a Value,
    pub(super) series: &'a Value,
    pub(super) run_id: &'a Value,
    pub(super) rev: &'a Value,
    pub(super) generation: &'a Value,
    pub(super) series_rev: &'a Value,
}

impl<'a> Body<'a> {
    pub(super) fn of(body: &'a Value) -> Self {
        let part = |key| body.get(key).unwrap_or(&Value::Null);
        Self {
            view: part("view"),
            parent: part("parent"),
            rows: part("rows"),
            media: body.get("media"),
            availability: part("availability"),
            series: part("series"),
            run_id: part("runId"),
            rev: part("rev"),
            generation: part("generation"),
            series_rev: part("seriesRev"),
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Availability {
    #[serde(deserialize_with = "lax")]
    pub(super) state: Option<String>,
}

/// The parent's run in a monitor's body.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Parent {
    #[serde(deserialize_with = "lax")]
    pub(super) run_id: Option<String>,
}

/// The stage a summary says the run is in.
#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Stage {
    #[serde(deserialize_with = "lax")]
    pub(super) name: Option<String>,
    #[serde(deserialize_with = "lax")]
    pub(super) unit: Option<String>,
    #[serde(deserialize_with = "lax")]
    pub(super) done: Option<f64>,
    #[serde(deserialize_with = "lax")]
    pub(super) of: Option<f64>,
}

/// One stage of a plan as the monitor lists it.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct PlanStage {
    #[serde(deserialize_with = "lax")]
    pub(super) name: Option<String>,
    #[serde(deserialize_with = "lax")]
    pub(super) planned: Option<bool>,
    #[serde(deserialize_with = "lax")]
    pub(super) skipped: Option<bool>,
    #[serde(deserialize_with = "lax")]
    pub(super) started_at: Option<i64>,
    #[serde(deserialize_with = "lax")]
    pub(super) ended_at: Option<i64>,
    #[serde(deserialize_with = "lax")]
    pub(super) prior_ms: Option<i64>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Estimate {
    #[serde(deserialize_with = "lax")]
    pub(super) pending: Option<bool>,
    #[serde(deserialize_with = "lax")]
    pub(super) at: Option<i64>,
    #[serde(deserialize_with = "lax")]
    pub(super) lo_ms: Option<i64>,
    #[serde(deserialize_with = "lax")]
    pub(super) mid_ms: Option<i64>,
    #[serde(deserialize_with = "lax")]
    pub(super) hi_ms: Option<i64>,
    #[serde(deserialize_with = "lax")]
    pub(super) past_limit_ms: Option<i64>,
    #[serde(deserialize_with = "lax")]
    pub(super) floor: Option<bool>,
    /// The stages no earlier run timed.
    #[serde(deserialize_with = "lax")]
    pub(super) untimed: Option<Vec<Value>>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Pace {
    #[serde(deserialize_with = "lax")]
    pub(super) than: Option<String>,
    #[serde(deserialize_with = "lax")]
    pub(super) times: Option<f64>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Setup {
    #[serde(deserialize_with = "lax")]
    pub(super) stage: Option<String>,
    #[serde(deserialize_with = "lax")]
    pub(super) line: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Cost {
    #[serde(deserialize_with = "lax")]
    pub(super) so_far: Option<f64>,
    #[serde(deserialize_with = "lax")]
    pub(super) projected: Option<f64>,
}

/// Where a plan counts work the run reports only as rows.
#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Disagrees {
    #[serde(deserialize_with = "lax")]
    pub(super) unit: Option<String>,
    pub(super) of: Value,
    #[serde(deserialize_with = "lax")]
    pub(super) stage: Option<String>,
    pub(super) rows: Value,
    #[serde(deserialize_with = "lax")]
    pub(super) table: Option<String>,
}

/// The rule that stopped a run.
#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct StopRule {
    #[serde(deserialize_with = "lax")]
    pub(super) name: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_field_reads_as_indexing_did() {
        let status: Status = read(&json!({
            "state": "cached", "reason": 7, "lastCollectedAt": 5.5, "clock": [1, 2],
            "sample": {"at": 3, "checkpoint": ["g1", 4]}, "unknown": true,
        }));
        assert_eq!(status.state.as_deref(), Some("cached"));
        assert_eq!(status.reason, None);
        assert_eq!(status.last_collected_at, None);
        assert_eq!(status.clock, Some((1, 2)));
        assert_eq!(status.sample.at, Some(3));

        let malformed: Status = read(&json!({"state": "stale", "sample": "none", "clock": [1]}));
        assert_eq!(malformed.state.as_deref(), Some("stale"));
        assert_eq!(malformed.sample.at, None);
        assert_eq!(malformed.clock, None);

        assert!(read::<Status>(&json!(["cached"])).state.is_none());
        assert!(read::<Status>(&Value::Null).state.is_none());
    }

    #[test]
    fn a_null_field_is_there() {
        let block: Block = read(&json!({"from": null, "series": [{"y": "loss"}, 3]}));
        assert_eq!(block.from, Some(Value::Null));
        assert_eq!(block.table, None);
        assert_eq!(block.series[0].y.as_deref(), Some("loss"));
        assert_eq!(block.series[1].y, None);
    }
}
