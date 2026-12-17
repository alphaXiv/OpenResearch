use super::RunsDb;
use diesel::prelude::*;
use diesel::sqlite::expression::dsl::json_extract_string;
use diesel::OptionalExtension;
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;
use store::schema::runs;
use store::LaunchSpec;
use system::error::{anyhow, Result};
use system::usage::{Cost, TokenUsage};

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
    pub harness: agents::Harness,
    pub profile: Option<String>,
    pub day: String,
    pub usage: TokenUsage,
    pub cost: Option<Cost>,
}

impl RunsDb<'_> {
    pub fn record_run_price(self, run_id: &str, quote: &impl Serialize) -> Result<bool> {
        Ok(
            diesel::update(runs::table.find(run_id).filter(runs::price_json.is_null()))
                .set(runs::price_json.eq(serde_json::to_value(quote)?))
                .execute(&mut *self.conn())?
                > 0,
        )
    }

    pub fn record_run_bill(self, run_id: &str, billed: &Cost) -> Result<bool> {
        Ok(
            diesel::update(runs::table.find(run_id).filter(runs::billed_json.is_null()))
                .set(runs::billed_json.eq(serde_json::to_value(billed)?))
                .execute(&mut *self.conn())?
                > 0,
        )
    }

    pub fn unbilled_runs(self, kind: &str, since: i64) -> Result<Vec<UnbilledRun>> {
        let ended = store_sql::coalesce(runs::ended_at, runs::updated_at);
        let rows = runs::table
            .filter(json_extract_string(runs::launch_spec, "$.kind").eq(kind))
            .filter(runs::billed_json.is_null())
            .filter(ended.ge(since))
            .select((
                runs::id,
                runs::status,
                json_extract_string(runs::launch_spec, "$.options.app"),
                runs::created_at,
                ended,
            ))
            .load::<(String, String, Option<String>, i64, i64)>(&mut *self.conn())?;
        Ok(rows
            .into_iter()
            .filter(|(_, status, ..)| super::is_terminal_status(status))
            .map(|(id, _, app, created_at, ended_at)| UnbilledRun {
                id,
                app,
                created_at,
                ended_at,
            })
            .collect())
    }

    pub fn unpriced_finished(self, kinds: &[&str]) -> Result<Vec<String>> {
        let rows: Vec<(String, String)> = runs::table
            .filter(runs::price_json.is_null())
            .filter(runs::started_at.is_not_null())
            .filter(json_extract_string(runs::launch_spec, "$.kind").eq_any(kinds.iter().copied()))
            .select((runs::id, runs::status))
            .load(&mut *self.conn())?;
        Ok(rows
            .into_iter()
            .filter(|(_, status)| super::is_terminal_status(status))
            .map(|(id, _)| id)
            .collect())
    }

    pub fn unpriced_launch(self, run_id: &str) -> Result<Option<LaunchSpec>> {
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
        self,
        backends: &[&str],
        since: i64,
        chat: Option<&str>,
    ) -> Result<Vec<BilledRun<Q>>> {
        let kind = store_sql::coalesce_nullable(
            json_extract_string(runs::launch_spec, "$.kind"),
            store_sql::coalesce_nullable(
                json_extract_string(runs::backend_json, "$.handle.descriptor.kind"),
                json_extract_string(runs::backend_json, "$.kind"),
            ),
        );
        let mut query = runs::table
            .filter(kind.eq_any(backends.iter().copied()))
            .filter(runs::ended_at.is_null().or(runs::ended_at.ge(since)))
            .into_boxed();
        if let Some(chat) = chat {
            query = query.filter(runs::chat_session_id.eq(chat));
        }
        let rows = query
            .select((
                runs::id,
                kind,
                runs::created_at,
                runs::status,
                runs::started_at,
                store_sql::coalesce(runs::ended_at, runs::updated_at),
                runs::price_json,
                runs::billed_json,
            ))
            .load::<(
                String,
                Option<String>,
                i64,
                String,
                Option<i64>,
                i64,
                Option<Value>,
                Option<Value>,
            )>(&mut *self.conn())?;
        Ok(rows
            .into_iter()
            .filter_map(
                |(id, kind, created_at, status, started_at, ended_at, price, billed)| {
                    let finished = super::is_terminal_status(&status);
                    Some(BilledRun {
                        id,
                        backend: kind?,
                        created_at,
                        finished,
                        started_at,
                        ended_at: finished.then_some(ended_at),
                        quote: price.and_then(|json| serde_json::from_value(json).ok()),
                        billed: billed.and_then(|json| serde_json::from_value(json).ok()),
                    })
                },
            )
            .collect())
    }

    pub fn spent_samples(self, from: i64, to: i64) -> Result<Vec<SpentSample>> {
        use store::schema::{
            chat_sessions, chat_turns, chat_usage_executions as executions,
            chat_usage_samples as samples,
        };
        type Row = (
            agents::Harness,
            Option<String>,
            Value,
            Option<i64>,
            Option<String>,
            Option<String>,
        );
        let mut conn = self.conn();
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
                    turn.get(..11)
                        .filter(|prefix| prefix.eq_ignore_ascii_case("codex-late:"))?;
                    let rest = &turn[11..];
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
            .load::<Row>(&mut *conn)?;
        let rows = recorded.chain(unrecorded).collect::<Vec<Row>>();
        let chats = chat_sessions::table
            .filter(chat_sessions::id.eq_any(rows.iter().filter_map(|row| row.5.as_ref())))
            .select((
                chat_sessions::id,
                chat_sessions::harness,
                chat_sessions::profile_id,
            ))
            .load::<(String, agents::Harness, Option<String>)>(&mut *conn)?
            .into_iter()
            .map(|(id, harness, profile)| (id, (harness, profile)))
            .collect::<std::collections::HashMap<_, _>>();
        rows.into_iter()
            .map(|(harness, day, usage, micros, currency, chat)| {
                let profile = chat
                    .and_then(|chat| chats.get(&chat))
                    .filter(|(chat_harness, _)| *chat_harness == harness)
                    .and_then(|(_, profile)| profile.clone());
                Ok(SpentSample {
                    day: day.ok_or_else(|| anyhow!("A usage sample has no recorded day"))?,
                    harness,
                    profile,
                    usage: serde_json::from_value(usage)?,
                    cost: micros.zip(currency).map(|(micros, currency)| Cost {
                        micros: micros as u64,
                        currency,
                    }),
                })
            })
            .collect()
    }

    pub fn local_day(self, now: i64, offset: i64) -> Result<(String, i64)> {
        let shift = format!("{offset} days");
        let date = || store_sql::date_shifted(now / 1000, "unixepoch", "localtime", shift.clone());
        let (day, start) = diesel::select((date(), store_sql::strftime("%s", date(), "utc")))
            .get_result::<(Option<String>, Option<String>)>(&mut *self.conn())?;
        let day = day.ok_or_else(|| anyhow!("SQLite could not compute the local day for {now}"))?;
        let start = start
            .and_then(|start| start.parse::<i64>().ok())
            .ok_or_else(|| anyhow!("SQLite could not compute when {day} starts"))?;
        Ok((day, start * 1000))
    }
}
