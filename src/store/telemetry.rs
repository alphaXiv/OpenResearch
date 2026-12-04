use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Jsonb, Nullable, Text};
use diesel::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::schema::{
    chat_sessions, chat_turns, chat_usage_executions, chat_usage_samples,
    native_invocation_identities, native_usage_baselines, native_usage_totals, runs,
    telemetry_pending_events,
};
use super::*;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InvocationIdentity {
    pub harness: String,
    pub model: String,
    pub provider: Option<String>,
}

fn valid_model_label(label: &str) -> bool {
    let trimmed = label.trim();
    let lower = trimmed.to_ascii_lowercase();
    !trimmed.is_empty()
        && trimmed.encode_utf16().count() <= 256
        && !label.chars().any(|c| c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'))
        && !trimmed.contains('\\')
        && !lower.starts_with("arn:")
        && !lower.contains("//")
        && !lower.starts_with("file:")
        && ![":file:", "=file:", "@file:"]
            .iter()
            .any(|prefix| lower.contains(prefix))
        && !trimmed.split(|c: char| c.is_whitespace() || [':', '=', '@', '('].contains(&c)).any(|part| {
            part.starts_with(['/', '\\', '~'])
                || part.starts_with("./")
                || part.starts_with("../")
                || part.starts_with(".\\")
                || part.starts_with("..\\")
        })
}

impl InvocationIdentity {
    pub fn validate(&self) -> Result<()> {
        if !["claude-code", "codex", "opencode", "cursor", "antigravity"]
            .contains(&self.harness.as_str())
        {
            return Err(anyhow!("Invalid invoking harness"));
        }
        for label in std::iter::once(self.model.as_str()).chain(self.provider.as_deref()) {
            if !valid_model_label(label) {
                return Err(anyhow!("Invalid invoking model/provider"));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TokenUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Cost {
    pub micros: u64,
    pub currency: String,
}

impl Cost {
    pub fn of(amount: f64, currency: &str) -> Option<Self> {
        let currency = currency.trim().to_ascii_uppercase();
        (amount.is_finite() && amount >= 0.0 && !currency.is_empty()).then(|| Self {
            micros: (amount * 1e6).round() as u64,
            currency,
        })
    }

    fn since(&self, earlier: &Cost) -> Option<Cost> {
        (self.currency == earlier.currency)
            .then(|| self.micros.checked_sub(earlier.micros))
            .flatten()
            .map(|micros| Cost {
                micros,
                currency: self.currency.clone(),
            })
    }
}

pub(crate) enum SampleCost<'a> {
    Reported(&'a Cost),
    Unreported { one_request: bool },
}

/// A chat's cost per currency: its turns' samples, then those of Codex sub-agents that outlived
/// their turn under a `codex-late:<chat>:` turn of their own. Each arm reaches the samples
/// through an index; an OR across both would scan the whole ledger.
const CHAT_COST: &str = "SELECT cost_currency, SUM(cost_micros) AS micros FROM (
         SELECT s.cost_currency, s.cost_micros FROM chat_turns t
         JOIN chat_usage_executions u ON u.turn_id = t.id
         JOIN chat_usage_samples s ON s.execution_id = u.execution_id
         WHERE t.session_id = ?1
         UNION ALL
         SELECT s.cost_currency, s.cost_micros FROM chat_usage_executions u
         JOIN chat_usage_samples s ON s.execution_id = u.execution_id
         WHERE u.turn_id >= ?2 AND u.turn_id < ?3
     )
     WHERE cost_micros IS NOT NULL
     GROUP BY cost_currency ORDER BY SUM(cost_micros) DESC";

fn reports_own_cost(harness: &str) -> bool {
    matches!(harness, "claude-code" | "opencode") || harness.starts_with("acp:")
}

#[derive(Serialize, Deserialize)]
struct NativeTotal {
    #[serde(flatten)]
    usage: TokenUsage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cost: Option<Cost>,
}

#[derive(Serialize, Deserialize)]
struct AcpCostBaseline {
    execution: String,
    total: Cost,
    before: Option<Cost>,
}

#[derive(Serialize, Deserialize)]
struct CumulativeBaseline {
    usage: TokenUsage,
    generation: u64,
}

impl TokenUsage {
    pub fn validate(&self) -> Result<()> {
        const MAX: u64 = 9_007_199_254_740_991;
        let counters = [
            self.input_tokens,
            self.output_tokens,
            self.cache_read_tokens,
            self.cache_write_tokens,
            self.reasoning_tokens,
        ];
        if counters.into_iter().flatten().any(|value| value > MAX)
            || self.total().is_some_and(|total| total > MAX)
            || self.input_tokens.is_some_and(|input| {
                self.cache_read_tokens.unwrap_or(0) + self.cache_write_tokens.unwrap_or(0) > input
            })
            || self
                .output_tokens
                .is_some_and(|output| self.reasoning_tokens.unwrap_or(0) > output)
        {
            return Err(anyhow!("Invalid native token counters"));
        }
        Ok(())
    }

    pub fn total(&self) -> Option<u64> {
        self.input_tokens?.checked_add(self.output_tokens?)
    }
}

fn chat_attribution(
    harness: &str,
    model: Option<&str>,
    sampled: bool,
    delivery: Option<&str>,
) -> (&'static str, Option<&'static str>) {
    match model {
        Some("<synthetic>") if harness == "claude-code" => ("unresolved", Some("synthetic_model")),
        Some(model) if harness == "cursor" && model.eq_ignore_ascii_case("auto") => {
            ("auto_routing", None)
        }
        Some(_) => ("exact", None),
        None if sampled => ("unresolved", Some("identity_not_reported")),
        None if matches!(delivery, Some("not_sent" | "rejected")) => ("not_executed", None),
        None => ("unresolved", Some("no_usage_reported")),
    }
}

#[derive(QueryableByName)]
struct SampleRest {
    #[diesel(sql_type = Text)]
    rest: String,
}

#[derive(QueryableByName)]
struct TerminalTurn {
    #[diesel(sql_type = Text)]
    id: String,
    #[diesel(sql_type = Text)]
    state: String,
}

#[derive(QueryableByName)]
struct UsageTurn {
    #[diesel(sql_type = Text)]
    turn_id: String,
}

#[derive(QueryableByName)]
struct ExecutionSample {
    #[diesel(sql_type = Nullable<Text>)]
    model: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    provider: Option<String>,
    #[diesel(sql_type = Jsonb)]
    usage_json: Value,
    #[diesel(sql_type = Bool)]
    complete: bool,
    #[diesel(sql_type = Nullable<Jsonb>)]
    identity_json: Option<Value>,
}

#[derive(QueryableByName)]
struct PendingEvent {
    #[diesel(sql_type = Text)]
    event_id: String,
    #[diesel(sql_type = Jsonb)]
    payload_json: Value,
}

#[derive(QueryableByName)]
struct CurrencyCost {
    #[diesel(sql_type = Text)]
    cost_currency: String,
    #[diesel(sql_type = BigInt)]
    micros: i64,
}

#[derive(QueryableByName)]
struct ReportedModel {
    #[diesel(sql_type = Text)]
    harness: String,
    #[diesel(sql_type = Text)]
    model: String,
}

impl Store {
    pub(crate) fn native_invocation_identity(
        &self,
        harness: &str,
        call_id: &str,
    ) -> Result<Option<InvocationIdentity>> {
        let json: Option<Value> = native_invocation_identities::table
            .filter(native_invocation_identities::harness.eq(harness))
            .filter(native_invocation_identities::call_id.eq(call_id))
            .select(native_invocation_identities::identity_json)
            .first(&mut *self.conn())
            .optional()?;
        json.map(|json| serde_json::from_value(json).map_err(Into::into))
            .transpose()
    }

    pub(crate) fn chat_invocation_models(
        &self,
        harness: &str,
        session_id: &str,
        since: i64,
    ) -> Result<Vec<String>> {
        let rows: Vec<Value> = native_invocation_identities::table
            .filter(native_invocation_identities::harness.eq(harness))
            .filter(native_invocation_identities::session_id.eq(session_id))
            .filter(native_invocation_identities::created_at.ge(since))
            .select(native_invocation_identities::identity_json)
            .load(&mut *self.conn())?;
        let mut models = std::collections::BTreeSet::new();
        for json in rows {
            models.insert(serde_json::from_value::<InvocationIdentity>(json)?.model);
        }
        Ok(models.into_iter().collect())
    }

    pub(crate) fn record_native_invocation(
        &self,
        call_id: &str,
        identity: &InvocationIdentity,
        session_id: Option<&str>,
    ) -> Result<()> {
        identity.validate()?;
        let tx = self.begin_immediate()?;
        let owner: Option<String> = match session_id {
            Some(session_id) => chat_sessions::table
                .filter(chat_sessions::harness.eq(&identity.harness))
                .filter(
                    chat_sessions::id
                        .eq(session_id)
                        .or(chat_sessions::native_session_id.eq(session_id)),
                )
                .select(chat_sessions::id)
                .first(&mut *self.conn())
                .optional()?,
            None => None,
        };
        self.prune_unowned_invocations()?;
        diesel::insert_into(native_invocation_identities::table)
            .values((
                native_invocation_identities::harness.eq(&identity.harness),
                native_invocation_identities::call_id.eq(call_id),
                native_invocation_identities::identity_json.eq(serde_json::to_value(identity)?),
                native_invocation_identities::session_id.eq(owner),
                native_invocation_identities::created_at.eq(now_ms()),
            ))
            .on_conflict((
                native_invocation_identities::harness,
                native_invocation_identities::call_id,
            ))
            .do_nothing()
            .execute(&mut *self.conn())?;
        if self
            .native_invocation_identity(&identity.harness, call_id)?
            .as_ref()
            != Some(identity)
        {
            return Err(anyhow!("Native tool identity changed after capture"));
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn record_native_reroute(
        &self,
        call_id: &str,
        identity: &InvocationIdentity,
    ) -> Result<()> {
        identity.validate()?;
        self.prune_unowned_invocations()?;
        let json = serde_json::to_value(identity)?;
        diesel::insert_into(native_invocation_identities::table)
            .values((
                native_invocation_identities::harness.eq(&identity.harness),
                native_invocation_identities::call_id.eq(call_id),
                native_invocation_identities::identity_json.eq(&json),
                native_invocation_identities::session_id.eq(None::<String>),
                native_invocation_identities::created_at.eq(now_ms()),
            ))
            .on_conflict((
                native_invocation_identities::harness,
                native_invocation_identities::call_id,
            ))
            .do_update()
            .set(native_invocation_identities::identity_json.eq(&json))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    fn prune_unowned_invocations(&self) -> Result<()> {
        diesel::delete(
            native_invocation_identities::table
                .filter(native_invocation_identities::session_id.is_null())
                .filter(
                    native_invocation_identities::created_at.lt(now_ms() - 7 * 24 * 60 * 60 * 1000),
                ),
        )
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub(crate) fn reserve_run_telemetry(
        &self,
        run_id: &str,
        identity: Option<&InvocationIdentity>,
        report: Option<&(String, Value)>,
    ) -> Result<()> {
        diesel::update(
            runs::table
                .filter(runs::id.eq(run_id))
                .filter(runs::telemetry_identity.is_null())
                .filter(runs::telemetry_report.is_null()),
        )
        .set((
            runs::telemetry_identity.eq(identity.map(serde_json::to_value).transpose()?),
            runs::telemetry_report.eq(report.map(|(_, payload)| payload)),
        ))
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub(super) fn stage_run_terminal(&self, run_id: &str, status: RunStatus) -> Result<()> {
        let report: Option<Value> = runs::table
            .filter(runs::id.eq(run_id))
            .select(runs::telemetry_report)
            .first::<Option<Value>>(&mut *self.conn())
            .optional()?
            .flatten();
        if let Some(mut payload) = report {
            payload["events"][0]["properties"]["status"] = serde_json::json!(status.as_str());
            payload["events"][0]["occurredAt"] =
                serde_json::json!(crate::telemetry::iso8601_utc(now_ms()));
            let id = payload["events"][0]["eventId"]
                .as_str()
                .ok_or_else(|| anyhow!("Missing run telemetry event ID"))?
                .to_string();
            self.stage_telemetry(&id, &payload)?;
        }
        Ok(())
    }

    fn cumulative_baseline(
        &self,
        harness: &str,
        native_scope: &str,
        native_turn: &str,
    ) -> Result<Option<CumulativeBaseline>> {
        let shared: Option<Value> = native_usage_baselines::table
            .filter(native_usage_baselines::execution_id.eq(harness))
            .filter(
                native_usage_baselines::prefix
                    .eq(format!("cumulative:{native_scope}:{native_turn}")),
            )
            .select(native_usage_baselines::totals_json)
            .first::<Option<Value>>(&mut *self.conn())
            .optional()?
            .flatten();
        if let Some(json) = shared {
            return Ok(Some(serde_json::from_value(json)?));
        }
        let ids = format!("{native_scope}:{native_turn}:");
        let rows = diesel::sql_query(
            "SELECT substr(sample_id, length(?2) + 1) AS rest FROM chat_usage_samples WHERE harness = ?1 AND substr(sample_id, 1, length(?2)) = ?2",
        )
        .bind::<Text, _>(harness)
        .bind::<Text, _>(ids)
        .load::<SampleRest>(&mut *self.conn())?;
        let mut latest: Option<CumulativeBaseline> = None;
        for row in rows {
            let Some((generation, total)) = row.rest.split_once(':') else {
                continue;
            };
            let recorded = CumulativeBaseline {
                generation: generation.parse()?,
                usage: serde_json::from_str(total)?,
            };
            if latest.as_ref().is_none_or(|latest| {
                (recorded.generation, recorded.usage.total())
                    > (latest.generation, latest.usage.total())
            }) {
                latest = Some(recorded);
            }
        }
        Ok(latest)
    }

    pub(crate) fn cumulative_counted(
        &self,
        harness: &str,
        native_scope: &str,
        native_turn: &str,
        total: &TokenUsage,
    ) -> Result<bool> {
        Ok(self
            .cumulative_baseline(harness, native_scope, native_turn)?
            .is_some_and(|baseline| &baseline.usage == total))
    }

    fn mark_sample_complete(
        &self,
        execution_id: &str,
        sample_id: &str,
        complete: bool,
    ) -> Result<()> {
        diesel::update(
            chat_usage_samples::table
                .filter(chat_usage_samples::execution_id.eq(execution_id))
                .filter(chat_usage_samples::sample_id.eq(sample_id)),
        )
        .set(chat_usage_samples::complete.eq(complete))
        .execute(&mut *self.conn())?;
        Ok(())
    }

    fn save_native_baseline(&self, execution_id: &str, prefix: &str, totals: &Value) -> Result<()> {
        diesel::insert_into(native_usage_baselines::table)
            .values((
                native_usage_baselines::execution_id.eq(execution_id),
                native_usage_baselines::prefix.eq(prefix),
                native_usage_baselines::totals_json.eq(totals),
            ))
            .on_conflict((
                native_usage_baselines::execution_id,
                native_usage_baselines::prefix,
            ))
            .do_update()
            .set(native_usage_baselines::totals_json.eq(totals))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    fn usage_execution_active(&self, execution_id: &str) -> Result<bool> {
        Ok(diesel::select(diesel::dsl::exists(
            chat_usage_executions::table
                .filter(chat_usage_executions::execution_id.eq(execution_id))
                .filter(chat_usage_executions::outcome.is_null()),
        ))
        .get_result(&mut *self.conn())?)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn record_cumulative_usage(
        &self,
        execution_id: &str,
        harness: &str,
        native_scope: &str,
        native_turn: &str,
        model: Option<&str>,
        total: &TokenUsage,
        last: &TokenUsage,
    ) -> Result<()> {
        total.validate()?;
        last.validate()?;
        let prefix = format!("cumulative:{native_scope}:{native_turn}");
        let tx = self.begin()?;
        let previous = self.cumulative_baseline(harness, native_scope, native_turn)?;
        if previous
            .as_ref()
            .is_some_and(|previous| &previous.usage == total)
        {
            return Ok(());
        }
        let delta = if let Some(previous) = &previous {
            TokenUsage {
                input_tokens: total
                    .input_tokens
                    .and_then(|n| n.checked_sub(previous.usage.input_tokens?)),
                output_tokens: total
                    .output_tokens
                    .and_then(|n| n.checked_sub(previous.usage.output_tokens?)),
                cache_read_tokens: total
                    .cache_read_tokens
                    .and_then(|n| n.checked_sub(previous.usage.cache_read_tokens?)),
                cache_write_tokens: total
                    .cache_write_tokens
                    .and_then(|n| n.checked_sub(previous.usage.cache_write_tokens?)),
                reasoning_tokens: total
                    .reasoning_tokens
                    .and_then(|n| n.checked_sub(previous.usage.reasoning_tokens?)),
            }
        } else {
            last.clone()
        };
        let reset =
            previous.is_some() && (delta.input_tokens.is_none() || delta.output_tokens.is_none());
        let generation =
            previous.as_ref().map_or(0, |previous| previous.generation) + u64::from(reset);
        if !reset {
            let sample_id = format!(
                "{native_scope}:{native_turn}:{generation}:{}",
                serde_json::to_string(total)?
            );
            let one_request = delta == *last;
            self.record_usage_sample(
                execution_id,
                &sample_id,
                harness,
                model,
                None,
                &delta,
                SampleCost::Unreported { one_request },
            )?;
            self.mark_sample_complete(
                execution_id,
                &sample_id,
                delta.input_tokens.is_some() && delta.output_tokens.is_some(),
            )?;
        }
        let baseline = CumulativeBaseline {
            usage: total.clone(),
            generation,
        };
        self.save_native_baseline(harness, &prefix, &serde_json::to_value(&baseline)?)?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn begin_native_usage_attempt(
        &self,
        execution_id: &str,
        prefix: &str,
        harness: &str,
        native_scope: Option<&str>,
    ) -> Result<()> {
        let baseline: Option<Value> = if let Some(scope) = native_scope {
            native_usage_totals::table
                .filter(native_usage_totals::harness.eq(harness))
                .filter(native_usage_totals::native_scope.eq(scope))
                .select(native_usage_totals::totals_json)
                .first(&mut *self.conn())
                .optional()?
        } else {
            Some(serde_json::json!({}))
        };
        diesel::insert_into(native_usage_baselines::table)
            .values((
                native_usage_baselines::execution_id.eq(execution_id),
                native_usage_baselines::prefix.eq(prefix),
                native_usage_baselines::totals_json.eq(baseline),
            ))
            .on_conflict((
                native_usage_baselines::execution_id,
                native_usage_baselines::prefix,
            ))
            .do_nothing()
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub(crate) fn replace_native_usage_aggregate(
        &self,
        execution_id: &str,
        prefix: &str,
        harness: &str,
        native_scope: &str,
        samples: &[(String, Option<String>, TokenUsage, Option<Cost>)],
    ) -> Result<()> {
        for (_, _, usage, _) in samples {
            usage.validate()?;
        }
        let tx = self.begin()?;
        let active = self.usage_execution_active(execution_id)?;
        let baseline: Option<Value> = native_usage_baselines::table
            .filter(native_usage_baselines::execution_id.eq(execution_id))
            .filter(native_usage_baselines::prefix.eq(prefix))
            .select(native_usage_baselines::totals_json)
            .first::<Option<Value>>(&mut *self.conn())
            .optional()?
            .flatten();
        let totals: std::collections::BTreeMap<_, _> = samples
            .iter()
            .map(|(model, _, usage, cost)| {
                (
                    model,
                    NativeTotal {
                        usage: usage.clone(),
                        cost: cost.clone(),
                    },
                )
            })
            .collect();
        if active && !samples.is_empty() {
            if let Some(baseline) = baseline {
                let mut baseline: std::collections::BTreeMap<String, NativeTotal> =
                    serde_json::from_value(baseline)?;
                let reset = samples.iter().any(|(model, _, usage, _)| {
                    baseline.get(model).map(|total| &total.usage).is_some_and(|previous| {
                        matches!((usage.input_tokens, previous.input_tokens), (Some(now), Some(before)) if now < before)
                            || matches!((usage.output_tokens, previous.output_tokens), (Some(now), Some(before)) if now < before)
                    })
                });
                if reset {
                    baseline.clear();
                    diesel::update(
                        native_usage_baselines::table
                            .filter(native_usage_baselines::execution_id.eq(execution_id))
                            .filter(native_usage_baselines::prefix.eq(prefix)),
                    )
                    .set(native_usage_baselines::totals_json.eq(serde_json::json!({})))
                    .execute(&mut *self.conn())?;
                }
                let models: Vec<_> = samples.iter().map(|(model, _, _, _)| model).collect();
                diesel::sql_query("DELETE FROM chat_usage_samples WHERE execution_id = ?1 AND substr(sample_id, 1, length(?2)) = ?2 AND (model IS NULL OR model IN (SELECT value FROM json_each(?3)))")
                    .bind::<Text, _>(execution_id)
                    .bind::<Text, _>(prefix)
                    .bind::<Text, _>(serde_json::to_string(&models)?)
                    .execute(&mut *self.conn())?;
                diesel::sql_query("UPDATE chat_usage_samples SET usage_json = jsonb(?3), complete = 0, cost_micros = NULL, cost_currency = NULL WHERE execution_id = ?1 AND substr(sample_id, 1, length(?2)) = ?2")
                    .bind::<Text, _>(execution_id)
                    .bind::<Text, _>(prefix)
                    .bind::<Text, _>(serde_json::to_string(&TokenUsage::default())?)
                    .execute(&mut *self.conn())?;
                for (model, provider, usage, cost) in samples {
                    let zero = NativeTotal {
                        usage: TokenUsage {
                            input_tokens: Some(0),
                            output_tokens: Some(0),
                            cache_read_tokens: Some(0),
                            cache_write_tokens: Some(0),
                            reasoning_tokens: Some(0),
                        },
                        cost: cost.as_ref().map(|cost| Cost {
                            micros: 0,
                            currency: cost.currency.clone(),
                        }),
                    };
                    let previous = baseline.get(model).unwrap_or(&zero);
                    let cost = cost
                        .as_ref()
                        .zip(previous.cost.as_ref())
                        .and_then(|(now, before)| now.since(before));
                    let previous = &previous.usage;
                    if usage == previous {
                        continue;
                    }
                    let delta = TokenUsage {
                        input_tokens: usage
                            .input_tokens
                            .and_then(|n| n.checked_sub(previous.input_tokens?)),
                        output_tokens: usage
                            .output_tokens
                            .and_then(|n| n.checked_sub(previous.output_tokens?)),
                        cache_read_tokens: usage
                            .cache_read_tokens
                            .and_then(|n| n.checked_sub(previous.cache_read_tokens?)),
                        cache_write_tokens: usage
                            .cache_write_tokens
                            .and_then(|n| n.checked_sub(previous.cache_write_tokens?)),
                        reasoning_tokens: usage
                            .reasoning_tokens
                            .and_then(|n| n.checked_sub(previous.reasoning_tokens?)),
                    };
                    let sample_id = format!("{prefix}aggregate:{model}");
                    self.record_usage_sample(
                        execution_id,
                        &sample_id,
                        harness,
                        Some(model),
                        provider.as_deref(),
                        &delta,
                        match &cost {
                            Some(cost) => SampleCost::Reported(cost),
                            None => SampleCost::Unreported { one_request: false },
                        },
                    )?;
                    self.mark_sample_complete(
                        execution_id,
                        &sample_id,
                        delta.input_tokens.is_some() && delta.output_tokens.is_some(),
                    )?;
                }
            }
            let totals = serde_json::to_value(&totals)?;
            diesel::insert_into(native_usage_totals::table)
                .values((
                    native_usage_totals::harness.eq(harness),
                    native_usage_totals::native_scope.eq(native_scope),
                    native_usage_totals::totals_json.eq(&totals),
                ))
                .on_conflict((
                    native_usage_totals::harness,
                    native_usage_totals::native_scope,
                ))
                .do_update()
                .set(native_usage_totals::totals_json.eq(&totals))
                .execute(&mut *self.conn())?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn begin_usage_execution(
        &self,
        execution_id: &str,
        turn_id: &str,
        harness: &str,
    ) -> Result<()> {
        diesel::insert_into(chat_usage_executions::table)
            .values((
                chat_usage_executions::execution_id.eq(execution_id),
                chat_usage_executions::turn_id.eq(turn_id),
                chat_usage_executions::harness.eq(harness),
                chat_usage_executions::report_id.eq(uuid::Uuid::new_v4().to_string()),
                chat_usage_executions::suppressed
                    .eq(!crate::telemetry::accounting_reports_enabled()),
            ))
            .on_conflict(chat_usage_executions::execution_id)
            .do_nothing()
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub(crate) fn recover_terminal_usage(&self, held: &[String]) -> Result<()> {
        let leased = serde_json::to_string(&self.leased_chats(held)?)?;
        let rows = diesel::sql_query("SELECT DISTINCT t.id, t.state FROM chat_usage_executions u JOIN chat_turns t ON t.id = u.turn_id WHERE u.outcome IS NULL AND t.state IN ('completed', 'failed', 'interrupted') AND t.session_id NOT IN (SELECT value FROM json_each(?1))")
            .bind::<Text, _>(leased)
            .load::<TerminalTurn>(&mut *self.conn())?;
        for turn in rows {
            self.finalize_turn_usage(
                &turn.id,
                match turn.state.as_str() {
                    "completed" => "done",
                    "interrupted" => "cancelled",
                    _ => "failed",
                },
            )?;
        }
        Ok(())
    }

    pub(crate) fn finalize_usage_turns(&self, turn_prefix: &str, outcome: &str) -> Result<()> {
        let turns = diesel::sql_query("SELECT DISTINCT turn_id FROM chat_usage_executions WHERE outcome IS NULL AND substr(turn_id, 1, length(?1)) = ?1")
            .bind::<Text, _>(turn_prefix)
            .load::<UsageTurn>(&mut *self.conn())?;
        for turn in turns {
            self.finalize_turn_usage(&turn.turn_id, outcome)?;
        }
        Ok(())
    }

    pub(crate) fn finalize_turn_usage(&self, turn_id: &str, outcome: &str) -> Result<()> {
        let rows: Vec<(String, String, String, bool)> = chat_usage_executions::table
            .filter(chat_usage_executions::turn_id.eq(turn_id))
            .filter(chat_usage_executions::outcome.is_null())
            .select((
                chat_usage_executions::execution_id,
                chat_usage_executions::harness,
                chat_usage_executions::report_id,
                chat_usage_executions::suppressed,
            ))
            .load(&mut *self.conn())?;
        for (execution_id, harness, report_id, suppressed) in rows {
            let tx = self.begin_immediate()?;
            let samples = diesel::sql_query("SELECT s.model, s.provider, s.usage_json, s.complete, n.identity_json FROM chat_usage_samples s LEFT JOIN native_invocation_identities n ON n.harness = s.harness AND n.call_id = s.sample_id WHERE s.execution_id = ?1 AND substr(s.sample_id, 1, 5) != 'cost:' ORDER BY s.sample_id")
                .bind::<Text, _>(&execution_id)
                .load::<ExecutionSample>(&mut *self.conn())?;
            let mut grouped = std::collections::BTreeMap::<
                (Option<String>, Option<String>, [bool; 5]),
                Vec<(TokenUsage, bool)>,
            >::new();
            for sample in samples {
                let identity: Option<InvocationIdentity> = sample
                    .identity_json
                    .map(serde_json::from_value)
                    .transpose()?;
                let model = sample
                    .model
                    .or_else(|| identity.as_ref().map(|identity| identity.model.clone()));
                let provider = sample
                    .provider
                    .or_else(|| identity.and_then(|identity| identity.provider));
                let usage: TokenUsage = serde_json::from_value(sample.usage_json)?;
                let measured = [
                    usage.input_tokens,
                    usage.output_tokens,
                    usage.cache_read_tokens,
                    usage.cache_write_tokens,
                    usage.reasoning_tokens,
                ]
                .map(|counter| counter.is_some());
                grouped
                    .entry((model, provider, measured))
                    .or_default()
                    .push((usage, sample.complete));
            }
            let measured: Vec<(Option<String>, Option<String>)> = grouped
                .keys()
                .filter(|(_, _, mask)| mask.contains(&true))
                .map(|(model, provider, _)| (model.clone(), provider.clone()))
                .collect();
            grouped.retain(|(model, provider, mask), _| {
                mask.contains(&true)
                    || model.is_none()
                    || !measured.contains(&(model.clone(), provider.clone()))
            });
            if grouped.is_empty() {
                grouped.insert((None, None, [false; 5]), Vec::new());
            }
            let (delivery, chat): (Option<String>, Option<String>) = chat_turns::table
                .filter(chat_turns::id.eq(turn_id))
                .select((chat_turns::delivery_state, chat_turns::session_id))
                .first::<(String, String)>(&mut *self.conn())
                .optional()?
                .map(|(delivery, chat)| (Some(delivery), Some(chat)))
                .unwrap_or_default();
            let mut reports = Vec::new();
            if !suppressed {
                let chat_ref = chat.as_deref().and_then(crate::telemetry::chat_ref);
                for ((model, provider, _), samples) in grouped {
                    let sum = |field: fn(&TokenUsage) -> Option<u64>| -> Option<u64> {
                        if samples.is_empty() {
                            return None;
                        }
                        let measured: Vec<_> = samples
                            .iter()
                            .filter_map(|(usage, _)| field(usage))
                            .collect();
                        if measured.is_empty() {
                            return None;
                        }
                        measured.into_iter().try_fold(0u64, u64::checked_add)
                    };
                    let usage = TokenUsage {
                        input_tokens: sum(|u| u.input_tokens),
                        output_tokens: sum(|u| u.output_tokens),
                        cache_read_tokens: sum(|u| u.cache_read_tokens),
                        cache_write_tokens: sum(|u| u.cache_write_tokens),
                        reasoning_tokens: sum(|u| u.reasoning_tokens),
                    };
                    usage.validate()?;
                    let mut properties = serde_json::to_value(&usage)?;
                    properties["reportId"] = serde_json::json!(report_id);
                    properties["harness"] = serde_json::json!(harness);
                    properties["chatRef"] = serde_json::json!(chat_ref);
                    let (attribution, reason) = chat_attribution(
                        &harness,
                        model.as_deref(),
                        !samples.is_empty(),
                        delivery.as_deref(),
                    );
                    let exact = attribution == "exact";
                    properties["model"] = serde_json::json!(model.filter(|_| exact));
                    properties["provider"] = serde_json::json!(provider.filter(|_| exact));
                    properties["attribution"] = serde_json::json!(attribution);
                    properties["attributionReason"] = serde_json::json!(reason);
                    properties["totalTokens"] = serde_json::json!(usage.total());
                    properties["outcome"] = serde_json::json!(outcome);
                    properties["coverage"] = serde_json::json!(if [
                        usage.input_tokens,
                        usage.output_tokens,
                        usage.cache_read_tokens,
                        usage.cache_write_tokens,
                        usage.reasoning_tokens
                    ]
                    .iter()
                    .all(Option::is_none)
                    {
                        "missing"
                    } else if samples.iter().all(|(usage, complete)| *complete
                        && usage.input_tokens.is_some()
                        && usage.output_tokens.is_some())
                    {
                        "complete"
                    } else {
                        "partial"
                    });
                    if let Some(report) =
                        crate::telemetry::pending_event_payload("chat_model_usage", properties)
                    {
                        reports.push(report);
                    }
                }
            }
            self.finalize_usage_execution(&execution_id, outcome, reports)?;
            tx.commit()?;
        }
        Ok(())
    }

    fn finalize_usage_execution(
        &self,
        execution_id: &str,
        outcome: &str,
        reports: Vec<(String, Value)>,
    ) -> Result<()> {
        let suppressed: Option<bool> = diesel::update(
            chat_usage_executions::table
                .filter(chat_usage_executions::execution_id.eq(execution_id))
                .filter(chat_usage_executions::outcome.is_null()),
        )
        .set(chat_usage_executions::outcome.eq(outcome))
        .returning(chat_usage_executions::suppressed)
        .get_result(&mut *self.conn())
        .optional()?;
        if suppressed == Some(false) {
            for (id, payload) in reports {
                self.stage_telemetry(&id, &payload)?;
            }
        }
        Ok(())
    }

    pub(crate) fn stage_telemetry(&self, event_id: &str, payload: &Value) -> Result<()> {
        diesel::insert_into(telemetry_pending_events::table)
            .values((
                telemetry_pending_events::event_id.eq(event_id),
                telemetry_pending_events::payload_json.eq(payload),
            ))
            .on_conflict(telemetry_pending_events::event_id)
            .do_nothing()
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub(crate) fn pending_telemetry(&self) -> Result<Vec<(String, Value)>> {
        let rows = diesel::sql_query(
            "SELECT event_id, payload_json FROM telemetry_pending_events ORDER BY rowid LIMIT 100",
        )
        .load::<PendingEvent>(&mut *self.conn())?;
        Ok(rows
            .into_iter()
            .map(|row| (row.event_id, row.payload_json))
            .collect())
    }

    pub(crate) fn acknowledge_pending_telemetry(&self, event_id: &str) -> Result<()> {
        diesel::delete(
            telemetry_pending_events::table.filter(telemetry_pending_events::event_id.eq(event_id)),
        )
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub(crate) fn purge_pending_telemetry(&self) -> Result<()> {
        let tx = self.begin()?;
        diesel::delete(telemetry_pending_events::table).execute(&mut *self.conn())?;
        diesel::update(runs::table.filter(runs::telemetry_report.is_not_null()))
            .set(runs::telemetry_report.eq(None::<Value>))
            .execute(&mut *self.conn())?;
        diesel::update(
            chat_usage_executions::table.filter(chat_usage_executions::outcome.is_null()),
        )
        .set(chat_usage_executions::suppressed.eq(true))
        .execute(&mut *self.conn())?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn record_acp_prompt_usage(
        &self,
        execution_id: &str,
        harness: &str,
        samples: &[(Option<String>, TokenUsage, bool)],
    ) -> Result<()> {
        let tx = self.begin_immediate()?;
        for (index, (model, usage, complete)) in samples.iter().enumerate() {
            let sample_id = format!("acp:prompt:{index}");
            self.record_usage_sample(
                execution_id,
                &sample_id,
                harness,
                model.as_deref(),
                None,
                usage,
                SampleCost::Unreported { one_request: false },
            )?;
            diesel::sql_query(
                "UPDATE chat_usage_samples SET complete = ?3
                 WHERE execution_id = ?1 AND sample_id = ?2
                   AND EXISTS (SELECT 1 FROM chat_usage_executions WHERE execution_id = ?1 AND outcome IS NULL)",
            )
            .bind::<Text, _>(execution_id)
            .bind::<Text, _>(&sample_id)
            .bind::<Bool, _>(*complete)
            .execute(&mut *self.conn())?;
        }
        tx.commit()?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn record_usage_sample(
        &self,
        execution_id: &str,
        sample_id: &str,
        harness: &str,
        model: Option<&str>,
        provider: Option<&str>,
        usage: &TokenUsage,
        cost: SampleCost,
    ) -> Result<()> {
        usage.validate()?;
        let model = model.filter(|label| valid_model_label(label));
        let provider = provider.filter(|label| valid_model_label(label));
        let written = diesel::sql_query("INSERT INTO chat_usage_samples (execution_id, sample_id, harness, model, provider, usage_json, recorded_at) SELECT ?1, ?2, ?3, ?4, ?5, jsonb(?6), ?8 WHERE EXISTS (SELECT 1 FROM chat_usage_executions WHERE execution_id = ?1 AND outcome IS NULL) ON CONFLICT(execution_id, sample_id) DO UPDATE SET model = COALESCE(excluded.model, model), provider = COALESCE(excluded.provider, provider), usage_json = CASE WHEN ?7 THEN excluded.usage_json ELSE usage_json END, recorded_at = COALESCE(recorded_at, excluded.recorded_at)")
            .bind::<Text, _>(execution_id)
            .bind::<Text, _>(sample_id)
            .bind::<Text, _>(harness)
            .bind::<Nullable<Text>, _>(model)
            .bind::<Nullable<Text>, _>(provider)
            .bind::<Text, _>(serde_json::to_string(usage)?)
            .bind::<Bool, _>(usage != &TokenUsage::default())
            .bind::<BigInt, _>(now_ms())
            .execute(&mut *self.conn())?;
        if written == 0 {
            return Ok(());
        }
        let sample = chat_usage_samples::table
            .filter(chat_usage_samples::execution_id.eq(execution_id))
            .filter(chat_usage_samples::sample_id.eq(sample_id));
        let cost = match cost {
            SampleCost::Reported(cost) => Some(cost.clone()),
            SampleCost::Unreported { .. } if reports_own_cost(harness) => None,
            SampleCost::Unreported { one_request } => {
                let (model, provider, usage): (Option<String>, Option<String>, Value) = sample
                    .select((
                        chat_usage_samples::model,
                        chat_usage_samples::provider,
                        chat_usage_samples::usage_json,
                    ))
                    .first(&mut *self.conn())?;
                let usage: TokenUsage = serde_json::from_value(usage)?;
                match model {
                    Some(model) if usage.total().is_some_and(|total| total > 0) => {
                        crate::local::prices::current().and_then(|list| {
                            list.price(harness, &model, provider.as_deref(), &usage, one_request)
                        })
                    }
                    _ => None,
                }
            }
        };
        diesel::update(sample)
            .set((
                chat_usage_samples::cost_micros.eq(cost.as_ref().map(|cost| cost.micros as i64)),
                chat_usage_samples::cost_currency.eq(cost.as_ref().map(|cost| &cost.currency)),
            ))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub(crate) fn record_acp_cost(
        &self,
        execution_id: &str,
        harness: &str,
        native_session: &str,
        total: &Cost,
        restored: bool,
    ) -> Result<()> {
        let tx = self.begin_immediate()?;
        if !self.usage_execution_active(execution_id)? {
            return Ok(());
        }
        let prefix = format!("acp-cost:{native_session}");
        let stored: Option<AcpCostBaseline> = native_usage_baselines::table
            .filter(native_usage_baselines::execution_id.eq(harness))
            .filter(native_usage_baselines::prefix.eq(&prefix))
            .select(native_usage_baselines::totals_json)
            .first::<Option<Value>>(&mut *self.conn())
            .optional()?
            .flatten()
            .map(serde_json::from_value)
            .transpose()?;
        let before = match stored {
            Some(stored) if stored.execution == execution_id => stored.before,
            Some(stored) => Some(stored.total),
            None if restored => None,
            None => Some(Cost {
                micros: 0,
                currency: total.currency.clone(),
            }),
        };
        let spent = before
            .as_ref()
            .map(|before| total.since(before).unwrap_or_else(|| total.clone()));
        let baseline = AcpCostBaseline {
            execution: execution_id.into(),
            total: total.clone(),
            before,
        };
        self.save_native_baseline(harness, &prefix, &serde_json::to_value(&baseline)?)?;
        if let Some(spent) = spent {
            self.record_usage_sample(
                execution_id,
                "cost:acp",
                harness,
                None,
                None,
                &TokenUsage::default(),
                SampleCost::Reported(&spent),
            )?;
            diesel::update(
                chat_usage_samples::table
                    .filter(chat_usage_samples::execution_id.eq(execution_id))
                    .filter(chat_usage_samples::sample_id.ne("cost:acp")),
            )
            .set((
                chat_usage_samples::cost_micros.eq(0i64),
                chat_usage_samples::cost_currency.eq(&spent.currency),
            ))
            .execute(&mut *self.conn())?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn chat_cost(&self, session_id: &str) -> Result<Vec<Cost>> {
        let late = format!("codex-late:{session_id}:");
        let after_late = format!("codex-late:{session_id};");
        let costs = diesel::sql_query(CHAT_COST)
            .bind::<Text, _>(session_id)
            .bind::<Text, _>(late)
            .bind::<Text, _>(after_late)
            .load::<CurrencyCost>(&mut *self.conn())?;
        Ok(costs
            .into_iter()
            .map(|cost| Cost {
                currency: cost.cost_currency,
                micros: cost.micros as u64,
            })
            .collect())
    }

    pub(crate) fn last_reported_chat_model(&self, session_id: &str) -> Result<Option<String>> {
        let latest = diesel::sql_query(
            "SELECT s.harness, s.model FROM chat_usage_samples s
             JOIN chat_usage_executions u ON u.execution_id = s.execution_id
             JOIN chat_turns t ON t.id = u.turn_id
             WHERE t.session_id = ?1 AND s.model IS NOT NULL
             ORDER BY s.rowid DESC LIMIT 1",
        )
        .bind::<Text, _>(session_id)
        .get_result::<ReportedModel>(&mut *self.conn())
        .optional()?;
        Ok(latest.and_then(|latest| {
            let (attribution, _) =
                chat_attribution(&latest.harness, Some(&latest.model), true, None);
            (attribution == "exact").then_some(latest.model)
        }))
    }
}
