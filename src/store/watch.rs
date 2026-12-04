use super::flags::Exists;
use super::rows::RunRow;
use super::schema::{
    chat_sessions, runs, ui_state, watch_auth_refusals, watch_counts, watch_look_runs, watch_looks,
};
use super::*;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Nullable, Text};
use diesel::OptionalExtension;
use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct WatchLook {
    pub id: i64,
    pub chat_session_id: String,
    pub kind: String,
    pub state: String,
    pub reason: String,
    pub created_at: i64,
    pub done_at: Option<i64>,
    pub summary_template: Option<String>,
    pub summary_text: Option<String>,
    pub usage: Option<crate::local::harness::OneShotUsage>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct WatchLookRun {
    pub run_id: String,
    pub key: String,
    pub role: String,
    pub result: Option<String>,
    pub template: Option<String>,
    pub text: Option<String>,
    pub whole: Option<f64>,
    pub basis: Value,
    pub cursor: Value,
}

pub(crate) struct LookResult {
    pub run_id: String,
    pub result: String,
    pub template: Option<String>,
    pub text: Option<String>,
    pub whole: Option<f64>,
    pub basis: Value,
    pub cursor: Value,
}

const TERMINAL_TRIES: i64 = 2;

pub(crate) type WatchCount = (String, u64, u64, String);

#[derive(Queryable, Selectable)]
#[diesel(table_name = watch_looks, check_for_backend(diesel::sqlite::Sqlite))]
struct LookRow {
    id: i64,
    chat_session_id: String,
    kind: String,
    state: String,
    reason: String,
    created_at: i64,
    done_at: Option<i64>,
    summary_template: Option<String>,
    summary_text: Option<String>,
    usage_json: Option<Value>,
    error: Option<String>,
}

impl From<LookRow> for WatchLook {
    fn from(row: LookRow) -> Self {
        Self {
            id: row.id,
            chat_session_id: row.chat_session_id,
            kind: row.kind,
            state: row.state,
            reason: row.reason,
            created_at: row.created_at,
            done_at: row.done_at,
            summary_template: row.summary_template,
            summary_text: row.summary_text,
            usage: row
                .usage_json
                .and_then(|json| serde_json::from_value(json).ok()),
            error: row.error,
        }
    }
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = watch_look_runs, check_for_backend(diesel::sqlite::Sqlite))]
struct LookRunRow {
    run_id: String,
    key: String,
    role: String,
    result: Option<String>,
    template: Option<String>,
    text: Option<String>,
    whole: Option<f64>,
    basis_json: Option<Value>,
    cursor_json: Option<Value>,
}

impl From<LookRunRow> for WatchLookRun {
    fn from(row: LookRunRow) -> Self {
        Self {
            run_id: row.run_id,
            key: row.key,
            role: row.role,
            result: row.result,
            template: row.template,
            text: row.text,
            whole: row.whole,
            basis: row.basis_json.unwrap_or(Value::Null),
            cursor: row.cursor_json.unwrap_or(Value::Null),
        }
    }
}

#[derive(QueryableByName)]
struct Company {
    #[diesel(sql_type = BigInt)]
    look_id: i64,
    #[diesel(sql_type = Nullable<Text>)]
    label: Option<String>,
}

#[derive(QueryableByName)]
struct Version {
    #[diesel(sql_type = Text)]
    version: String,
}

#[derive(QueryableByName)]
struct Follower {
    #[diesel(sql_type = Text)]
    chat_session_id: String,
}

impl Store {
    pub(crate) fn prepare_watch_look(
        &self,
        chat_session_id: &str,
        kind: &str,
        reason: &str,
        runs: &[(&str, &str, &str)],
        now: i64,
    ) -> Result<i64> {
        let chat_exists = diesel::select(diesel::dsl::exists(
            chat_sessions::table.find(chat_session_id),
        ))
        .get_result::<bool>(&mut *self.conn())?;
        if !chat_exists {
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
        Ok(id)
    }

    pub(crate) fn watch_look_sent(&self, id: i64) -> Result<bool> {
        Ok(diesel::update(
            watch_looks::table
                .filter(watch_looks::id.eq(id))
                .filter(watch_looks::state.eq("prepared"))
                .filter(diesel::dsl::exists(
                    ui_state::table
                        .filter(ui_state::id.eq(1))
                        .filter(ui_state::run_watching),
                )),
        )
        .set(watch_looks::state.eq("sent"))
        .execute(&mut *self.conn())?
            > 0)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn finish_watch_look(
        &self,
        id: i64,
        state: &str,
        now: i64,
        usage: Option<&crate::local::harness::OneShotUsage>,
        error: Option<&str>,
        summary: Option<(&str, &str, usize)>,
        results: &[LookResult],
        flags: &[NewFlag],
    ) -> Result<()> {
        let tx = self.begin_immediate()?;
        let runs = self.watch_look_runs(id)?;
        let summary = summary.filter(|&(_, _, size)| size == runs.len());
        let updated = diesel::update(watch_looks::table.find(id))
            .set((
                watch_looks::state.eq(state),
                watch_looks::done_at.eq(now),
                watch_looks::usage_json.eq(usage.map(serde_json::to_value).transpose()?),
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
        let raised = self.append_flags(flags.clone(), now)?;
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
            let open =
                super::flags::open_flag(&events).expect("Raise::Waits requires an open flag");
            let body = serde_json::json!({
                "flagId": open,
                "lookId": flag.body["lookId"],
                "text": flag.body["text"],
                "evidence": flag.body["evidence"],
            });
            self.append_monitor_event(&flag.run_id, "noted", now, &body)?;
            for (chat, wake) in &flag.noted {
                let dedupe = format!("noted:{id}");
                self.insert_flag_wake(&flag.run_id, chat, open, &dedupe, wake, now)?;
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

    pub(crate) fn recover_watch_looks(&self, now: i64) -> Result<Vec<WatchLook>> {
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
        let rows = watch_looks::table
            .filter(watch_looks::state.eq("prepared"))
            .order(watch_looks::id)
            .select(LookRow::as_select())
            .load(&mut *self.conn())?;
        Ok(rows.into_iter().map(WatchLook::from).collect())
    }

    pub(crate) fn prepared_watch_looks(&self, chat_session_id: &str) -> Result<Vec<WatchLook>> {
        let rows = watch_looks::table
            .filter(watch_looks::chat_session_id.eq(chat_session_id))
            .filter(watch_looks::state.eq("prepared"))
            .order(watch_looks::id)
            .select(LookRow::as_select())
            .load(&mut *self.conn())?;
        Ok(rows.into_iter().map(WatchLook::from).collect())
    }

    pub(crate) fn prepared_watch_looks_chats(&self) -> Result<Vec<String>> {
        Ok(watch_looks::table
            .filter(watch_looks::state.eq("prepared"))
            .select(watch_looks::chat_session_id)
            .distinct()
            .load(&mut *self.conn())?)
    }

    pub(crate) fn watch_look(&self, id: i64) -> Result<Option<WatchLook>> {
        Ok(watch_looks::table
            .find(id)
            .select(LookRow::as_select())
            .first(&mut *self.conn())
            .optional()?
            .map(WatchLook::from))
    }

    pub(crate) fn watch_look_runs(&self, look_id: i64) -> Result<Vec<WatchLookRun>> {
        let rows = watch_look_runs::table
            .filter(watch_look_runs::look_id.eq(look_id))
            .order(watch_look_runs::key)
            .select(LookRunRow::as_select())
            .load(&mut *self.conn())?;
        Ok(rows.into_iter().map(WatchLookRun::from).collect())
    }

    pub(crate) fn run_watch_looks(
        &self,
        run_id: &str,
        limit: usize,
    ) -> Result<Vec<(WatchLook, WatchLookRun)>> {
        let rows = watch_look_runs::table
            .inner_join(watch_looks::table)
            .filter(watch_look_runs::run_id.eq(run_id))
            .order(watch_looks::id.desc())
            .limit(i64::try_from(limit)?)
            .select((LookRow::as_select(), LookRunRow::as_select()))
            .load::<(LookRow, LookRunRow)>(&mut *self.conn())?;
        let mut looks: Vec<_> = rows
            .into_iter()
            .map(|(look, run)| (look.into(), run.into()))
            .collect();
        looks.reverse();
        Ok(looks)
    }

    pub(crate) fn watch_look_company(&self, run_id: &str) -> Result<Vec<(i64, Option<String>)>> {
        let rows = diesel::sql_query(
            "SELECT o.look_id, COALESCE(NULLIF(TRIM(e.title), ''), e.slug, x.experiment_id) AS label
             FROM watch_look_runs r
             JOIN watch_look_runs o ON o.look_id = r.look_id AND o.run_id != r.run_id
             LEFT JOIN runs x ON x.id = o.run_id
             LEFT JOIN local_experiments e ON e.id = x.experiment_id
             WHERE r.run_id = ?1 ORDER BY o.look_id, o.key",
        )
        .bind::<Text, _>(run_id)
        .load::<Company>(&mut *self.conn())?;
        Ok(rows
            .into_iter()
            .map(|row| (row.look_id, row.label))
            .collect())
    }

    pub(crate) fn run_watch_version(&self, run_id: &str) -> Result<String> {
        Ok(diesel::sql_query(
            "SELECT (SELECT IFNULL(MAX(look_id), 0) || ':' || COUNT(result) FROM watch_look_runs WHERE run_id = ?1)
                    || ':' || (SELECT IFNULL(SUM(lines), 0) || ':' || COUNT(*) FROM watch_counts WHERE run_id = ?1)
                    AS version",
        )
        .bind::<Text, _>(run_id)
        .get_result::<Version>(&mut *self.conn())?
        .version)
    }

    pub(crate) fn chat_has_watch_look_since(&self, chat: &str, since: i64) -> Result<bool> {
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

    pub(crate) fn chat_watch_looks(
        &self,
        chat_session_id: &str,
        since: i64,
    ) -> Result<Vec<WatchLook>> {
        let rows = watch_looks::table
            .filter(watch_looks::chat_session_id.eq(chat_session_id))
            .filter(
                watch_looks::created_at
                    .ge(since)
                    .or(watch_looks::state.eq_any(["prepared", "sent"])),
            )
            .order(watch_looks::id)
            .select(LookRow::as_select())
            .load(&mut *self.conn())?;
        Ok(rows.into_iter().map(WatchLook::from).collect())
    }

    pub(crate) fn watch_auth_refusal(
        &self,
        harness: &str,
        profile: Option<&str>,
    ) -> Result<Option<String>> {
        Ok(watch_auth_refusals::table
            .find((harness, profile.unwrap_or_default()))
            .select(watch_auth_refusals::revision)
            .first(&mut *self.conn())
            .optional()?)
    }

    pub(crate) fn record_watch_auth_refusal(
        &self,
        harness: &str,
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

    pub(crate) fn chat_watch_route(&self, chat: &str) -> Result<Option<Option<String>>> {
        let model = chat_sessions::table
            .find(chat)
            .select(chat_sessions::watch_model)
            .first::<Option<Value>>(&mut *self.conn())
            .optional()?
            .flatten();
        Ok(model.map(|model| model["route"].as_str().map(str::to_owned)))
    }

    pub(crate) fn set_chat_watch_route(&self, chat: &str, route: Option<&str>) -> Result<()> {
        diesel::update(chat_sessions::table.find(chat))
            .set(chat_sessions::watch_model.eq(serde_json::json!({ "route": route })))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub(crate) fn last_chat_watch_at(&self, chat: &str) -> Result<Option<i64>> {
        Ok(watch_looks::table
            .filter(watch_looks::chat_session_id.eq(chat))
            .select(diesel::dsl::max(watch_looks::created_at))
            .first(&mut *self.conn())?)
    }

    pub(crate) fn run_watch_owner(&self, run_id: &str) -> Result<Option<String>> {
        Ok(watch_look_runs::table
            .inner_join(watch_looks::table)
            .filter(watch_look_runs::run_id.eq(run_id))
            .order(watch_looks::id.desc())
            .select(watch_looks::chat_session_id)
            .first(&mut *self.conn())
            .optional()?)
    }

    pub(crate) fn watch_counts(&self, run_id: &str) -> Result<Vec<WatchCount>> {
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

    pub(crate) fn advance_watch_count(
        &self,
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

    pub(crate) fn set_watch_count(
        &self,
        run_id: &str,
        pattern: &str,
        lines: u64,
        offset: u64,
        ident: &str,
    ) -> Result<()> {
        diesel::sql_query(
            "INSERT INTO watch_counts (run_id, pattern, lines, offset, ident)
             SELECT id, ?2, ?3, ?4, ?5 FROM runs WHERE id = ?1
             ON CONFLICT(run_id, pattern) DO UPDATE SET lines = ?3, offset = ?4, ident = ?5",
        )
        .bind::<Text, _>(run_id)
        .bind::<Text, _>(pattern)
        .bind::<BigInt, _>(lines as i64)
        .bind::<BigInt, _>(offset as i64)
        .bind::<Text, _>(ident)
        .execute(&mut *self.conn())?;
        Ok(())
    }
}

impl Store {
    pub(crate) fn runs_ended_since(&self, since: i64) -> Result<Vec<StoredRun>> {
        let rows = runs::table
            .filter(runs::ended_at.ge(since))
            .order(runs::ended_at.desc())
            .limit(256)
            .select(RunRow::as_select())
            .load(&mut *self.conn())?;
        Ok(rows.into_iter().map(StoredRun::from).collect())
    }

    pub(crate) fn run_followers(&self, run_id: &str) -> Result<Vec<String>> {
        let rows = diesel::sql_query(
            "SELECT chat_session_id FROM (
                 SELECT chat_session_id, 0 AS at FROM runs WHERE id = ?1 AND chat_session_id IS NOT NULL
                 UNION ALL SELECT chat_session_id, subscribed_at FROM chat_runs
                     WHERE run_id = ?1 AND subscribed_at IS NOT NULL)
             GROUP BY chat_session_id ORDER BY MIN(at), chat_session_id",
        )
        .bind::<Text, _>(run_id)
        .load::<Follower>(&mut *self.conn())?;
        Ok(rows.into_iter().map(|row| row.chat_session_id).collect())
    }

    pub(crate) fn run_watch_terminal_done(&self, run_id: &str) -> Result<bool> {
        Ok(diesel::sql_query(
            "SELECT COUNT(CASE WHEN r.result IS NULL OR r.result IN ('line', 'same', 'flag') THEN 1 END) > 0
                    OR COUNT(CASE WHEN r.result IN ('error', 'interrupted') THEN 1 END) >= ?2 AS found
             FROM watch_look_runs r JOIN watch_looks l ON l.id = r.look_id
             WHERE r.run_id = ?1 AND l.kind = 'terminal' AND r.role = 'subject'",
        )
        .bind::<Text, _>(run_id)
        .bind::<BigInt, _>(TERMINAL_TRIES)
        .get_result::<Exists>(&mut *self.conn())?
        .found)
    }
}
