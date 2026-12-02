use super::*;
use serde::{Deserialize, Serialize};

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

/// Money in millionths of `currency` (ISO 4217).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Cost {
    pub micros: u64,
    pub currency: String,
}

impl Cost {
    /// An amount an agent reported; None unless it is finite, not negative, and names a currency.
    pub fn of(amount: f64, currency: &str) -> Option<Self> {
        let currency = currency.trim().to_ascii_uppercase();
        (amount.is_finite() && amount >= 0.0 && !currency.is_empty()).then(|| Self {
            micros: (amount * 1e6).round() as u64,
            currency,
        })
    }

    /// What was added since `earlier` of the same running total; None when it can't be told.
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

/// What a usage sample cost, as its recorder knows it.
pub(crate) enum SampleCost<'a> {
    /// The agent's own figure.
    Reported(&'a Cost),
    /// No figure: an agent that prices its own usage leaves the sample unpriced, and another's
    /// tokens take the price list's, a context tier only when the sample is one request.
    Unreported { one_request: bool },
}

/// A chat's cost per currency: its turns' samples, then those of Codex sub-agents that outlived
/// their turn under a `codex-late:<chat>:` turn of their own. Each arm reaches the samples
/// through an index; an OR across both would scan the whole ledger.
const CHAT_COST: &str = "SELECT cost_currency, SUM(cost_micros) FROM (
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

/// Agents that report what their usage cost, Claude Code's on a plan included.
fn reports_own_cost(harness: &str) -> bool {
    matches!(harness, "claude-code" | "opencode") || harness.starts_with("acp:")
}

/// One model's native running total, with the cost the agent reported beside it. Stores from
/// before costs hold the bare counters.
#[derive(Serialize, Deserialize)]
struct NativeTotal {
    #[serde(flatten)]
    usage: TokenUsage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cost: Option<Cost>,
}

/// An ACP session's running cost when a turn last read it, and what it was before that turn,
/// so a replayed turn records the same amount.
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

/// A chat report's explicit attribution from the native model label alone: `(attribution, reason)`.
/// The model is reported only when exact; configured or selected models never reach here.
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

impl Store {
    pub(crate) fn native_invocation_identity(
        &self,
        harness: &str,
        call_id: &str,
    ) -> Result<Option<InvocationIdentity>> {
        let json: Option<String> = self.conn.query_row("SELECT identity_json FROM native_invocation_identities WHERE harness = ?1 AND call_id = ?2", params![harness, call_id], |row| row.get(0)).optional()?;
        json.map(|json| serde_json::from_str(&json).map_err(Into::into))
            .transpose()
    }

    /// The distinct native models a chat's own invocations recorded since `since`
    /// (ms); sub-agents' invocations belong to their own conversations.
    pub(crate) fn chat_invocation_models(
        &self,
        harness: &str,
        session_id: &str,
        since: i64,
    ) -> Result<Vec<String>> {
        let mut rows = self.conn.prepare("SELECT identity_json FROM native_invocation_identities WHERE harness = ?1 AND session_id = ?2 AND created_at >= ?3")?;
        let mut models = std::collections::BTreeSet::new();
        for json in rows.query_map(params![harness, session_id, since], |row| {
            row.get::<_, String>(0)
        })? {
            models.insert(serde_json::from_str::<InvocationIdentity>(&json?)?.model);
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
        let owner: Option<String> = self.conn.query_row("SELECT id FROM chat_sessions WHERE harness = ?1 AND (id = ?2 OR native_session_id = ?2)", params![identity.harness, session_id], |row| row.get(0)).optional()?;
        self.prune_unowned_invocations()?;
        self.conn.execute("INSERT INTO native_invocation_identities (harness, call_id, identity_json, session_id, created_at) VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT(harness, call_id) DO NOTHING", params![identity.harness, call_id, serde_json::to_string(identity)?, owner, now_ms()])?;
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

    /// A native turn's current model after a reroute; unlike tool invocations, a later reroute
    /// replaces it.
    pub(crate) fn record_native_reroute(
        &self,
        call_id: &str,
        identity: &InvocationIdentity,
    ) -> Result<()> {
        identity.validate()?;
        self.prune_unowned_invocations()?;
        self.conn.execute("INSERT INTO native_invocation_identities (harness, call_id, identity_json, session_id, created_at) VALUES (?1, ?2, ?3, NULL, ?4) ON CONFLICT(harness, call_id) DO UPDATE SET identity_json = excluded.identity_json", params![identity.harness, call_id, serde_json::to_string(identity)?, now_ms()])?;
        Ok(())
    }

    /// Identities no chat owns are kept for a week.
    fn prune_unowned_invocations(&self) -> Result<()> {
        self.conn.execute(
            "DELETE FROM native_invocation_identities WHERE session_id IS NULL AND created_at < ?1",
            [now_ms() - 7 * 24 * 60 * 60 * 1000],
        )?;
        Ok(())
    }

    pub(crate) fn reserve_run_telemetry(
        &self,
        run_id: &str,
        identity: Option<&InvocationIdentity>,
        report: Option<&(String, serde_json::Value)>,
    ) -> Result<()> {
        if let Some(identity) = identity {
            identity.validate()?;
        }
        self.conn.execute("INSERT INTO run_telemetry (run_id, identity_json, report_json) VALUES (?1, ?2, ?3) ON CONFLICT(run_id) DO NOTHING", params![run_id, identity.map(serde_json::to_string).transpose()?, report.map(|(_, payload)| serde_json::to_string(payload)).transpose()?])?;
        Ok(())
    }

    pub(super) fn stage_run_terminal(&self, run_id: &str, status: RunStatus) -> Result<()> {
        let report: Option<String> = self
            .conn
            .query_row(
                "SELECT report_json FROM run_telemetry WHERE run_id = ?1",
                [run_id],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        if let Some(report) = report {
            let mut payload: serde_json::Value = serde_json::from_str(&report)?;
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

    /// A native turn's last counted cumulative total, shared by every execution that sees the turn
    /// (a sub-agent outliving its parent's turn, a resume replaying it). Stores from before the
    /// shared row fall back to the turn's recorded sample ids (`{scope}:{turn}:{generation}:{total}`).
    fn cumulative_baseline(
        &self,
        harness: &str,
        native_scope: &str,
        native_turn: &str,
    ) -> Result<Option<CumulativeBaseline>> {
        let shared: Option<String> = self.conn.query_row("SELECT totals_json FROM native_usage_baselines WHERE execution_id = ?1 AND prefix = ?2", params![harness, format!("cumulative:{native_scope}:{native_turn}")], |row| row.get(0)).optional()?.flatten();
        if let Some(json) = shared {
            return Ok(Some(serde_json::from_str(&json)?));
        }
        let ids = format!("{native_scope}:{native_turn}:");
        let mut stmt = self.conn.prepare("SELECT substr(sample_id, length(?2) + 1) FROM chat_usage_samples WHERE harness = ?1 AND substr(sample_id, 1, length(?2)) = ?2")?;
        let mut latest: Option<CumulativeBaseline> = None;
        for rest in stmt.query_map(params![harness, ids], |row| row.get::<_, String>(0))? {
            let rest = rest?;
            let Some((generation, total)) = rest.split_once(':') else {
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

    /// Whether `total` is already this native turn's counted total.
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
            // A delta of two native totals covers its requests whole when both counters are known.
            tx.execute("UPDATE chat_usage_samples SET complete = ?3 WHERE execution_id = ?1 AND sample_id = ?2", params![execution_id, sample_id, delta.input_tokens.is_some() && delta.output_tokens.is_some()])?;
        }
        let baseline = CumulativeBaseline {
            usage: total.clone(),
            generation,
        };
        // Keyed by harness, not execution: the baseline belongs to the native turn.
        tx.execute("INSERT INTO native_usage_baselines (execution_id, prefix, totals_json) VALUES (?1, ?2, ?3) ON CONFLICT(execution_id, prefix) DO UPDATE SET totals_json = excluded.totals_json", params![harness, prefix, serde_json::to_string(&baseline)?])?;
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
        let baseline: Option<String> = if let Some(scope) = native_scope {
            self.conn.query_row("SELECT totals_json FROM native_usage_totals WHERE harness = ?1 AND native_scope = ?2", params![harness, scope], |row| row.get(0)).optional()?
        } else {
            Some("{}".into())
        };
        self.conn.execute("INSERT INTO native_usage_baselines (execution_id, prefix, totals_json) VALUES (?1, ?2, ?3) ON CONFLICT(execution_id, prefix) DO NOTHING", params![execution_id, prefix, baseline])?;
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
        let active: bool = tx.query_row("SELECT EXISTS (SELECT 1 FROM chat_usage_executions WHERE execution_id = ?1 AND outcome IS NULL)", [execution_id], |row| row.get(0))?;
        let baseline: Option<String> = tx.query_row("SELECT totals_json FROM native_usage_baselines WHERE execution_id = ?1 AND prefix = ?2", params![execution_id, prefix], |row| row.get(0)).optional()?.flatten();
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
                    serde_json::from_str(&baseline)?;
                let reset = samples.iter().any(|(model, _, usage, _)| {
                    baseline.get(model).map(|total| &total.usage).is_some_and(|previous| {
                        matches!((usage.input_tokens, previous.input_tokens), (Some(now), Some(before)) if now < before)
                            || matches!((usage.output_tokens, previous.output_tokens), (Some(now), Some(before)) if now < before)
                    })
                });
                // A resumed process that didn't restore the session's totals counts from zero.
                if reset {
                    baseline.clear();
                    tx.execute("UPDATE native_usage_baselines SET totals_json = '{}' WHERE execution_id = ?1 AND prefix = ?2", params![execution_id, prefix])?;
                }
                // The aggregate counts every request: its models replace their messages, and any
                // other model keeps only its identity.
                let models: Vec<_> = samples.iter().map(|(model, _, _, _)| model).collect();
                tx.execute("DELETE FROM chat_usage_samples WHERE execution_id = ?1 AND substr(sample_id, 1, length(?2)) = ?2 AND (model IS NULL OR model IN (SELECT value FROM json_each(?3)))", params![execution_id, prefix, serde_json::to_string(&models)?])?;
                tx.execute("UPDATE chat_usage_samples SET usage_json = ?3, complete = 0, cost_micros = NULL, cost_currency = NULL WHERE execution_id = ?1 AND substr(sample_id, 1, length(?2)) = ?2", params![execution_id, prefix, serde_json::to_string(&TokenUsage::default())?])?;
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
                    tx.execute("UPDATE chat_usage_samples SET complete = ?3 WHERE execution_id = ?1 AND sample_id = ?2", params![execution_id, sample_id, delta.input_tokens.is_some() && delta.output_tokens.is_some()])?;
                }
            }
            tx.execute("INSERT INTO native_usage_totals (harness, native_scope, totals_json) VALUES (?1, ?2, ?3) ON CONFLICT(harness, native_scope) DO UPDATE SET totals_json = excluded.totals_json", params![harness, native_scope, serde_json::to_string(&totals)?])?;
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
        self.conn.execute("INSERT INTO chat_usage_executions (execution_id, turn_id, harness, report_id, suppressed) VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT(execution_id) DO NOTHING", params![execution_id, turn_id, harness, uuid::Uuid::new_v4().to_string(), !crate::telemetry::accounting_reports_enabled()])?;
        Ok(())
    }

    pub(crate) fn recover_terminal_usage(&self) -> Result<()> {
        let mut stmt = self.conn.prepare("SELECT DISTINCT t.id, t.state FROM chat_usage_executions u JOIN chat_turns t ON t.id = u.turn_id WHERE u.outcome IS NULL AND t.state IN ('completed', 'failed', 'interrupted') AND NOT EXISTS (SELECT 1 FROM chat_turn_leases l WHERE l.chat_session_id = t.session_id)")?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        for (turn_id, state) in rows {
            self.finalize_turn_usage(
                &turn_id,
                match state.as_str() {
                    "completed" => "done",
                    "interrupted" => "cancelled",
                    _ => "failed",
                },
            )?;
        }
        Ok(())
    }

    pub(crate) fn finalize_usage_turns(&self, turn_prefix: &str, outcome: &str) -> Result<()> {
        let turns: Vec<String> = self
            .conn
            .prepare("SELECT DISTINCT turn_id FROM chat_usage_executions WHERE outcome IS NULL AND substr(turn_id, 1, length(?1)) = ?1")?
            .query_map([turn_prefix], |row| row.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        for turn in turns {
            self.finalize_turn_usage(&turn, outcome)?;
        }
        Ok(())
    }

    pub(crate) fn finalize_turn_usage(&self, turn_id: &str, outcome: &str) -> Result<()> {
        let mut stmt = self.conn.prepare("SELECT execution_id, harness, report_id, suppressed FROM chat_usage_executions WHERE turn_id = ?1 AND outcome IS NULL")?;
        let rows = stmt
            .query_map([turn_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, bool>(3)?,
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        for (execution_id, harness, report_id, suppressed) in rows {
            // One write lock from reading samples to closing, so a hook's concurrent sample is
            // either in this report or rejected as late.
            let tx = self.begin_immediate()?;
            let mut samples = self.conn.prepare("SELECT s.model, s.provider, s.usage_json, s.complete, n.identity_json FROM chat_usage_samples s LEFT JOIN native_invocation_identities n ON n.harness = s.harness AND n.call_id = s.sample_id WHERE s.execution_id = ?1 AND substr(s.sample_id, 1, 5) != 'cost:' ORDER BY s.sample_id")?;
            let mut grouped = std::collections::BTreeMap::<
                (Option<String>, Option<String>, [bool; 5]),
                Vec<(TokenUsage, bool)>,
            >::new();
            for row in samples.query_map([&execution_id], |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, bool>(3)?,
                    row.get::<_, Option<String>>(4)?,
                ))
            })? {
                let (model, provider, json, complete, identity) = row?;
                let identity: Option<InvocationIdentity> = identity
                    .map(|json| serde_json::from_str(&json))
                    .transpose()?;
                let model =
                    model.or_else(|| identity.as_ref().map(|identity| identity.model.clone()));
                let provider = provider.or_else(|| identity.and_then(|identity| identity.provider));
                let usage: TokenUsage = serde_json::from_str(&json)?;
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
                    .push((usage, complete));
            }
            // A model seen without tokens joins that model and provider's measured requests, if any.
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
            let (delivery, chat): (Option<String>, Option<String>) = self
                .conn
                .query_row(
                    "SELECT delivery_state, session_id FROM chat_turns WHERE id = ?1",
                    [turn_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?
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
                        measured
                            .into_iter()
                            .try_fold(0u64, |total, value| total.checked_add(value))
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
            drop(samples);
            self.finalize_usage_execution(&execution_id, outcome, reports)?;
            tx.commit()?;
        }
        Ok(())
    }

    /// Callers hold a write transaction.
    fn finalize_usage_execution(
        &self,
        execution_id: &str,
        outcome: &str,
        reports: Vec<(String, serde_json::Value)>,
    ) -> Result<()> {
        let suppressed: Option<bool> = self.conn.query_row("UPDATE chat_usage_executions SET outcome = ?2 WHERE execution_id = ?1 AND outcome IS NULL RETURNING suppressed", params![execution_id, outcome], |row| row.get(0)).optional()?;
        if suppressed == Some(false) {
            for (id, payload) in reports {
                self.stage_telemetry(&id, &payload)?;
            }
        }
        Ok(())
    }

    pub(crate) fn stage_telemetry(
        &self,
        event_id: &str,
        payload: &serde_json::Value,
    ) -> Result<()> {
        self.conn.execute("INSERT INTO telemetry_pending_events (event_id, payload_json) VALUES (?1, ?2) ON CONFLICT(event_id) DO NOTHING", params![event_id, serde_json::to_string(payload)?])?;
        Ok(())
    }

    pub(crate) fn pending_telemetry(&self) -> Result<Vec<(String, serde_json::Value)>> {
        let mut stmt = self.conn.prepare(
            "SELECT event_id, payload_json FROM telemetry_pending_events ORDER BY rowid LIMIT 100",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        rows.map(|row| {
            let (id, json) = row?;
            Ok((id, serde_json::from_str(&json)?))
        })
        .collect()
    }

    pub(crate) fn acknowledge_pending_telemetry(&self, event_id: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM telemetry_pending_events WHERE event_id = ?1",
            [event_id],
        )?;
        Ok(())
    }

    pub(crate) fn purge_pending_telemetry(&self) -> Result<()> {
        let tx = self.begin()?;
        tx.execute("DELETE FROM telemetry_pending_events", [])?;
        tx.execute("UPDATE run_telemetry SET report_json = NULL", [])?;
        tx.execute(
            "UPDATE chat_usage_executions SET suppressed = 1 WHERE outcome IS NULL",
            [],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// One prompt response's samples `(model, counters, complete)`, all or none; a replay of the
    /// response rewrites the same rows.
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
            tx.execute(
                "UPDATE chat_usage_samples SET complete = ?3
                 WHERE execution_id = ?1 AND sample_id = ?2
                   AND EXISTS (SELECT 1 FROM chat_usage_executions WHERE execution_id = ?1 AND outcome IS NULL)",
                params![execution_id, sample_id, complete],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Without a reported cost, the sample's tokens are priced from the model price list when
    /// the agent doesn't price its own and the list has the exact model, else left unpriced.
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
        let written = self.conn.execute("INSERT INTO chat_usage_samples (execution_id, sample_id, harness, model, provider, usage_json, recorded_at) SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?8 WHERE EXISTS (SELECT 1 FROM chat_usage_executions WHERE execution_id = ?1 AND outcome IS NULL) ON CONFLICT(execution_id, sample_id) DO UPDATE SET model = COALESCE(excluded.model, model), provider = COALESCE(excluded.provider, provider), usage_json = CASE WHEN ?7 THEN excluded.usage_json ELSE usage_json END, recorded_at = COALESCE(recorded_at, excluded.recorded_at)", params![execution_id, sample_id, harness, model, provider, serde_json::to_string(usage)?, usage != &TokenUsage::default(), now_ms()])?;
        if written == 0 {
            return Ok(());
        }
        let cost = match cost {
            SampleCost::Reported(cost) => Some(cost.clone()),
            SampleCost::Unreported { .. } if reports_own_cost(harness) => None,
            SampleCost::Unreported { one_request } => {
                // The row's model may have arrived in an earlier or a later report than its tokens.
                let (model, provider, usage): (Option<String>, Option<String>, String) =
                    self.conn.query_row(
                        "SELECT model, provider, usage_json FROM chat_usage_samples WHERE execution_id = ?1 AND sample_id = ?2",
                        params![execution_id, sample_id],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                    )?;
                let usage: TokenUsage = serde_json::from_str(&usage)?;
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
        self.conn.execute(
            "UPDATE chat_usage_samples SET cost_micros = ?3, cost_currency = ?4 WHERE execution_id = ?1 AND sample_id = ?2",
            params![
                execution_id,
                sample_id,
                cost.as_ref().map(|cost| cost.micros as i64),
                cost.as_ref().map(|cost| &cost.currency)
            ],
        )?;
        Ok(())
    }

    /// The turn's share of an ACP session's running cost. It is the turn's whole cost, so the
    /// turn's token samples carry none of their own. A first reading of a restored session
    /// can't be split from its history and records nothing.
    pub(crate) fn record_acp_cost(
        &self,
        execution_id: &str,
        harness: &str,
        native_session: &str,
        total: &Cost,
        restored: bool,
    ) -> Result<()> {
        let tx = self.begin_immediate()?;
        let active: bool = tx.query_row("SELECT EXISTS (SELECT 1 FROM chat_usage_executions WHERE execution_id = ?1 AND outcome IS NULL)", [execution_id], |row| row.get(0))?;
        if !active {
            return Ok(());
        }
        let prefix = format!("acp-cost:{native_session}");
        let stored: Option<AcpCostBaseline> = tx
            .query_row(
                "SELECT totals_json FROM native_usage_baselines WHERE execution_id = ?1 AND prefix = ?2",
                params![harness, prefix],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten()
            .map(|json| serde_json::from_str(&json))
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
        // A total below the last one is a new process counting from zero.
        let spent = before
            .as_ref()
            .map(|before| total.since(before).unwrap_or_else(|| total.clone()));
        let baseline = AcpCostBaseline {
            execution: execution_id.into(),
            total: total.clone(),
            before,
        };
        tx.execute("INSERT INTO native_usage_baselines (execution_id, prefix, totals_json) VALUES (?1, ?2, ?3) ON CONFLICT(execution_id, prefix) DO UPDATE SET totals_json = excluded.totals_json", params![harness, prefix, serde_json::to_string(&baseline)?])?;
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
            tx.execute(
                "UPDATE chat_usage_samples SET cost_micros = 0, cost_currency = ?2 WHERE execution_id = ?1 AND sample_id != 'cost:acp'",
                params![execution_id, spent.currency],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// What a chat's turns have cost so far, per currency.
    pub(crate) fn chat_cost(&self, session_id: &str) -> Result<Vec<Cost>> {
        let mut statement = self.conn.prepare(CHAT_COST)?;
        let late = format!("codex-late:{session_id}:");
        let after_late = format!("codex-late:{session_id};");
        let costs = statement
            .query_map(params![session_id, late, after_late], |row| {
                Ok(Cost {
                    currency: row.get(0)?,
                    micros: row.get::<_, i64>(1)? as u64,
                })
            })?
            .collect::<std::result::Result<_, _>>()?;
        Ok(costs)
    }

    /// The native model id behind the chat's latest reported call, sub-agents included; `None`
    /// when that label names no model, such as Cursor's `Auto`. The chat's configured model is
    /// no substitute: Claude Code's is an alias such as `opus`.
    pub(crate) fn last_reported_chat_model(&self, session_id: &str) -> Result<Option<String>> {
        let latest: Option<(String, String)> = self
            .conn
            .query_row(
                "SELECT s.harness, s.model FROM chat_usage_samples s
                 JOIN chat_usage_executions u ON u.execution_id = s.execution_id
                 JOIN chat_turns t ON t.id = u.turn_id
                 WHERE t.session_id = ?1 AND s.model IS NOT NULL
                 ORDER BY s.rowid DESC LIMIT 1",
                [session_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        Ok(latest.and_then(|(harness, model)| {
            let (attribution, _) = chat_attribution(&harness, Some(&model), true, None);
            (attribution == "exact").then_some(model)
        }))
    }
}
