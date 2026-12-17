use super::RunsDb;
use super::WATCH_FLAG;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Nullable, Text};
use store::rows::{Exists, IdRow};
use store::schema;
use store::ATTENTION;
use store::RECOVERED;
use store::TERMINAL;
use system::error::{anyhow, Result};
use system::now_ms;

pub const INCOMPLETE_SIGNAL_NOTICE: &str = "signal-collection-incomplete";

pub const SIGNAL_AVAILABILITY_PREFIX: &str = "\n\nSignal availability: ";

const SIGNAL_COLLECTION_FAILED: &str = "'s signal collection could not finish: ";

const READ_SAVED_OUTPUT: &str = ". Read any saved output with `orx logs ";

pub const NOTIFY: &str = "notify";

#[derive(Debug, Clone, PartialEq, Eq, Queryable)]
pub struct RunNotice {
    pub id: i64,
    pub run_id: String,
    pub chat_session_id: String,
    pub kind: String,
    pub dedupe: String,
    pub body: String,
    pub created_at: i64,
    pub client_turn_id: String,
}

impl RunNotice {
    pub fn terminal_signal_details(run: &str, reason: &str) -> String {
        let reason = reason.trim_end_matches(['.', ' ']);
        format!("{reason}\n\nAny signals already read are kept{READ_SAVED_OUTPUT}{run}`.")
    }

    pub fn signal_collection_failed(run: &str, cause: &str, kept: bool) -> String {
        let kept = if kept {
            "The signals read before then are kept"
        } else {
            "No signals were kept"
        };
        format!(
            "[orx] Run `{run}`{SIGNAL_COLLECTION_FAILED}{cause}. {kept}{READ_SAVED_OUTPUT}{run}`."
        )
    }

    fn incomplete_signal_cause(&self) -> Option<&str> {
        if self.kind != ATTENTION || self.dedupe != INCOMPLETE_SIGNAL_NOTICE {
            return None;
        }
        let prefix = format!("[orx] Run `{}`{SIGNAL_COLLECTION_FAILED}", self.run_id);
        let (cause_and_kept, _) = self
            .body
            .strip_prefix(&prefix)?
            .rsplit_once(READ_SAVED_OUTPUT)?;
        cause_and_kept.rsplit_once(". ").map(|(cause, _)| cause)
    }

    pub fn is_flag_wake(&self) -> bool {
        self.client_turn_id.starts_with(FLAG_WAKE_TURN)
    }
}

const RUN_NOTICE_TURN: &str = "run-notice:";

const FLAG_WAKE_TURN: &str = "flag-wake:";

pub const PENDING_NOTICE: &str = "n.delivered_at IS NULL AND n.retired_at IS NULL
    AND (n.kind != 'watch_flag' OR (
        n.dedupe NOT GLOB 'resume:*'
        AND (n.client_turn_id IS NULL OR n.client_turn_id GLOB 'flag-wake:*')
        AND (EXISTS (
            SELECT 1 FROM chat_turns t WHERE t.session_id = n.chat_session_id
              AND t.client_turn_id = n.client_turn_id
        ) OR NOT EXISTS (
            SELECT 1 FROM run_notices p
            WHERE p.run_id = n.run_id AND p.chat_session_id = n.chat_session_id
              AND p.kind = 'terminal' AND p.delivered_at IS NULL AND p.retired_at IS NULL
        ))
    ))";

const RUN_NOTICE_RETRY_WINDOW_MS: i64 = 24 * 60 * 60 * 1000;

impl RunsDb<'_> {
    pub fn last_notice_at(self, run_id: &str, kind: &str) -> Result<Option<i64>> {
        use schema::run_notices as n;
        Ok(n::table
            .filter(n::run_id.eq(run_id))
            .filter(n::kind.eq(kind))
            .select(diesel::dsl::max(n::created_at))
            .first(&mut *self.conn())?)
    }

    pub fn settle_outage_notice(self, run_id: &str, chat: &str) -> Result<bool> {
        use schema::run_notices as n;
        let dedupe = self.outage_dedupe(run_id, chat, ATTENTION)?;
        let notice = n::table
            .filter(n::run_id.eq(run_id))
            .filter(n::chat_session_id.eq(chat))
            .filter(n::dedupe.eq(&dedupe));
        let mut conn = self.conn();
        let withdrawn =
            diesel::delete(notice.filter(n::client_turn_id.is_null())).execute(&mut *conn)?;
        diesel::update(notice.filter(n::retired_at.is_not_null()))
            .set(n::dedupe.eq(diesel::dsl::sql::<Text>(
                "'retired:' || client_turn_id || ':' || dedupe",
            )))
            .execute(&mut *conn)?;
        Ok(withdrawn == 0
            && diesel::select(diesel::dsl::exists(notice)).get_result::<bool>(&mut *conn)?)
    }

    pub fn insert_run_notice(
        self,
        run_id: &str,
        chat_session_id: &str,
        kind: &str,
        dedupe: &str,
        body: &str,
        created_at: i64,
    ) -> Result<bool> {
        Ok(diesel::sql_query(
            "INSERT INTO run_notices (run_id, chat_session_id, kind, dedupe, body, created_at)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6 WHERE NOT EXISTS (
                SELECT 1 FROM run_notices WHERE run_id = ?1 AND chat_session_id = ?2
                  AND dedupe = 'chat-done'
             ) AND EXISTS (SELECT 1 FROM runs WHERE id = ?1)
               AND EXISTS (SELECT 1 FROM chat_sessions WHERE id = ?2)
             ON CONFLICT(run_id, chat_session_id, flag_id, dedupe) DO NOTHING",
        )
        .bind::<Text, _>(run_id)
        .bind::<Text, _>(chat_session_id)
        .bind::<Text, _>(kind)
        .bind::<Text, _>(dedupe)
        .bind::<Text, _>(body)
        .bind::<BigInt, _>(created_at)
        .execute(&mut *self.conn())?
            == 1)
    }

    pub fn dismiss_run_notices(self, run_id: &str, chat: &str, now: i64) -> Result<()> {
        use schema::run_notices as n;
        let undelivered = n::table
            .filter(n::run_id.eq(run_id))
            .filter(n::chat_session_id.eq(chat))
            .filter(n::kind.ne(WATCH_FLAG))
            .filter(n::delivered_at.is_null());
        let tx = self.begin_immediate()?;
        diesel::sql_query(
            "INSERT INTO run_notices (run_id, chat_session_id, kind, dedupe, body, created_at, delivered_at)
             SELECT ?1, ?2, 'chat-done', 'chat-done', '', ?3, ?3
             WHERE EXISTS (SELECT 1 FROM runs WHERE id = ?1)
               AND EXISTS (SELECT 1 FROM chat_sessions WHERE id = ?2)
             ON CONFLICT(run_id, chat_session_id, flag_id, dedupe) DO NOTHING",
        )
        .bind::<Text, _>(run_id)
        .bind::<Text, _>(chat)
        .bind::<BigInt, _>(now)
        .execute(&mut *self.conn())?;
        diesel::delete(undelivered.filter(n::client_turn_id.is_null()))
            .execute(&mut *self.conn())?;
        diesel::update(undelivered.filter(n::retired_at.is_null()))
            .set((
                n::retired_at.eq(now),
                n::next_delivery_at.eq(None::<i64>),
                n::delivery_error.eq(None::<String>),
            ))
            .execute(&mut *self.conn())?;
        tx.commit()
    }

    pub fn result_read_by_agent(self, run_id: &str, chat: &str, now: i64) -> Result<bool> {
        Ok(diesel::sql_query(
            "UPDATE run_notices SET delivered_at = ?3, next_delivery_at = NULL
             WHERE run_id = ?1 AND chat_session_id = ?2 AND kind = ?4 AND delivered_at IS NULL
               AND client_turn_id IS NULL AND retired_at IS NULL
               AND EXISTS (SELECT 1 FROM runs WHERE id = ?1
                           AND status IN ('done', 'failed', 'cancelled', 'lost'))",
        )
        .bind::<Text, _>(run_id)
        .bind::<Text, _>(chat)
        .bind::<BigInt, _>(now)
        .bind::<Text, _>(TERMINAL)
        .execute(&mut *self.conn())?
            > 0)
    }

    pub fn queue_cancel_settled_notice(self, run_id: &str, chat: &str, now: i64) -> Result<bool> {
        use schema::run_notices as n;
        let notified: bool = diesel::select(diesel::dsl::exists(
            n::table
                .filter(n::run_id.eq(run_id))
                .filter(n::chat_session_id.eq(chat))
                .filter(n::kind.eq(TERMINAL)),
        ))
        .get_result(&mut *self.conn())?;
        if !notified {
            return Ok(false);
        }
        let run = self
            .get_run(run_id)?
            .ok_or_else(|| anyhow!("Run {run_id} not found"))?;
        let view = crate::run::Run::from_store(self.0, &run, None)?;
        let (status, unconfirmed) = (
            view.display_status().into_owned(),
            view.cancel_unconfirmed.is_some(),
        );
        let detail = if unconfirmed {
            run.result_markdown.as_deref().unwrap_or_default()
        } else {
            "All remaining processes have stopped."
        };
        self.insert_run_notice(
            run_id,
            chat,
            ATTENTION,
            "cancel-stopped",
            &format!("[orx] Run `{run_id}`: {status}. {detail}"),
            now,
        )
    }

    pub fn has_unsent_run_notices(self) -> Result<bool> {
        Ok(diesel::sql_query(format!(
            "SELECT EXISTS(SELECT 1 FROM run_notices n WHERE {PENDING_NOTICE}) AS found"
        ))
        .get_result::<Exists>(&mut *self.conn())?
        .found)
    }

    pub fn pending_run_notice_sessions(self) -> Result<Vec<String>> {
        let rows = diesel::sql_query(format!(
            "SELECT DISTINCT n.chat_session_id AS id FROM run_notices n
             WHERE {PENDING_NOTICE}
               AND (n.next_delivery_at IS NULL OR n.next_delivery_at <= ?1)
             ORDER BY n.chat_session_id"
        ))
        .bind::<BigInt, _>(now_ms())
        .load::<IdRow>(&mut *self.conn())?;
        Ok(rows.into_iter().map(|row| row.id).collect())
    }

    pub fn record_run_notice_failure(
        self,
        chat: &str,
        client_turn_id: &str,
        reason: &str,
        permanent: bool,
        now: i64,
    ) -> Result<Option<i64>> {
        use schema::run_notices as n;
        let batch = n::table
            .filter(n::chat_session_id.eq(chat))
            .filter(n::client_turn_id.eq(client_turn_id))
            .filter(n::delivered_at.is_null())
            .filter(n::retired_at.is_null());
        let tx = self.begin_immediate()?;
        let prior: Option<(i64, Option<i64>)> = batch
            .select((n::delivery_failures, n::first_failure_at))
            .first(&mut *self.conn())
            .optional()?;
        let Some((failures, first)) = prior else {
            tx.commit()?;
            return Ok(None);
        };
        let first = first.unwrap_or(now);
        let deadline = first.saturating_add(RUN_NOTICE_RETRY_WINDOW_MS);
        let retired = (permanent || now >= deadline).then_some(now);
        let delay_minutes = match failures {
            0 => 1,
            1 => 5,
            2 => 15,
            _ => 60,
        };
        let next = retired
            .is_none()
            .then(|| now.saturating_add(delay_minutes * 60 * 1000).min(deadline));
        let reason = if !permanent && now >= deadline {
            format!("Retry window expired after 24 hours: {reason}")
        } else {
            reason.to_string()
        };
        diesel::update(batch)
            .set((
                n::delivery_failures.eq(failures + 1),
                n::first_failure_at.eq(first),
                n::next_delivery_at.eq(next),
                n::delivery_error.eq(&reason),
                n::retired_at.eq(retired),
            ))
            .execute(&mut *self.conn())?;
        tx.commit()?;
        Ok(Some(failures + 1))
    }

    pub fn run_notice_error(self, run_id: &str) -> Result<Option<String>> {
        use schema::run_notices as n;
        let error: Option<Option<String>> = n::table
            .filter(n::run_id.eq(run_id))
            .filter(n::retired_at.is_not_null())
            .filter(n::delivery_error.is_not_null())
            .order((n::retired_at.desc(), n::id.desc()))
            .select(n::delivery_error)
            .first(&mut *self.conn())
            .optional()?;
        Ok(error.flatten())
    }

    pub fn expire_run_notice_batches(self, now: i64) -> Result<()> {
        diesel::sql_query(
            "UPDATE run_notices SET retired_at = ?1, next_delivery_at = NULL,
             delivery_error = 'Retry window expired after 24 hours: ' || delivery_error
             WHERE delivered_at IS NULL AND retired_at IS NULL
             AND first_failure_at <= ?1 - ?2",
        )
        .bind::<BigInt, _>(now)
        .bind::<BigInt, _>(RUN_NOTICE_RETRY_WINDOW_MS)
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn run_notice_batch(self, chat_session_id: &str) -> Result<Vec<RunNotice>> {
        use schema::run_notices as n;

        #[derive(QueryableByName)]
        struct Next {
            #[diesel(sql_type = Bool)]
            is_flag: bool,
            #[diesel(sql_type = Nullable<Text>)]
            client_turn_id: Option<String>,
        }

        let now = now_ms();
        let tx = self.begin_immediate()?;
        self.expire_run_notice_batches(now)?;
        self.retire_unadmitted_flag_wakes(now)?;
        let next = diesel::sql_query(format!(
            "SELECT is_flag, client_turn_id FROM (
                 SELECT n.kind = 'watch_flag' AS is_flag, n.client_turn_id, n.created_at, n.id,
                        ROW_NUMBER() OVER (
                            PARTITION BY n.kind = 'watch_flag' ORDER BY n.client_turn_id IS NULL, n.id
                        ) AS oldest
                 FROM run_notices n
                 WHERE n.chat_session_id = ?1 AND {PENDING_NOTICE}
                   AND (n.next_delivery_at IS NULL OR n.next_delivery_at <= ?2)
             ) WHERE oldest = 1
             ORDER BY client_turn_id IS NULL, created_at, id, is_flag LIMIT 1"
        ))
        .bind::<Text, _>(chat_session_id)
        .bind::<BigInt, _>(now)
        .get_result::<Next>(&mut *self.conn())
        .optional()?;
        let Some(Next {
            is_flag,
            client_turn_id: assigned,
        }) = next
        else {
            tx.commit()?;
            return Ok(Vec::new());
        };
        let client_turn_id = match assigned {
            Some(id) => id,
            None => {
                let prefix = if is_flag {
                    FLAG_WAKE_TURN
                } else {
                    RUN_NOTICE_TURN
                };
                let id = format!("{prefix}{}", uuid::Uuid::new_v4());
                diesel::sql_query(format!(
                    "UPDATE run_notices SET client_turn_id = ?2 WHERE id IN (
                         SELECT n.id FROM run_notices n WHERE n.chat_session_id = ?1
                           AND (n.kind = 'watch_flag') = ?3 AND n.client_turn_id IS NULL
                           AND {PENDING_NOTICE}
                     )"
                ))
                .bind::<Text, _>(chat_session_id)
                .bind::<Text, _>(&id)
                .bind::<Bool, _>(is_flag)
                .execute(&mut *self.conn())?;
                id
            }
        };
        let mut query = n::table
            .filter(n::chat_session_id.eq(chat_session_id))
            .filter(n::client_turn_id.eq(&client_turn_id))
            .filter(n::delivered_at.is_null())
            .into_boxed();
        if is_flag {
            query = query.filter(n::retired_at.is_null());
        }
        let notices: Vec<RunNotice> = query
            .order(n::id)
            .select((
                n::id,
                n::run_id,
                n::chat_session_id,
                n::kind,
                n::dedupe,
                n::body,
                n::created_at,
                n::client_turn_id.assume_not_null(),
            ))
            .load(&mut *self.conn())?;
        let mut uncovered = Vec::with_capacity(notices.len());
        for notice in notices {
            if let Some(cause) = notice.incomplete_signal_cause() {
                if self.acknowledge_covered_signal_notice(&notice, cause)? {
                    continue;
                }
            }
            uncovered.push(notice);
        }
        tx.commit()?;
        Ok(uncovered)
    }

    pub fn mark_run_notice_batch_delivered(
        self,
        chat_session_id: &str,
        client_turn_id: &str,
        delivered_at: i64,
    ) -> Result<()> {
        use schema::run_notices as n;
        diesel::update(
            n::table
                .filter(n::chat_session_id.eq(chat_session_id))
                .filter(n::client_turn_id.eq(client_turn_id))
                .filter(n::delivered_at.is_null()),
        )
        .set((
            n::delivered_at.eq(delivered_at),
            n::next_delivery_at.eq(None::<i64>),
        ))
        .execute(&mut *self.conn())?;
        Ok(())
    }

    fn acknowledge_covered_signal_notice(self, notice: &RunNotice, cause: &str) -> Result<bool> {
        let details = RunNotice::terminal_signal_details(&notice.run_id, cause);
        Ok(diesel::sql_query(
            "UPDATE run_notices AS pending SET delivered_at = ?2, next_delivery_at = NULL
             WHERE pending.id = ?1 AND pending.delivered_at IS NULL
               AND NOT EXISTS (
                   SELECT 1 FROM chat_turns t WHERE t.session_id = pending.chat_session_id
                     AND t.client_turn_id = pending.client_turn_id
               )
               AND EXISTS (
                   SELECT 1 FROM run_notices n JOIN chat_turns t
                     ON t.session_id = n.chat_session_id AND t.client_turn_id = n.client_turn_id
                   WHERE n.run_id = pending.run_id AND n.chat_session_id = pending.chat_session_id
                     AND n.dedupe = 'terminal' AND t.delivery_state = 'accepted'
                     AND instr(t.prepared_input, ?3) > 0
               )",
        )
        .bind::<BigInt, _>(notice.id)
        .bind::<BigInt, _>(now_ms())
        .bind::<Text, _>(format!("{SIGNAL_AVAILABILITY_PREFIX}{details}"))
        .execute(&mut *self.conn())?
            == 1)
    }

    pub fn outage_dedupe(self, run_id: &str, chat: &str, kind: &str) -> Result<String> {
        use schema::run_notices as n;
        let generation: i64 = n::table
            .filter(n::run_id.eq(run_id))
            .filter(n::chat_session_id.eq(chat))
            .filter(n::kind.eq(RECOVERED))
            .count()
            .get_result(&mut *self.conn())?;
        Ok(format!("{kind}:{generation}"))
    }
}

#[derive(QueryableByName)]
struct LegacyWakeup {
    #[diesel(sql_type = Text)]
    run_id: String,
    #[diesel(sql_type = Text)]
    chat_session_id: String,
    #[diesel(sql_type = Text)]
    state: String,
    #[diesel(sql_type = Text)]
    status: String,
    #[diesel(sql_type = BigInt)]
    requested_at: i64,
    #[diesel(sql_type = Nullable<BigInt>)]
    delivered_at: Option<i64>,
    #[diesel(sql_type = Bool)]
    monitoring_alerted: bool,
}

pub fn adopt_legacy_notices(
    store: &store::Store,
    lost: &[store::StoredRun],
    lost_reason: &str,
    now: i64,
) -> Result<()> {
    for run in lost {
        let body = crate::notify::terminal_notice_body(store, run).unwrap_or_else(|error| {
            eprintln!(
                "orx up: could not read the log and signals of run {}, so its chats are \
                     told only that its outcome is unknown: {error:#}",
                run.id
            );
            format!(
                "[orx] Run `{}` finished with status **{}**.\nReason: {lost_reason}\n",
                run.id,
                compute::label("status_lost")
            )
        });
        for chat in RunsDb(store).run_followers(&run.id)? {
            RunsDb(store).insert_run_notice(&run.id, &chat, TERMINAL, TERMINAL, &body, now)?;
        }
    }

    let wakeups: Vec<LegacyWakeup> = diesel::sql_query(
        "SELECT w.run_id, w.chat_session_id, w.state, r.status, w.requested_at, w.delivered_at,
            w.monitoring_alerted
         FROM legacy.chat_run_wakeups w JOIN legacy.runs r ON r.id = w.run_id
         WHERE w.engine_migrated = 0 AND w.run_id IN (SELECT id FROM main.runs)
           AND w.chat_session_id IN (SELECT id FROM main.chat_sessions)
         ORDER BY w.run_id, w.chat_session_id",
    )
    .load(&mut *store.conn())?;
    let delivered = |run_id: &str, chat: &str, dedupe: &str, at: i64| -> Result<()> {
        diesel::sql_query(
            "UPDATE run_notices SET delivered_at = ?4
             WHERE run_id = ?1 AND chat_session_id = ?2 AND dedupe = ?3",
        )
        .bind::<Text, _>(run_id)
        .bind::<Text, _>(chat)
        .bind::<Text, _>(dedupe)
        .bind::<BigInt, _>(at)
        .execute(&mut *store.conn())?;
        Ok(())
    };
    for wakeup in wakeups {
        let (run_id, chat) = (&wakeup.run_id, &wakeup.chat_session_id);
        let at = wakeup.delivered_at.unwrap_or(wakeup.requested_at);
        if matches!(wakeup.state.as_str(), "pending" | "claimed")
            && matches!(wakeup.status.as_str(), "done" | "failed" | "lost")
        {
            let Some(run) = RunsDb(store).get_run(run_id)? else {
                continue;
            };
            let body = crate::notify::terminal_notice_body(store, &run).unwrap_or_else(|error| {
                eprintln!(
                    "orx up: could not read the log and signals of run {}, so its chats are \
                         told only how it ended: {error:#}",
                    run.id
                );
                format!(
                    "[orx] Run `{}` finished with status **{}**.\n",
                    run.id,
                    compute::label(&format!("status_{}", run.status))
                )
            });
            RunsDb(store).insert_run_notice(
                run_id,
                chat,
                TERMINAL,
                TERMINAL,
                &body,
                wakeup.requested_at,
            )?;
        } else if wakeup.state == "delivered" {
            RunsDb(store).insert_run_notice(
                run_id,
                chat,
                TERMINAL,
                TERMINAL,
                "",
                wakeup.requested_at,
            )?;
            delivered(run_id, chat, TERMINAL, at)?;
        }
        if wakeup.monitoring_alerted {
            let generation: i64 = diesel::select(
                diesel::dsl::sql::<BigInt>("(SELECT COUNT(*) FROM run_notices WHERE run_id = ")
                    .bind::<Text, _>(run_id)
                    .sql(" AND chat_session_id = ")
                    .bind::<Text, _>(chat)
                    .sql(" AND kind = ")
                    .bind::<Text, _>(RECOVERED)
                    .sql(")"),
            )
            .get_result(&mut *store.conn())?;
            let dedupe = format!("{ATTENTION}:{generation}");
            RunsDb(store).insert_run_notice(
                run_id,
                chat,
                ATTENTION,
                &dedupe,
                "",
                wakeup.requested_at,
            )?;
            delivered(run_id, chat, &dedupe, at)?;
        }
    }
    Ok(())
}
