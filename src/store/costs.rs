use super::*;

/// What a run's backend charges per unit of running time, read when the run launched, or at
/// today's price for a run that finished before orx read prices. A later price change never
/// rewrites it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Quote {
    pub amount_micros: u64,
    pub per: Per,
    pub currency: String,
    /// Where the price came from, such as `huggingface.co`.
    pub source: String,
    /// Unix millis.
    pub quoted_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Per {
    Minute,
    Hour,
}

impl Per {
    pub fn millis(self) -> u64 {
        match self {
            Self::Minute => 60_000,
            Self::Hour => 3_600_000,
        }
    }
}

/// A run on a backend that bills for running time, as spend reads it.
pub(crate) struct BilledRun {
    pub backend: String,
    pub finished: bool,
    /// Unix millis; None until the payload runs.
    pub started_at: Option<i64>,
    /// Unix millis; for a finished run, its end or its last update.
    pub ended_at: Option<i64>,
    /// None when the price couldn't be read, or was stored in a form this version can't read.
    pub quote: Option<Quote>,
    /// What the provider billed for the whole run, which replaces the quote's estimate.
    pub billed: Option<Cost>,
}

/// A finished run whose provider bill hasn't been read.
pub(crate) struct UnbilledRun {
    pub id: String,
    /// The launch's `options.app`, the Modal app it ran in.
    pub app: Option<String>,
    /// Unix millis.
    pub created_at: i64,
    /// Unix millis; its end or its last update.
    pub ended_at: i64,
}

/// One usage sample as spend reads it.
pub(crate) struct SpentSample {
    pub harness: String,
    /// The chat's agent profile when it still runs this agent; None for the user's own sign-in,
    /// an agent the chat switched away from, or a chat that is gone.
    pub profile: Option<String>,
    /// `YYYY-MM-DD` in local time.
    pub day: String,
    pub usage: TokenUsage,
    pub cost: Option<Cost>,
}

impl Store {
    /// Records the run's quote unless it already has one.
    pub(crate) fn record_run_price(&self, run_id: &str, quote: &Quote) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE runs SET price_json = ?2 WHERE id = ?1 AND price_json IS NULL",
            params![run_id, serde_json::to_string(quote)?],
        )? > 0)
    }

    /// Records what the run's provider billed unless that is already recorded.
    pub(crate) fn record_run_bill(&self, run_id: &str, billed: &Cost) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE runs SET billed_json = ?2 WHERE id = ?1 AND billed_json IS NULL",
            params![run_id, serde_json::to_string(billed)?],
        )? > 0)
    }

    /// Finished runs of `kind` that ended at or after `since` and have no bill yet.
    pub(crate) fn unbilled_runs(&self, kind: &str, since: i64) -> Result<Vec<UnbilledRun>> {
        let mut statement = self.conn.prepare(
            "SELECT id, status, json_extract(launch_spec, '$.options.app'), created_at,
                    COALESCE(ended_at, updated_at)
             FROM runs
             WHERE json_extract(launch_spec, '$.kind') = ?1 AND billed_json IS NULL
               AND COALESCE(ended_at, updated_at) >= ?2",
        )?;
        let rows = statement.query_map(params![kind, since], |row| {
            Ok((
                row.get::<_, String>(1)?,
                UnbilledRun {
                    id: row.get(0)?,
                    app: row.get(2)?,
                    created_at: row.get(3)?,
                    ended_at: row.get(4)?,
                },
            ))
        })?;
        let mut runs = Vec::new();
        for row in rows {
            let (status, run) = row?;
            if crate::local::is_terminal(&status) {
                runs.push(run);
            }
        }
        Ok(runs)
    }

    /// Finished runs of `kinds` that ran and have no price.
    pub(crate) fn unpriced_finished(&self, kinds: &[&str]) -> Result<Vec<String>> {
        let mut statement = self.conn.prepare(
            "SELECT id, status FROM runs
             WHERE price_json IS NULL AND started_at IS NOT NULL
               AND json_extract(launch_spec, '$.kind') IN (SELECT value FROM json_each(?1))",
        )?;
        let rows = statement.query_map([serde_json::to_string(kinds)?], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut runs = Vec::new();
        for row in rows {
            let (id, status) = row?;
            if crate::local::is_terminal(&status) {
                runs.push(id);
            }
        }
        Ok(runs)
    }

    /// The launch intent of a run that has no price yet.
    pub(crate) fn unpriced_launch(&self, run_id: &str) -> Result<Option<LaunchSpec>> {
        let launch: Option<String> = self
            .conn
            .query_row(
                "SELECT launch_spec FROM runs WHERE id = ?1 AND price_json IS NULL",
                [run_id],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        Ok(launch.map(|json| serde_json::from_str(&json)).transpose()?)
    }

    /// Runs on `backends` still running at or after `since`, or only the ones `chat` launched.
    pub(crate) fn billed_runs(
        &self,
        backends: &[&str],
        since: i64,
        chat: Option<&str>,
    ) -> Result<Vec<BilledRun>> {
        let mut statement = self.conn.prepare(
            "SELECT kind, status, started_at, COALESCE(ended_at, updated_at), price_json, billed_json FROM (
                 SELECT COALESCE(json_extract(launch_spec, '$.kind'),
                                 json_extract(backend_json, '$.handle.descriptor.kind'),
                                 json_extract(backend_json, '$.kind')) AS kind,
                        status, started_at, ended_at, updated_at, price_json, billed_json,
                        chat_session_id
                 FROM runs
                 WHERE (?3 IS NULL OR chat_session_id = ?3)
                   AND (ended_at IS NULL OR ended_at >= ?2)
             ) WHERE kind IN (SELECT value FROM json_each(?1))",
        )?;
        let rows = statement.query_map(
            params![serde_json::to_string(backends)?, since, chat],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                    row.get::<_, Option<i64>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, Option<String>>(5)?,
                ))
            },
        )?;
        let mut runs = Vec::new();
        for row in rows {
            let (backend, status, started_at, ended_at, price, billed) = row?;
            let finished = crate::local::is_terminal(&status);
            runs.push(BilledRun {
                backend,
                finished,
                started_at,
                ended_at: ended_at.filter(|_| finished),
                quote: price.and_then(|json| serde_json::from_str(&json).ok()),
                billed: billed.and_then(|json| serde_json::from_str(&json).ok()),
            });
        }
        Ok(runs)
    }

    /// Usage samples recorded in `[from, to)`. A sample from before samples had a time takes its
    /// turn's.
    pub(crate) fn spent_samples(&self, from: i64, to: i64) -> Result<Vec<SpentSample>> {
        let mut statement = self.conn.prepare(
            "SELECT s.harness, date(s.recorded_at / 1000, 'unixepoch', 'localtime'),
                    s.usage_json, s.cost_micros, s.cost_currency,
                    CASE WHEN c.harness = s.harness THEN c.profile_id END
             FROM chat_usage_samples s
             LEFT JOIN chat_usage_executions u ON u.execution_id = s.execution_id
             LEFT JOIN chat_turns t ON t.id = u.turn_id
             -- A late Codex turn, `codex-late:<chat>:<thread>:<turn>`, has no chat_turns row.
             LEFT JOIN chat_sessions c ON c.id = COALESCE(t.session_id, CASE
                 WHEN u.turn_id LIKE 'codex-late:%'
                 THEN substr(u.turn_id, 12, instr(substr(u.turn_id, 12), ':') - 1) END)
             WHERE s.recorded_at >= ?1 AND s.recorded_at < ?2
             UNION ALL
             SELECT s.harness, date(t.created_at / 1000, 'unixepoch', 'localtime'),
                    s.usage_json, s.cost_micros, s.cost_currency,
                    CASE WHEN c.harness = s.harness THEN c.profile_id END
             FROM chat_usage_samples s
             JOIN chat_usage_executions u ON u.execution_id = s.execution_id
             JOIN chat_turns t ON t.id = u.turn_id
             LEFT JOIN chat_sessions c ON c.id = t.session_id
             WHERE s.recorded_at IS NULL AND t.created_at >= ?1 AND t.created_at < ?2",
        )?;
        let rows = statement.query_map(params![from, to], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<i64>>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<String>>(5)?,
            ))
        })?;
        let mut samples = Vec::new();
        for row in rows {
            let (harness, day, usage, micros, currency, profile) = row?;
            samples.push(SpentSample {
                harness,
                profile,
                day,
                usage: serde_json::from_str(&usage)?,
                cost: micros.zip(currency).map(|(micros, currency)| Cost {
                    micros: micros as u64,
                    currency,
                }),
            });
        }
        Ok(samples)
    }

    /// The machine's local date `offset` days from `now`, and the Unix millis of its midnight.
    pub(crate) fn local_day(&self, now: i64, offset: i64) -> Result<(String, i64)> {
        let shift = format!("{offset} days");
        Ok(self.conn.query_row(
            "SELECT date(?1 / 1000, 'unixepoch', 'localtime', ?2),
                    CAST(strftime('%s', date(?1 / 1000, 'unixepoch', 'localtime', ?2), 'utc') AS INTEGER) * 1000",
            params![now, shift],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?)
    }
}
