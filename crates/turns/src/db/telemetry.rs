use super::schema::{
    chat_turns, chat_usage_executions, chat_usage_samples, native_invocation_identities,
    native_usage_baselines, native_usage_totals,
};
use super::TurnsDb;
use crate::Turns;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Jsonb, Nullable, Text};
use diesel::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use store::Store;
use system::error::{anyhow, Result};
use system::now_ms;
pub use system::usage::{Cost, TokenUsage};

pub(crate) enum SampleCost<'a> {
    Reported(&'a Cost),
    Unreported { one_request: bool },
}

#[derive(Clone, Copy)]
pub(crate) struct UsageSource<'a> {
    pub harness: &'a agents::Harness,
    pub model: Option<&'a str>,
    pub provider: Option<&'a str>,
}

fn reports_own_cost(harness: &agents::Harness) -> bool {
    agents::spec(harness).is_some_and(|spec| spec.caps.reports_own_cost)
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

fn chat_attribution(
    harness: &agents::Harness,
    model: Option<&str>,
    sampled: bool,
    delivery: Option<&str>,
) -> (&'static str, Option<&'static str>) {
    let spec = agents::spec(harness);
    match model {
        Some(model) if spec.and_then(|spec| spec.placeholder_model) == Some(model) => {
            ("unresolved", Some("synthetic_model"))
        }
        Some(model)
            if spec
                .and_then(|spec| spec.routing_model)
                .is_some_and(|routing| model.eq_ignore_ascii_case(routing)) =>
        {
            ("auto_routing", None)
        }
        Some(_) => ("exact", None),
        None if sampled => ("unresolved", Some("identity_not_reported")),
        None if matches!(delivery, Some("not_sent" | "rejected")) => ("not_executed", None),
        None => ("unresolved", Some("no_usage_reported")),
    }
}

#[derive(Queryable)]
struct ExecutionSample {
    model: Option<String>,
    provider: Option<String>,
    usage_json: Value,
    complete: bool,
    identity_json: Option<Value>,
}

#[derive(Queryable)]
struct ReportedModel {
    harness: agents::Harness,
    model: String,
}

pub fn native_invocation_identity(
    store: &Store,
    harness: &agents::Harness,
    call_id: &str,
) -> Result<Option<InvocationIdentity>> {
    let json: Option<Value> = native_invocation_identities::table
        .find((harness, call_id))
        .select(native_invocation_identities::identity_json)
        .first(&mut *store.conn())
        .optional()?;
    Ok(json.map(serde_json::from_value).transpose()?)
}

pub fn suppress_unreported_usage(store: &Store) -> Result<()> {
    diesel::update(chat_usage_executions::table.filter(chat_usage_executions::outcome.is_null()))
        .set(chat_usage_executions::suppressed.eq(true))
        .execute(&mut *store.conn())?;
    Ok(())
}

pub type UsageSampleRow = (
    agents::Harness,
    Option<String>,
    Value,
    Option<i64>,
    Option<String>,
    Option<String>,
);

pub fn usage_samples(store: &Store, from: i64, to: i64) -> Result<Vec<UsageSampleRow>> {
    use chat_usage_executions as executions;
    use chat_usage_samples as samples;
    let mut conn = store.conn();
    let recorded = samples::table
        .left_join(executions::table.on(executions::execution_id.eq(samples::execution_id)))
        .left_join(chat_turns::table.on(chat_turns::id.eq(executions::turn_id)))
        .filter(samples::recorded_at.ge(from))
        .filter(samples::recorded_at.lt(to))
        .select((
            samples::harness,
            store_sql::date_with(samples::recorded_at / 1000_i64, "unixepoch", "localtime"),
            samples::usage_json,
            samples::cost_micros,
            samples::cost_currency,
            chat_turns::session_id.nullable(),
            executions::turn_id.nullable(),
        ))
        .load::<(
            agents::Harness,
            Option<String>,
            Value,
            Option<i64>,
            Option<String>,
            Option<String>,
            Option<String>,
        )>(&mut *conn)?
        .into_iter()
        .map(|(harness, day, usage, micros, currency, session, turn)| {
            let late = turn.as_deref().and_then(|turn| {
                let (_, rest) = turn.split_once("-late:")?;
                Some(rest[..rest.find(':')?].to_string())
            });
            (harness, day, usage, micros, currency, session.or(late))
        });
    let unrecorded = samples::table
        .inner_join(executions::table.on(executions::execution_id.eq(samples::execution_id)))
        .inner_join(chat_turns::table.on(chat_turns::id.eq(executions::turn_id)))
        .filter(samples::recorded_at.is_null())
        .filter(chat_turns::created_at.ge(from))
        .filter(chat_turns::created_at.lt(to))
        .select((
            samples::harness,
            store_sql::date_with(chat_turns::created_at / 1000_i64, "unixepoch", "localtime"),
            samples::usage_json,
            samples::cost_micros,
            samples::cost_currency,
            chat_turns::session_id.nullable(),
        ))
        .load::<UsageSampleRow>(&mut *conn)?;
    Ok(recorded.chain(unrecorded).collect())
}

impl TurnsDb<'_> {
    pub(crate) fn record_native_invocation(
        self,
        owners: store::Owners,
        call_id: &str,
        identity: &InvocationIdentity,
        session_id: Option<&str>,
    ) -> Result<()> {
        identity.validate()?;
        let tx = self.begin_immediate()?;
        let owner: Option<String> = match session_id {
            Some(session_id) => {
                owners
                    .chats
                    .chat_session_for_invocation(self.0, &identity.harness, session_id)?
            }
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
            .on_conflict_do_nothing()
            .execute(&mut *self.conn())?;
        if native_invocation_identity(self.0, &identity.harness, call_id)?.as_ref()
            != Some(identity)
        {
            return Err(anyhow!("Native tool identity changed after capture"));
        }
        tx.commit()?;
        Ok(())
    }

    fn prune_unowned_invocations(self) -> Result<()> {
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

    fn native_baseline(self, execution_id: &str, prefix: &str) -> Result<Option<Value>> {
        Ok(native_usage_baselines::table
            .find((execution_id, prefix))
            .select(native_usage_baselines::totals_json)
            .first::<Option<Value>>(&mut *self.conn())
            .optional()?
            .flatten())
    }

    fn save_native_baseline(self, execution_id: &str, prefix: &str, totals: &Value) -> Result<()> {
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

    fn cumulative_baseline(
        self,
        harness: &agents::Harness,
        native_scope: &str,
        native_turn: &str,
    ) -> Result<Option<CumulativeBaseline>> {
        let shared = self.native_baseline(
            &harness.to_string(),
            &format!("cumulative:{native_scope}:{native_turn}"),
        )?;
        if let Some(json) = shared {
            return Ok(Some(serde_json::from_value(json)?));
        }
        let ids = format!("{native_scope}:{native_turn}:");
        let rows: Vec<String> = chat_usage_samples::table
            .filter(chat_usage_samples::harness.eq(harness))
            .filter(store_sql::has_prefix(chat_usage_samples::sample_id, &ids))
            .select(store_sql::after_prefix(chat_usage_samples::sample_id, &ids))
            .load(&mut *self.conn())?;
        let mut latest: Option<CumulativeBaseline> = None;
        for row in rows {
            let Some((generation, total)) = row.split_once(':') else {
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
        self,
        harness: &agents::Harness,
        native_scope: &str,
        native_turn: &str,
        total: &TokenUsage,
    ) -> Result<bool> {
        Ok(self
            .cumulative_baseline(harness, native_scope, native_turn)?
            .is_some_and(|baseline| &baseline.usage == total))
    }

    fn mark_sample_complete(
        self,
        execution_id: &str,
        sample_id: &str,
        complete: bool,
    ) -> Result<()> {
        diesel::update(chat_usage_samples::table.find((execution_id, sample_id)))
            .set(chat_usage_samples::complete.eq(complete))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    fn usage_execution_active(self, execution_id: &str) -> Result<bool> {
        Ok(diesel::select(diesel::dsl::exists(
            chat_usage_executions::table
                .find(execution_id)
                .filter(chat_usage_executions::outcome.is_null()),
        ))
        .get_result(&mut *self.conn())?)
    }

    pub(crate) fn record_cumulative_usage(
        self,
        execution_id: &str,
        source: UsageSource<'_>,
        native_scope: &str,
        native_turn: &str,
        total: &TokenUsage,
        last: &TokenUsage,
    ) -> Result<()> {
        let harness = source.harness;
        total.validate()?;
        last.validate()?;
        let prefix = format!("cumulative:{native_scope}:{native_turn}");
        let tx = self.begin_immediate()?;
        let previous = self.cumulative_baseline(harness, native_scope, native_turn)?;
        if previous
            .as_ref()
            .is_some_and(|previous| &previous.usage == total)
        {
            return Ok(());
        }
        let delta = previous
            .as_ref()
            .map_or_else(|| last.clone(), |previous| total.since(&previous.usage));
        let complete = delta.input_tokens.is_some() && delta.output_tokens.is_some();
        let reset = previous.is_some() && !complete;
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
                source,
                &delta,
                SampleCost::Unreported { one_request },
            )?;
            self.mark_sample_complete(execution_id, &sample_id, complete)?;
        }
        let baseline = CumulativeBaseline {
            usage: total.clone(),
            generation,
        };
        self.save_native_baseline(
            &harness.to_string(),
            &prefix,
            &serde_json::to_value(&baseline)?,
        )?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn begin_native_usage_attempt(
        self,
        execution_id: &str,
        prefix: &str,
        harness: &agents::Harness,
        native_scope: Option<&str>,
    ) -> Result<()> {
        let baseline: Option<Value> = if let Some(scope) = native_scope {
            native_usage_totals::table
                .find((harness, scope))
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
            .on_conflict_do_nothing()
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub(crate) fn replace_native_usage_aggregate(
        self,
        execution_id: &str,
        prefix: &str,
        harness: &agents::Harness,
        native_scope: &str,
        samples: &[(String, Option<String>, TokenUsage, Option<Cost>)],
    ) -> Result<()> {
        for (_, _, usage, _) in samples {
            usage.validate()?;
        }
        let tx = self.begin_immediate()?;
        if self.usage_execution_active(execution_id)? && !samples.is_empty() {
            if let Some(baseline) = self.native_baseline(execution_id, prefix)? {
                let mut baseline: std::collections::BTreeMap<String, NativeTotal> =
                    serde_json::from_value(baseline)?;
                let fell = |now: Option<u64>, before: Option<u64>| {
                    now.zip(before).is_some_and(|(now, before)| now < before)
                };
                let reset = samples.iter().any(|(model, _, usage, _)| {
                    baseline.get(model).is_some_and(|previous| {
                        fell(usage.input_tokens, previous.usage.input_tokens)
                            || fell(usage.output_tokens, previous.usage.output_tokens)
                    })
                });
                if reset {
                    baseline.clear();
                    self.save_native_baseline(execution_id, prefix, &serde_json::json!({}))?;
                }
                let models: Vec<_> = samples.iter().map(|(model, _, _, _)| model).collect();
                diesel::delete(
                    chat_usage_samples::table
                        .filter(chat_usage_samples::execution_id.eq(execution_id))
                        .filter(store_sql::has_prefix(chat_usage_samples::sample_id, prefix))
                        .filter(
                            chat_usage_samples::model
                                .is_null()
                                .or(chat_usage_samples::model.eq_any(&models)),
                        ),
                )
                .execute(&mut *self.conn())?;
                diesel::update(
                    chat_usage_samples::table
                        .filter(chat_usage_samples::execution_id.eq(execution_id))
                        .filter(store_sql::has_prefix(chat_usage_samples::sample_id, prefix)),
                )
                .set((
                    chat_usage_samples::usage_json.eq(serde_json::to_value(TokenUsage::default())?),
                    chat_usage_samples::complete.eq(false),
                    chat_usage_samples::cost_micros.eq(None::<i64>),
                    chat_usage_samples::cost_currency.eq(None::<String>),
                ))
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
                    if usage == &previous.usage {
                        continue;
                    }
                    let cost = cost
                        .as_ref()
                        .zip(previous.cost.as_ref())
                        .and_then(|(now, before)| now.since(before));
                    let delta = usage.since(&previous.usage);
                    let sample_id = format!("{prefix}aggregate:{model}");
                    self.record_usage_sample(
                        execution_id,
                        &sample_id,
                        UsageSource {
                            harness,
                            model: Some(model),
                            provider: provider.as_deref(),
                        },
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
        self,
        execution_id: &str,
        turn_id: &str,
        harness: &agents::Harness,
    ) -> Result<()> {
        diesel::insert_into(chat_usage_executions::table)
            .values((
                chat_usage_executions::execution_id.eq(execution_id),
                chat_usage_executions::turn_id.eq(turn_id),
                chat_usage_executions::harness.eq(harness),
                chat_usage_executions::report_id.eq(uuid::Uuid::new_v4().to_string()),
                chat_usage_executions::suppressed
                    .eq(!account::telemetry::accounting_reports_enabled()),
            ))
            .on_conflict_do_nothing()
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub(crate) fn recover_terminal_usage(
        self,
        leases: &system::lease::Leases,
        held: &[String],
    ) -> Result<()> {
        let leased = leases.at(self.data_dir()).leased_chats(held)?;
        let turns: Vec<(String, String)> = chat_usage_executions::table
            .inner_join(chat_turns::table.on(chat_turns::id.eq(chat_usage_executions::turn_id)))
            .filter(chat_usage_executions::outcome.is_null())
            .filter(chat_turns::state.eq_any(["completed", "failed", "interrupted"]))
            .filter(chat_turns::session_id.ne_all(leased))
            .select((chat_turns::id, chat_turns::state))
            .distinct()
            .load(&mut *self.conn())?;
        for (id, state) in turns {
            self.finalize_turn_usage(
                &id,
                match state.as_str() {
                    "completed" => "done",
                    "interrupted" => "cancelled",
                    _ => "failed",
                },
            )?;
        }
        Ok(())
    }

    pub(crate) fn finalize_turn_usage(self, turn_id: &str, outcome: &str) -> Result<()> {
        let tx = self.begin_immediate()?;
        let rows: Vec<(String, agents::Harness, String, bool)> = diesel::update(
            chat_usage_executions::table
                .filter(chat_usage_executions::turn_id.eq(turn_id))
                .filter(chat_usage_executions::outcome.is_null()),
        )
        .set(chat_usage_executions::outcome.eq(outcome))
        .returning((
            chat_usage_executions::execution_id,
            chat_usage_executions::harness,
            chat_usage_executions::report_id,
            chat_usage_executions::suppressed,
        ))
        .get_results(&mut *self.conn())?;
        let (delivery, chat): (Option<String>, Option<String>) = chat_turns::table
            .find(turn_id)
            .select((chat_turns::delivery_state, chat_turns::session_id))
            .first::<(String, String)>(&mut *self.conn())
            .optional()?
            .unzip();
        let chat_ref = chat.as_deref().and_then(account::telemetry::chat_ref);
        for (execution_id, harness, report_id, suppressed) in rows {
            if suppressed {
                continue;
            }
            let samples = chat_usage_samples::table
                .left_join(
                    native_invocation_identities::table.on(native_invocation_identities::harness
                        .eq(chat_usage_samples::harness)
                        .and(
                            native_invocation_identities::call_id.eq(chat_usage_samples::sample_id),
                        )),
                )
                .filter(chat_usage_samples::execution_id.eq(&execution_id))
                .filter(store_sql::substr(chat_usage_samples::sample_id, 1, 5).ne("cost:"))
                .order(chat_usage_samples::sample_id)
                .select((
                    chat_usage_samples::model,
                    chat_usage_samples::provider,
                    chat_usage_samples::usage_json,
                    chat_usage_samples::complete,
                    native_invocation_identities::identity_json.nullable(),
                ))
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
                let measured = usage.counters().map(|counter| counter.is_some());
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
            for ((model, provider, _), samples) in grouped {
                let sum = |field: fn(&TokenUsage) -> Option<u64>| -> Option<u64> {
                    let mut measured = samples
                        .iter()
                        .filter_map(|(usage, _)| field(usage))
                        .peekable();
                    measured.peek()?;
                    measured.try_fold(0u64, u64::checked_add)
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
                properties["harness"] = serde_json::Value::Null;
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
                properties["coverage"] =
                    serde_json::json!(if usage.counters().iter().all(Option::is_none) {
                        "missing"
                    } else if samples.iter().all(|(usage, complete)| *complete
                        && usage.input_tokens.is_some()
                        && usage.output_tokens.is_some())
                    {
                        "complete"
                    } else {
                        "partial"
                    });
                if let Some((id, payload)) =
                    account::telemetry::staged(account::telemetry::Event::ChatModelUsage {
                        harness: agents::telemetry_harness(&harness),
                        properties,
                    })
                {
                    account::telemetry::stage(self.0, &id, &payload)?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn record_acp_prompt_usage(
        self,
        execution_id: &str,
        harness: &agents::Harness,
        samples: &[(Option<String>, TokenUsage, bool)],
    ) -> Result<()> {
        let tx = self.begin_immediate()?;
        if self.usage_execution_active(execution_id)? {
            for (index, (model, usage, complete)) in samples.iter().enumerate() {
                let sample_id = format!("acp:prompt:{index}");
                self.record_usage_sample(
                    execution_id,
                    &sample_id,
                    UsageSource {
                        harness,
                        model: model.as_deref(),
                        provider: None,
                    },
                    usage,
                    SampleCost::Unreported { one_request: false },
                )?;
                self.mark_sample_complete(execution_id, &sample_id, *complete)?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn record_usage_sample(
        self,
        execution_id: &str,
        sample_id: &str,
        UsageSource {
            harness,
            model,
            provider,
        }: UsageSource<'_>,
        usage: &TokenUsage,
        cost: SampleCost,
    ) -> Result<()> {
        #[derive(Queryable)]
        struct Written {
            model: Option<String>,
            provider: Option<String>,
            usage_json: Value,
        }
        usage.validate()?;
        let model = model.filter(|label| valid_model_label(label));
        let provider = provider.filter(|label| valid_model_label(label));
        use chat_usage_samples as s;
        use diesel::upsert::excluded;
        let tx = self.begin_immediate()?;
        let written = diesel::insert_into(s::table)
            .values(
                diesel::select((
                    execution_id.into_sql::<Text>(),
                    sample_id.into_sql::<Text>(),
                    harness.into_sql::<Text>(),
                    model.into_sql::<Nullable<Text>>(),
                    provider.into_sql::<Nullable<Text>>(),
                    serde_json::to_value(usage)?.into_sql::<Jsonb>(),
                    now_ms().into_sql::<Nullable<BigInt>>(),
                ))
                .filter(diesel::dsl::exists(
                    chat_usage_executions::table
                        .filter(chat_usage_executions::execution_id.eq(execution_id))
                        .filter(chat_usage_executions::outcome.is_null()),
                )),
            )
            .into_columns((
                s::execution_id,
                s::sample_id,
                s::harness,
                s::model,
                s::provider,
                s::usage_json,
                s::recorded_at,
            ))
            .on_conflict((s::execution_id, s::sample_id))
            .do_update()
            .set((
                s::model.eq(store_sql::coalesce_nullable(excluded(s::model), s::model)),
                s::provider.eq(store_sql::coalesce_nullable(
                    excluded(s::provider),
                    s::provider,
                )),
                s::usage_json.eq(diesel::dsl::case_when(
                    (usage != &TokenUsage::default()).into_sql::<Bool>(),
                    excluded(s::usage_json),
                )
                .otherwise(s::usage_json)),
                s::recorded_at.eq(store_sql::coalesce_nullable(
                    s::recorded_at,
                    excluded(s::recorded_at),
                )),
            ))
            .returning((s::model, s::provider, s::usage_json))
            .get_result::<Written>(&mut *self.conn())
            .optional()?;
        let Some(written) = written else {
            return Ok(());
        };
        let cost = match cost {
            SampleCost::Reported(cost) => Some(cost.clone()),
            SampleCost::Unreported { .. } if reports_own_cost(harness) => None,
            SampleCost::Unreported { one_request } => {
                let usage: TokenUsage = serde_json::from_value(written.usage_json)?;
                match written.model {
                    Some(model) if usage.total().is_some_and(|total| total > 0) => {
                        agents::models::prices::current().and_then(|list| {
                            list.price(
                                harness,
                                &model,
                                written.provider.as_deref(),
                                &usage,
                                one_request,
                            )
                        })
                    }
                    _ => None,
                }
            }
        };
        diesel::update(chat_usage_samples::table.find((execution_id, sample_id)))
            .set((
                chat_usage_samples::cost_micros.eq(cost.as_ref().map(|cost| cost.micros as i64)),
                chat_usage_samples::cost_currency.eq(cost.as_ref().map(|cost| &cost.currency)),
            ))
            .execute(&mut *self.conn())?;
        tx.commit()
    }

    pub(crate) fn record_acp_cost(
        self,
        execution_id: &str,
        harness: &agents::Harness,
        native_session: &str,
        total: &Cost,
        restored: bool,
    ) -> Result<()> {
        let tx = self.begin_immediate()?;
        if !self.usage_execution_active(execution_id)? {
            return Ok(());
        }
        let prefix = format!("acp-cost:{native_session}");
        let stored: Option<AcpCostBaseline> = self
            .native_baseline(&harness.to_string(), &prefix)?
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
        self.save_native_baseline(
            &harness.to_string(),
            &prefix,
            &serde_json::to_value(&baseline)?,
        )?;
        if let Some(spent) = spent {
            self.record_usage_sample(
                execution_id,
                "cost:acp",
                UsageSource {
                    harness,
                    model: None,
                    provider: None,
                },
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
}

impl Turns {
    pub fn invocation_models(
        store: &Store,
        harness: &agents::Harness,
        session_id: &str,
        since: i64,
    ) -> Result<Vec<String>> {
        let rows: Vec<Value> = native_invocation_identities::table
            .filter(native_invocation_identities::harness.eq(harness))
            .filter(native_invocation_identities::session_id.eq(session_id))
            .filter(native_invocation_identities::created_at.ge(since))
            .select(native_invocation_identities::identity_json)
            .load(&mut *store.conn())?;
        let mut models = std::collections::BTreeSet::new();
        for json in rows {
            models.insert(serde_json::from_value::<InvocationIdentity>(json)?.model);
        }
        Ok(models.into_iter().collect())
    }

    pub fn record_native_reroute(
        store: &Store,
        call_id: &str,
        identity: &InvocationIdentity,
    ) -> Result<()> {
        identity.validate()?;
        TurnsDb(store).prune_unowned_invocations()?;
        let json = serde_json::to_value(identity)?;
        diesel::insert_into(native_invocation_identities::table)
            .values((
                native_invocation_identities::harness.eq(&identity.harness),
                native_invocation_identities::call_id.eq(call_id),
                native_invocation_identities::identity_json.eq(&json),
                native_invocation_identities::created_at.eq(now_ms()),
            ))
            .on_conflict((
                native_invocation_identities::harness,
                native_invocation_identities::call_id,
            ))
            .do_update()
            .set(native_invocation_identities::identity_json.eq(&json))
            .execute(&mut *store.conn())?;
        Ok(())
    }

    pub fn finalize_usage_turns(store: &Store, turn_prefix: &str, outcome: &str) -> Result<()> {
        let turns: Vec<String> = chat_usage_executions::table
            .filter(chat_usage_executions::outcome.is_null())
            .filter(store_sql::has_prefix(
                chat_usage_executions::turn_id,
                turn_prefix,
            ))
            .select(chat_usage_executions::turn_id)
            .distinct()
            .load(&mut *store.conn())?;
        for turn in turns {
            TurnsDb(store).finalize_turn_usage(&turn, outcome)?;
        }
        Ok(())
    }

    pub fn chat_cost(store: &Store, session_id: &str) -> Result<Vec<Cost>> {
        use chat_usage_executions as u;
        use chat_usage_samples as s;
        let arms = store.conn().transaction(|conn| {
            let turns: Vec<(Option<String>, Option<i64>)> = chat_turns::table
                .inner_join(u::table.on(u::turn_id.eq(chat_turns::id)))
                .inner_join(s::table.on(s::execution_id.eq(u::execution_id)))
                .filter(chat_turns::session_id.eq(session_id))
                .filter(s::cost_micros.is_not_null())
                .group_by(s::cost_currency)
                .select((s::cost_currency, store_sql::sum_bigint(s::cost_micros)))
                .load(conn)?;
            let mut arms = vec![turns];
            for (late, after_late) in late_turns(session_id) {
                arms.push(
                    u::table
                        .inner_join(s::table.on(s::execution_id.eq(u::execution_id)))
                        .filter(u::turn_id.ge(&late))
                        .filter(u::turn_id.lt(&after_late))
                        .filter(s::cost_micros.is_not_null())
                        .group_by(s::cost_currency)
                        .select((s::cost_currency, store_sql::sum_bigint(s::cost_micros)))
                        .load(conn)?,
                );
            }
            diesel::QueryResult::Ok(arms)
        })?;
        let mut totals = std::collections::BTreeMap::<String, i64>::new();
        for (currency, micros) in arms.into_iter().flatten() {
            let currency = currency.ok_or_else(|| {
                anyhow!("internal: a usage sample in the store has a cost but no currency")
            })?;
            let total = totals.entry(currency).or_default();
            *total = total
                .checked_add(micros.unwrap_or_default())
                .ok_or_else(|| anyhow!("internal: a chat's cost overflowed"))?;
        }
        let mut costs: Vec<(String, i64)> = totals.into_iter().collect();
        costs.sort_by(|(_, left), (_, right)| right.cmp(left));
        Ok(costs
            .into_iter()
            .map(|(currency, micros)| Cost {
                currency,
                micros: micros as u64,
            })
            .collect())
    }

    pub fn last_reported_model(store: &Store, session_id: &str) -> Result<Option<String>> {
        let latest = chat_usage_samples::table
            .inner_join(
                chat_usage_executions::table
                    .on(chat_usage_executions::execution_id.eq(chat_usage_samples::execution_id)),
            )
            .inner_join(chat_turns::table.on(chat_turns::id.eq(chat_usage_executions::turn_id)))
            .filter(chat_turns::session_id.eq(session_id))
            .filter(chat_usage_samples::model.is_not_null())
            .order(store_sql::rowid(chat_usage_samples::table).desc())
            .select((
                chat_usage_samples::harness,
                chat_usage_samples::model.assume_not_null(),
            ))
            .first::<ReportedModel>(&mut *store.conn())
            .optional()?;
        Ok(latest.and_then(|latest| {
            let (attribution, _) =
                chat_attribution(&latest.harness, Some(&latest.model), true, None);
            (attribution == "exact").then_some(latest.model)
        }))
    }
}

pub(crate) fn late_turns(session_id: &str) -> Vec<(String, String)> {
    agents::Harness::BUILTIN
        .iter()
        .map(|harness| {
            (
                format!("{harness}-late:{session_id}:"),
                format!("{harness}-late:{session_id};"),
            )
        })
        .collect()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InvocationIdentity {
    pub harness: agents::Harness,
    pub model: String,
    pub provider: Option<String>,
}

pub fn valid_model_label(label: &str) -> bool {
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
        if self.harness.is_acp() {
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
