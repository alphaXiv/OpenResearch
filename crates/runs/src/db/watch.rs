use super::schema::{runs, watch_auth_refusals, watch_counts, watch_look_runs, watch_looks};
use super::NoticeTarget;
use super::RunsDb;
use super::{NewFlag, Raise};
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};
use diesel::sqlite::Sqlite;
use diesel::OptionalExtension;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::collections::BTreeSet;
use store::rows::Lossy;
use system::error::{anyhow, Result};

#[derive(Debug, Clone, PartialEq, Queryable, Selectable)]
#[diesel(table_name = watch_looks, check_for_backend(Sqlite))]
pub struct WatchLook {
    pub id: i64,
    pub chat_session_id: String,
    pub kind: String,
    pub state: String,
    pub reason: String,
    pub created_at: i64,
    pub done_at: Option<i64>,
    pub summary_template: Option<String>,
    pub summary_text: Option<String>,
    pub usage_json: Option<Value>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Queryable, Selectable)]
#[diesel(table_name = watch_look_runs, check_for_backend(Sqlite))]
pub struct WatchLookRun {
    pub run_id: String,
    pub key: String,
    pub role: String,
    pub result: Option<String>,
    pub template: Option<String>,
    pub text: Option<String>,
    pub whole: Option<f64>,
    #[diesel(column_name = basis_json, deserialize_as = Lossy<Value>)]
    pub basis: Value,
    #[diesel(column_name = cursor_json, deserialize_as = Lossy<Value>)]
    pub cursor: Value,
}

pub struct LookResult {
    pub run_id: String,
    pub result: String,
    pub template: Option<String>,
    pub text: Option<String>,
    pub whole: Option<f64>,
    pub basis: Value,
    pub cursor: Value,
}

pub struct LookOutcome<'a> {
    pub state: &'a str,
    pub usage: Option<Value>,
    pub error: Option<&'a str>,
    pub summary: Option<(&'a str, &'a str, usize)>,
    pub results: &'a [LookResult],
    pub flags: &'a [NewFlag],
}

const TERMINAL_TRIES: i64 = 2;

pub type WatchCount = (String, u64, u64, String);

impl WatchLook {
    pub fn usage<T: DeserializeOwned>(&self) -> Option<T> {
        self.usage_json
            .clone()
            .and_then(|json| serde_json::from_value(json).ok())
    }
}

impl RunsDb<'_> {
    pub fn prepare_watch_look(
        self,
        owners: store::Owners,
        chat_session_id: &str,
        kind: &str,
        reason: &str,
        runs: &[(&str, &str, &str)],
        now: i64,
    ) -> Result<i64> {
        let tx = self.begin_immediate()?;
        if !owners.chats.chat_session_exists(self.0, chat_session_id)? {
            return Err(anyhow!(
                "Cannot record a watcher look for deleted chat {chat_session_id}"
            ));
        }

        for (run, _, _) in runs {
            let exists = diesel::select(diesel::dsl::exists(runs::table.find(run)))
                .get_result::<bool>(&mut *self.conn())?;
            if !exists {
                return Err(anyhow!(
                    "Cannot record a watcher look for deleted run {run}"
                ));
            }
        }

        let id = diesel::insert_into(watch_looks::table)
            .values((
                watch_looks::chat_session_id.eq(chat_session_id),
                watch_looks::kind.eq(kind),
                watch_looks::state.eq("prepared"),
                watch_looks::reason.eq(reason),
                watch_looks::created_at.eq(now),
            ))
            .returning(watch_looks::id)
            .get_result::<i64>(&mut *self.conn())?;
        for (run_id, key, role) in runs {
            diesel::insert_into(watch_look_runs::table)
                .values((
                    watch_look_runs::look_id.eq(id),
                    watch_look_runs::run_id.eq(run_id),
                    watch_look_runs::key.eq(key),
                    watch_look_runs::role.eq(role),
                ))
                .execute(&mut *self.conn())?;
        }
        tx.commit()?;
        Ok(id)
    }

    pub fn split_watch_look(self, id: i64) -> Result<()> {
        let tx = self.begin_immediate()?;
        let runs = self.watch_look_runs(id)?;
        let Some(look) = self
            .watch_look(id)?
            .filter(|look| look.state == "prepared" && runs.len() > 1)
        else {
            return Ok(());
        };

        let half = diesel::insert_into(watch_looks::table)
            .values((
                watch_looks::chat_session_id.eq(look.chat_session_id),
                watch_looks::kind.eq(look.kind),
                watch_looks::state.eq(look.state),
                watch_looks::reason.eq(look.reason),
                watch_looks::created_at.eq(look.created_at),
            ))
            .returning(watch_looks::id)
            .get_result::<i64>(&mut *self.conn())?;
        let moved = runs[runs.len().div_ceil(2)..].iter().map(|run| &run.run_id);
        diesel::update(
            watch_look_runs::table
                .filter(watch_look_runs::look_id.eq(id))
                .filter(watch_look_runs::run_id.eq_any(moved)),
        )
        .set(watch_look_runs::look_id.eq(half))
        .execute(&mut *self.conn())?;
        tx.commit()
    }

    pub fn watch_look_sent(self, id: i64) -> Result<bool> {
        Ok(diesel::update(
            watch_looks::table
                .filter(watch_looks::id.eq(id))
                .filter(watch_looks::state.eq("prepared"))
                .filter(account::run_watching()),
        )
        .set(watch_looks::state.eq("sent"))
        .execute(&mut *self.conn())?
            > 0)
    }

    pub fn finish_watch_look(
        self,
        owners: store::Owners,
        id: i64,
        now: i64,
        outcome: LookOutcome,
    ) -> Result<()> {
        let LookOutcome {
            state,
            usage,
            error,
            summary,
            results,
            flags,
        } = outcome;
        let tx = self.begin_immediate()?;
        let runs = self.watch_look_runs(id)?;
        let summary = summary.filter(|&(_, _, size)| size == runs.len());
        let updated = diesel::update(watch_looks::table.find(id))
            .set((
                watch_looks::state.eq(state),
                watch_looks::done_at.eq(now),
                watch_looks::usage_json.eq(usage),
                watch_looks::error.eq(error),
                watch_looks::summary_template.eq(summary.map(|s| s.0)),
                watch_looks::summary_text.eq(summary.map(|s| s.1)),
            ))
            .execute(&mut *self.conn())?;
        if updated == 0 {
            return Ok(());
        }

        let flags = flags
            .iter()
            .filter(|flag| runs.iter().any(|row| row.run_id == flag.run_id));
        let raised = self.append_flags(owners, flags.clone(), now)?;
        let mut noted = BTreeSet::new();
        for (flag, raise) in flags.zip(raised) {
            if raise == Raise::Stopped {
                noted.insert(flag.run_id.as_str());
                continue;
            }
            if raise != Raise::Waits {
                continue;
            }
            let events = self.run_flag_events(&flag.run_id)?;
            let open = super::open_flag(&events).expect("Raise::Waits requires an open flag");
            let body = serde_json::json!({
                "flagId": open,
                "lookId": flag.body["lookId"],
                "text": flag.body["text"],
                "evidence": flag.body["evidence"],
            });
            self.append_monitor_event(&flag.run_id, "noted", now, &body)?;
            for (chat, wake) in &flag.noted {
                let dedupe = format!("noted:{id}");
                self.insert_flag_wake(
                    owners,
                    NoticeTarget {
                        run: &flag.run_id,
                        chat,
                    },
                    open,
                    &dedupe,
                    wake,
                    now,
                )?;
            }
            noted.insert(flag.run_id.as_str());
        }
        for result in results {
            diesel::update(watch_look_runs::table.find((id, &result.run_id)))
                .set((
                    watch_look_runs::result.eq(match result.result.as_str() {
                        "flag" if noted.contains(result.run_id.as_str()) => "line",
                        said => said,
                    }),
                    watch_look_runs::template.eq(&result.template),
                    watch_look_runs::text.eq(&result.text),
                    watch_look_runs::whole.eq(result.whole),
                    watch_look_runs::basis_json.eq(&result.basis),
                    watch_look_runs::cursor_json.eq(&result.cursor),
                ))
                .execute(&mut *self.conn())?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn recover_watch_looks(self, now: i64) -> Result<Vec<WatchLook>> {
        let tx = self.begin_immediate()?;
        diesel::update(
            watch_look_runs::table
                .filter(watch_look_runs::result.is_null())
                .filter(
                    watch_look_runs::look_id.eq_any(
                        watch_looks::table
                            .filter(watch_looks::state.eq("sent"))
                            .select(watch_looks::id),
                    ),
                ),
        )
        .set(watch_look_runs::result.eq("interrupted"))
        .execute(&mut *self.conn())?;
        diesel::update(watch_looks::table.filter(watch_looks::state.eq("sent")))
            .set((
                watch_looks::state.eq("interrupted"),
                watch_looks::done_at.eq(now),
            ))
            .execute(&mut *self.conn())?;
        tx.commit()?;
        Ok(watch_looks::table
            .filter(watch_looks::state.eq("prepared"))
            .order(watch_looks::id)
            .select(WatchLook::as_select())
            .load(&mut *self.conn())?)
    }

    pub fn prepared_watch_looks(self, chat_session_id: &str) -> Result<Vec<WatchLook>> {
        Ok(watch_looks::table
            .filter(watch_looks::chat_session_id.eq(chat_session_id))
            .filter(watch_looks::state.eq("prepared"))
            .order(watch_looks::id)
            .select(WatchLook::as_select())
            .load(&mut *self.conn())?)
    }

    pub fn prepared_watch_looks_chats(self) -> Result<Vec<String>> {
        Ok(watch_looks::table
            .filter(watch_looks::state.eq("prepared"))
            .select(watch_looks::chat_session_id)
            .distinct()
            .load(&mut *self.conn())?)
    }

    pub fn watch_look(self, id: i64) -> Result<Option<WatchLook>> {
        Ok(watch_looks::table
            .find(id)
            .select(WatchLook::as_select())
            .first(&mut *self.conn())
            .optional()?)
    }

    pub fn watch_look_runs(self, look_id: i64) -> Result<Vec<WatchLookRun>> {
        Ok(watch_look_runs::table
            .filter(watch_look_runs::look_id.eq(look_id))
            .order(watch_look_runs::key)
            .select(WatchLookRun::as_select())
            .load(&mut *self.conn())?)
    }

    pub fn run_watch_looks(
        self,
        run_id: &str,
        limit: usize,
    ) -> Result<Vec<(WatchLook, WatchLookRun)>> {
        let mut looks = watch_look_runs::table
            .inner_join(watch_looks::table)
            .filter(watch_look_runs::run_id.eq(run_id))
            .order(watch_looks::id.desc())
            .limit(i64::try_from(limit)?)
            .select((WatchLook::as_select(), WatchLookRun::as_select()))
            .load(&mut *self.conn())?;
        looks.reverse();
        Ok(looks)
    }

    pub fn watch_look_company(self, run_id: &str) -> Result<Vec<(i64, Option<String>)>> {
        use super::schema::local_experiments;
        let subject_looks = watch_look_runs::table
            .filter(watch_look_runs::run_id.eq(run_id))
            .select(watch_look_runs::look_id)
            .load::<i64>(&mut *self.conn())?;
        let rows = watch_look_runs::table
            .left_join(runs::table)
            .left_join(local_experiments::table.on(local_experiments::id.eq(runs::experiment_id)))
            .filter(watch_look_runs::look_id.eq_any(&subject_looks))
            .filter(watch_look_runs::run_id.ne(run_id))
            .order((watch_look_runs::look_id, watch_look_runs::key))
            .select((
                watch_look_runs::look_id,
                local_experiments::title.nullable(),
                local_experiments::slug.nullable(),
                runs::experiment_id.nullable(),
            ))
            .load::<(i64, Option<String>, Option<String>, Option<String>)>(&mut *self.conn())?;
        Ok(rows
            .into_iter()
            .map(|(look_id, title, slug, experiment_id)| {
                let label = title
                    .map(|title| title.trim_matches(' ').to_string())
                    .filter(|title| !title.is_empty())
                    .or(slug)
                    .or(experiment_id);
                (look_id, label)
            })
            .collect())
    }

    pub fn run_watch_version(self, run_id: &str) -> Result<String> {
        let (look, results, lines, counts) = diesel::select((
            watch_look_runs::table
                .filter(watch_look_runs::run_id.eq(run_id))
                .select(diesel::dsl::max(watch_look_runs::look_id))
                .single_value(),
            watch_look_runs::table
                .filter(watch_look_runs::run_id.eq(run_id))
                .select(diesel::dsl::count(watch_look_runs::result))
                .single_value(),
            watch_counts::table
                .filter(watch_counts::run_id.eq(run_id))
                .select(store_sql::sum_bigint(watch_counts::lines.nullable()))
                .single_value(),
            watch_counts::table
                .filter(watch_counts::run_id.eq(run_id))
                .select(diesel::dsl::count_star())
                .single_value(),
        ))
        .get_result::<(Option<i64>, Option<i64>, Option<i64>, Option<i64>)>(&mut *self.conn())?;
        Ok(format!(
            "{}:{}:{}:{}",
            look.unwrap_or(0),
            results.unwrap_or(0),
            lines.unwrap_or(0),
            counts.unwrap_or(0)
        ))
    }

    pub fn chat_has_watch_look_since(self, chat: &str, since: i64) -> Result<bool> {
        Ok(diesel::select(diesel::dsl::exists(
            watch_looks::table
                .filter(watch_looks::chat_session_id.eq(chat))
                .filter(
                    watch_looks::created_at
                        .ge(since)
                        .or(watch_looks::state.eq_any(["prepared", "sent"])),
                ),
        ))
        .get_result(&mut *self.conn())?)
    }

    pub fn chat_watch_looks(self, chat_session_id: &str, since: i64) -> Result<Vec<WatchLook>> {
        Ok(watch_looks::table
            .filter(watch_looks::chat_session_id.eq(chat_session_id))
            .filter(
                watch_looks::created_at
                    .ge(since)
                    .or(watch_looks::state.eq_any(["prepared", "sent"])),
            )
            .order(watch_looks::id)
            .select(WatchLook::as_select())
            .load(&mut *self.conn())?)
    }

    pub fn watch_auth_refusal(
        self,
        harness: &agents::Harness,
        profile: Option<&str>,
    ) -> Result<Option<String>> {
        Ok(watch_auth_refusals::table
            .find((harness, profile.unwrap_or_default()))
            .select(watch_auth_refusals::revision)
            .first(&mut *self.conn())
            .optional()?)
    }

    pub fn record_watch_auth_refusal(
        self,
        harness: &agents::Harness,
        profile: Option<&str>,
        revision: &str,
    ) -> Result<()> {
        diesel::insert_into(watch_auth_refusals::table)
            .values((
                watch_auth_refusals::harness.eq(harness),
                watch_auth_refusals::profile.eq(profile.unwrap_or_default()),
                watch_auth_refusals::revision.eq(revision),
            ))
            .on_conflict((watch_auth_refusals::harness, watch_auth_refusals::profile))
            .do_update()
            .set(watch_auth_refusals::revision.eq(revision))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn chat_watch_route(
        self,
        owners: store::Owners,
        chat: &str,
    ) -> Result<Option<Option<String>>> {
        let model = owners.chats.chat_watch_model(self.0, chat)?;
        Ok(model.map(|model| model["route"].as_str().map(str::to_owned)))
    }

    pub fn last_chat_watch_at(self, chat: &str) -> Result<Option<i64>> {
        Ok(watch_looks::table
            .filter(watch_looks::chat_session_id.eq(chat))
            .select(diesel::dsl::max(watch_looks::created_at))
            .first(&mut *self.conn())?)
    }

    pub fn run_watch_owner(self, run_id: &str) -> Result<Option<String>> {
        Ok(watch_look_runs::table
            .inner_join(watch_looks::table)
            .filter(watch_look_runs::run_id.eq(run_id))
            .order(watch_looks::id.desc())
            .select(watch_looks::chat_session_id)
            .first(&mut *self.conn())
            .optional()?)
    }

    pub fn watch_counts(self, run_id: &str) -> Result<Vec<WatchCount>> {
        let rows = watch_counts::table
            .filter(watch_counts::run_id.eq(run_id))
            .order(watch_counts::pattern)
            .select((
                watch_counts::pattern,
                watch_counts::lines,
                watch_counts::offset,
                watch_counts::ident,
            ))
            .load::<(String, i64, i64, String)>(&mut *self.conn())?;
        Ok(rows
            .into_iter()
            .map(|(pattern, lines, offset, ident)| (pattern, lines as u64, offset as u64, ident))
            .collect())
    }

    pub fn advance_watch_count(
        self,
        run_id: &str,
        before: &WatchCount,
        lines: u64,
        offset: u64,
        ident: &str,
    ) -> Result<()> {
        diesel::update(
            watch_counts::table
                .filter(watch_counts::run_id.eq(run_id))
                .filter(watch_counts::pattern.eq(&before.0))
                .filter(watch_counts::lines.eq(before.1 as i64))
                .filter(watch_counts::offset.eq(before.2 as i64))
                .filter(watch_counts::ident.eq(&before.3)),
        )
        .set((
            watch_counts::lines.eq(lines as i64),
            watch_counts::offset.eq(offset as i64),
            watch_counts::ident.eq(ident),
        ))
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn set_watch_count(
        self,
        run_id: &str,
        pattern: &str,
        lines: u64,
        offset: u64,
        ident: &str,
    ) -> Result<()> {
        let (lines, offset) = (lines as i64, offset as i64);
        diesel::insert_into(watch_counts::table)
            .values(runs::table.filter(runs::id.eq(run_id)).select((
                runs::id,
                pattern.into_sql::<Text>(),
                lines.into_sql::<BigInt>(),
                offset.into_sql::<BigInt>(),
                ident.into_sql::<Text>(),
            )))
            .into_columns((
                watch_counts::run_id,
                watch_counts::pattern,
                watch_counts::lines,
                watch_counts::offset,
                watch_counts::ident,
            ))
            .on_conflict((watch_counts::run_id, watch_counts::pattern))
            .do_update()
            .set((
                watch_counts::lines.eq(lines),
                watch_counts::offset.eq(offset),
                watch_counts::ident.eq(ident),
            ))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn run_watch_terminal_done(self, run_id: &str) -> Result<bool> {
        let results = watch_look_runs::table
            .inner_join(watch_looks::table.on(watch_looks::id.eq(watch_look_runs::look_id)))
            .filter(watch_look_runs::run_id.eq(run_id))
            .filter(watch_looks::kind.eq("terminal"))
            .filter(watch_look_runs::role.eq("subject"))
            .select(watch_look_runs::result)
            .load::<Option<String>>(&mut *self.conn())?;
        let waiting = results.iter().any(|result| {
            result
                .as_deref()
                .is_none_or(|r| matches!(r, "line" | "same" | "flag"))
        });
        let failed = results
            .iter()
            .filter(|result| matches!(result.as_deref(), Some("error" | "interrupted")))
            .count() as i64;
        Ok(waiting || failed >= TERMINAL_TRIES)
    }
}
