use diesel::dsl::sql;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Jsonb, Nullable, Text};
use diesel::OptionalExtension;
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;

use super::rows::Lossy;
use super::schema::runs;
use super::{Cost, LaunchSpec, Store, TokenUsage};
use system::error::Result;

pub struct BilledRun<Q> {
    pub id: String,
    pub backend: String,
    pub created_at: i64,
    pub finished: bool,
    pub started_at: Option<i64>,
    pub ended_at: Option<i64>,
    pub quote: Option<Q>,
    pub billed: Option<Cost>,
}

pub struct UnbilledRun {
    pub id: String,
    pub app: Option<String>,
    pub created_at: i64,
    pub ended_at: i64,
}

pub struct SpentSample {
    pub executor: bool,
    pub harness: String,
    pub profile: Option<String>,
    pub day: String,
    pub usage: TokenUsage,
    pub cost: Option<Cost>,
}

#[derive(QueryableByName)]
struct UnbilledRow {
    #[diesel(sql_type = Text)]
    id: String,
    #[diesel(sql_type = Text)]
    status: String,
    #[diesel(sql_type = Nullable<Text>)]
    app: Option<String>,
    #[diesel(sql_type = BigInt)]
    created_at: i64,
    #[diesel(sql_type = BigInt)]
    ended_at: i64,
}

#[derive(QueryableByName)]
struct BilledRow<Q: DeserializeOwned> {
    #[diesel(sql_type = Text)]
    id: String,
    #[diesel(sql_type = Text)]
    kind: String,
    #[diesel(sql_type = BigInt)]
    created_at: i64,
    #[diesel(sql_type = Text)]
    status: String,
    #[diesel(sql_type = Nullable<BigInt>)]
    started_at: Option<i64>,
    #[diesel(sql_type = Nullable<BigInt>)]
    ended_at: Option<i64>,
    #[diesel(sql_type = Nullable<Jsonb>)]
    price_json: Lossy<Option<Q>>,
    #[diesel(sql_type = Nullable<Jsonb>)]
    billed_json: Lossy<Option<Cost>>,
}

#[derive(QueryableByName)]
struct SpentRow {
    #[diesel(sql_type = diesel::sql_types::Bool)]
    executor: bool,
    #[diesel(sql_type = Text)]
    harness: String,
    #[diesel(sql_type = Text)]
    day: String,
    #[diesel(sql_type = Jsonb)]
    usage_json: Value,
    #[diesel(sql_type = Nullable<BigInt>)]
    cost_micros: Option<i64>,
    #[diesel(sql_type = Nullable<Text>)]
    cost_currency: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    profile: Option<String>,
}

#[derive(QueryableByName)]
struct LocalDay {
    #[diesel(sql_type = Text)]
    day: String,
    #[diesel(sql_type = BigInt)]
    start: i64,
}

impl Store {
    pub fn record_run_price(&self, run_id: &str, quote: &impl Serialize) -> Result<bool> {
        Ok(
            diesel::update(runs::table.find(run_id).filter(runs::price_json.is_null()))
                .set(runs::price_json.eq(serde_json::to_value(quote)?))
                .execute(&mut *self.conn())?
                > 0,
        )
    }

    pub fn record_run_bill(&self, run_id: &str, billed: &Cost) -> Result<bool> {
        Ok(
            diesel::update(runs::table.find(run_id).filter(runs::billed_json.is_null()))
                .set(runs::billed_json.eq(serde_json::to_value(billed)?))
                .execute(&mut *self.conn())?
                > 0,
        )
    }

    pub fn unbilled_runs(&self, kind: &str, since: i64) -> Result<Vec<UnbilledRun>> {
        let rows = diesel::sql_query(
            "SELECT id, status, json_extract(launch_spec, '$.options.app') AS app, created_at,
                    COALESCE(ended_at, updated_at) AS ended_at
             FROM runs
             WHERE json_extract(launch_spec, '$.kind') = ?1 AND billed_json IS NULL
               AND COALESCE(ended_at, updated_at) >= ?2",
        )
        .bind::<Text, _>(kind)
        .bind::<BigInt, _>(since)
        .load::<UnbilledRow>(&mut *self.conn())?;
        Ok(rows
            .into_iter()
            .filter(|row| super::is_terminal_status(&row.status))
            .map(|row| UnbilledRun {
                id: row.id,
                app: row.app,
                created_at: row.created_at,
                ended_at: row.ended_at,
            })
            .collect())
    }

    pub fn unpriced_finished(&self, kinds: &[&str]) -> Result<Vec<String>> {
        let rows: Vec<(String, String)> = runs::table
            .filter(runs::price_json.is_null())
            .filter(runs::started_at.is_not_null())
            .filter(
                sql::<Nullable<Text>>("json_extract(launch_spec, '$.kind')")
                    .eq_any(kinds.iter().copied()),
            )
            .select((runs::id, runs::status))
            .load(&mut *self.conn())?;
        Ok(rows
            .into_iter()
            .filter(|(_, status)| super::is_terminal_status(status))
            .map(|(id, _)| id)
            .collect())
    }

    pub fn unpriced_launch(&self, run_id: &str) -> Result<Option<LaunchSpec>> {
        let launch: Option<Value> = runs::table
            .find(run_id)
            .filter(runs::price_json.is_null())
            .select(runs::launch_spec)
            .first::<Option<Value>>(&mut *self.conn())
            .optional()?
            .flatten();
        Ok(launch.map(serde_json::from_value).transpose()?)
    }

    pub fn billed_runs<Q: DeserializeOwned + 'static>(
        &self,
        backends: &[&str],
        since: i64,
        chat: Option<&str>,
    ) -> Result<Vec<BilledRun<Q>>> {
        let rows = diesel::sql_query(
            "SELECT id, kind, created_at, status, started_at, COALESCE(ended_at, updated_at) AS ended_at, price_json, billed_json FROM (
                 SELECT id, created_at, COALESCE(json_extract(launch_spec, '$.kind'),
                                 json_extract(backend_json, '$.handle.descriptor.kind'),
                                 json_extract(backend_json, '$.kind')) AS kind,
                        status, started_at, ended_at, updated_at, price_json, billed_json,
                        chat_session_id
                 FROM runs
                 WHERE (?3 IS NULL OR chat_session_id = ?3)
                   AND (ended_at IS NULL OR ended_at >= ?2)
             ) WHERE kind IN (SELECT value FROM json_each(?1))",
        )
        .bind::<Text, _>(serde_json::to_string(backends)?)
        .bind::<BigInt, _>(since)
        .bind::<Nullable<Text>, _>(chat)
        .load::<BilledRow<Q>>(&mut *self.conn())?;
        Ok(rows
            .into_iter()
            .map(|row| {
                let finished = super::is_terminal_status(&row.status);
                BilledRun {
                    id: row.id,
                    backend: row.kind,
                    created_at: row.created_at,
                    finished,
                    started_at: row.started_at,
                    ended_at: row.ended_at.filter(|_| finished),
                    quote: row.price_json.0,
                    billed: row.billed_json.0,
                }
            })
            .collect())
    }

    pub fn spent_samples(&self, from: i64, to: i64) -> Result<Vec<SpentSample>> {
        let rows = diesel::sql_query(
            "SELECT coalesce(c.experiment_executor, 0) AS executor, s.harness, date(s.recorded_at / 1000, 'unixepoch', 'localtime') AS day,
                    s.usage_json, s.cost_micros, s.cost_currency,
                    CASE WHEN c.harness = s.harness THEN c.profile_id END AS profile
             FROM chat_usage_samples s
             LEFT JOIN chat_usage_executions u ON u.execution_id = s.execution_id
             LEFT JOIN chat_turns t ON t.id = u.turn_id
             -- A late Codex turn, `codex-late:<chat>:<thread>:<turn>`, has no chat_turns row.
             LEFT JOIN chat_sessions c ON c.id = COALESCE(t.session_id, CASE
                 WHEN u.turn_id LIKE 'codex-late:%'
                 THEN substr(u.turn_id, 12, instr(substr(u.turn_id, 12), ':') - 1) END)
             WHERE s.recorded_at >= ?1 AND s.recorded_at < ?2
             UNION ALL
             SELECT coalesce(c.experiment_executor, 0) AS executor, s.harness, date(t.created_at / 1000, 'unixepoch', 'localtime') AS day,
                    s.usage_json, s.cost_micros, s.cost_currency,
                    CASE WHEN c.harness = s.harness THEN c.profile_id END AS profile
             FROM chat_usage_samples s
             JOIN chat_usage_executions u ON u.execution_id = s.execution_id
             JOIN chat_turns t ON t.id = u.turn_id
             LEFT JOIN chat_sessions c ON c.id = t.session_id
             WHERE s.recorded_at IS NULL AND t.created_at >= ?1 AND t.created_at < ?2",
        )
        .bind::<BigInt, _>(from)
        .bind::<BigInt, _>(to)
        .load::<SpentRow>(&mut *self.conn())?;
        rows.into_iter()
            .map(|row| {
                Ok(SpentSample {
                    executor: row.executor,
                    harness: row.harness,
                    profile: row.profile,
                    day: row.day,
                    usage: serde_json::from_value(row.usage_json)?,
                    cost: row
                        .cost_micros
                        .zip(row.cost_currency)
                        .map(|(micros, currency)| Cost {
                            micros: micros as u64,
                            currency,
                        }),
                })
            })
            .collect()
    }

    pub fn watcher_tokens(&self, from: i64, to: i64) -> Result<Vec<TokenUsage>> {
        use crate::schema::watch_looks as looks;
        looks::table
            .filter(looks::created_at.ge(from))
            .filter(looks::created_at.lt(to))
            .filter(looks::usage_json.is_not_null())
            .select(looks::usage_json.assume_not_null())
            .load::<Value>(&mut *self.conn())?
            .into_iter()
            .map(|v| Ok(serde_json::from_value(v)?))
            .collect()
    }

    pub fn local_day(&self, now: i64, offset: i64) -> Result<(String, i64)> {
        let shift = format!("{offset} days");
        let day = diesel::sql_query(
            "SELECT date(?1 / 1000, 'unixepoch', 'localtime', ?2) AS day,
                    CAST(strftime('%s', date(?1 / 1000, 'unixepoch', 'localtime', ?2), 'utc') AS INTEGER) * 1000 AS start",
        )
        .bind::<BigInt, _>(now)
        .bind::<Text, _>(shift)
        .get_result::<LocalDay>(&mut *self.conn())?;
        Ok((day.day, day.start))
    }
}
