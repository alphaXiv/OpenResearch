use super::schema;
use super::RunsDb;
use super::WATCH_FLAG;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Nullable, Text};
use system::error::{anyhow, Result};
use system::now_ms;

pub const INCOMPLETE_SIGNAL_NOTICE: &str = "signal-collection-incomplete";

pub const SIGNAL_AVAILABILITY_PREFIX: &str = "\n\nSignal availability: ";

const SIGNAL_COLLECTION_FAILED: &str = "'s signal collection could not finish: ";

const READ_SAVED_OUTPUT: &str = ". Read any saved output with `orx logs ";

pub const NOTIFY: &str = "notify";

#[derive(Clone, Copy)]
pub struct NoticeTarget<'a> {
    pub run: &'a str,
    pub chat: &'a str,
}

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

pub(super) const CHAT_DONE: &str = "chat-done";

const FLAG_WAKE_TURN: &str = "flag-wake:";

pub(super) type NoticeFilter = Box<
    dyn BoxableExpression<
        schema::run_notices::table,
        diesel::sqlite::Sqlite,
        SqlType = diesel::sql_types::Bool,
    >,
>;

pub(super) fn notice_has_turn() -> NoticeFilter {
    use schema::run_notices as n;
    Box::new(turns::db::turn_exists(
        store_sql::fragment(n::chat_session_id),
        store_sql::fragment(n::client_turn_id),
    ))
}

pub(super) fn pending_notice() -> NoticeFilter {
    use schema::run_notices as n;
    let terminal = diesel::alias!(schema::run_notices as terminal);
    Box::new(
        n::delivered_at.is_null().and(n::retired_at.is_null()).and(
            n::kind
                .ne(WATCH_FLAG)
                .or(diesel::dsl::not(store_sql::glob("resume:*", n::dedupe))
                    .and(n::client_turn_id.is_null().or(store_sql::glob(
                        "flag-wake:*",
                        n::client_turn_id.assume_not_null(),
                    )))
                    .and(
                        notice_has_turn().or(diesel::dsl::not(diesel::dsl::exists(
                            terminal
                                .filter(terminal.field(n::run_id).eq(n::run_id))
                                .filter(terminal.field(n::chat_session_id).eq(n::chat_session_id))
                                .filter(terminal.field(n::kind).eq(TERMINAL))
                                .filter(terminal.field(n::delivered_at).is_null())
                                .filter(terminal.field(n::retired_at).is_null()),
                        ))),
                    )),
        ),
    )
}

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
            .set(
                n::dedupe.eq("retired:"
                    .into_sql::<Text>()
                    .concat(n::client_turn_id.assume_not_null())
                    .concat(":")
                    .concat(n::dedupe)),
            )
            .execute(&mut *conn)?;
        Ok(withdrawn == 0
            && diesel::select(diesel::dsl::exists(notice)).get_result::<bool>(&mut *conn)?)
    }

    pub fn insert_run_notice(
        self,
        owners: store::Owners,
        target: NoticeTarget<'_>,
        kind: &str,
        dedupe: &str,
        body: &str,
        created_at: i64,
    ) -> Result<bool> {
        use schema::{run_notices as n, runs};
        let chats = owners.chats;
        let NoticeTarget {
            run: run_id,
            chat: chat_session_id,
        } = target;
        let done = diesel::alias!(schema::run_notices as done);
        Ok(diesel::insert_into(n::table)
            .values(
                runs::table
                    .filter(runs::id.eq(run_id))
                    .filter(chats.chat_exists(store_sql::bound_text(chat_session_id)))
                    .filter(diesel::dsl::not(diesel::dsl::exists(
                        done.filter(done.field(n::run_id).eq(run_id))
                            .filter(done.field(n::chat_session_id).eq(chat_session_id))
                            .filter(done.field(n::dedupe).eq(CHAT_DONE)),
                    )))
                    .select((
                        runs::id,
                        chat_session_id.into_sql::<Text>(),
                        kind.into_sql::<Text>(),
                        dedupe.into_sql::<Text>(),
                        body.into_sql::<Text>(),
                        created_at.into_sql::<BigInt>(),
                    )),
            )
            .into_columns((
                n::run_id,
                n::chat_session_id,
                n::kind,
                n::dedupe,
                n::body,
                n::created_at,
            ))
            .on_conflict((n::run_id, n::chat_session_id, n::flag_id, n::dedupe))
            .do_nothing()
            .execute(&mut *self.conn())?
            == 1)
    }

    pub fn dismiss_run_notices(
        self,
        owners: store::Owners,
        run_id: &str,
        chat: &str,
        now: i64,
    ) -> Result<()> {
        use schema::{run_notices as n, runs};
        let chats = owners.chats;
        let undelivered = n::table
            .filter(n::run_id.eq(run_id))
            .filter(n::chat_session_id.eq(chat))
            .filter(n::kind.ne(WATCH_FLAG))
            .filter(n::delivered_at.is_null());
        let tx = self.begin_immediate()?;
        diesel::insert_into(n::table)
            .values(
                runs::table
                    .filter(runs::id.eq(run_id))
                    .filter(chats.chat_exists(store_sql::bound_text(chat)))
                    .select((
                        runs::id,
                        chat.into_sql::<Text>(),
                        CHAT_DONE.into_sql::<Text>(),
                        CHAT_DONE.into_sql::<Text>(),
                        "".into_sql::<Text>(),
                        now.into_sql::<BigInt>(),
                        Some(now).into_sql::<Nullable<BigInt>>(),
                    )),
            )
            .into_columns((
                n::run_id,
                n::chat_session_id,
                n::kind,
                n::dedupe,
                n::body,
                n::created_at,
                n::delivered_at,
            ))
            .on_conflict((n::run_id, n::chat_session_id, n::flag_id, n::dedupe))
            .do_nothing()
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
        use schema::{run_notices as n, runs};
        let tx = self.begin_immediate()?;
        let settled = diesel::select(diesel::dsl::exists(
            runs::table
                .filter(runs::id.eq(run_id))
                .filter(runs::status.eq_any(["done", "failed", "cancelled", "lost"])),
        ))
        .get_result::<bool>(&mut *self.conn())?;
        if !settled {
            return Ok(false);
        }
        let read = diesel::update(
            n::table
                .filter(n::run_id.eq(run_id))
                .filter(n::chat_session_id.eq(chat))
                .filter(n::kind.eq(TERMINAL))
                .filter(n::delivered_at.is_null())
                .filter(n::client_turn_id.is_null())
                .filter(n::retired_at.is_null()),
        )
        .set((n::delivered_at.eq(now), n::next_delivery_at.eq(None::<i64>)))
        .execute(&mut *self.conn())?;
        tx.commit()?;
        Ok(read > 0)
    }

    pub fn queue_cancel_settled_notice(
        self,
        owners: store::Owners,
        run_id: &str,
        chat: &str,
        now: i64,
    ) -> Result<bool> {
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
            owners,
            NoticeTarget { run: run_id, chat },
            ATTENTION,
            "cancel-stopped",
            &format!("[orx] Run `{run_id}`: {status}. {detail}"),
            now,
        )
    }

    pub fn has_unsent_run_notices(self) -> Result<bool> {
        use schema::run_notices as n;
        Ok(
            diesel::select(diesel::dsl::exists(n::table.filter(pending_notice())))
                .get_result(&mut *self.conn())?,
        )
    }

    pub fn pending_run_notice_sessions(self) -> Result<Vec<String>> {
        use schema::run_notices as n;
        Ok(n::table
            .filter(pending_notice())
            .filter(
                n::next_delivery_at
                    .is_null()
                    .or(n::next_delivery_at.le(now_ms())),
            )
            .select(n::chat_session_id)
            .distinct()
            .order(n::chat_session_id)
            .load(&mut *self.conn())?)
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
        use schema::run_notices as n;
        diesel::update(
            n::table
                .filter(n::delivered_at.is_null())
                .filter(n::retired_at.is_null())
                .filter(n::first_failure_at.le(now - RUN_NOTICE_RETRY_WINDOW_MS)),
        )
        .set((
            n::retired_at.eq(now),
            n::next_delivery_at.eq(None::<i64>),
            n::delivery_error.eq(Some("Retry window expired after 24 hours: ")
                .into_sql::<Nullable<Text>>()
                .concat(n::delivery_error)),
        ))
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn run_notice_batch(
        self,
        owners: store::Owners,
        chat_session_id: &str,
    ) -> Result<Vec<RunNotice>> {
        use schema::run_notices as n;

        let now = now_ms();
        let tx = self.begin_immediate()?;
        self.expire_run_notice_batches(now)?;
        self.retire_unadmitted_flag_wakes(owners, now)?;
        let due = n::table
            .filter(n::chat_session_id.eq(chat_session_id))
            .filter(pending_notice())
            .filter(
                n::next_delivery_at
                    .is_null()
                    .or(n::next_delivery_at.le(now)),
            )
            .select((n::kind, n::client_turn_id, n::created_at, n::id))
            .load::<(String, Option<String>, i64, i64)>(&mut *self.conn())?;
        let oldest = |flag: bool| {
            due.iter()
                .filter(|(kind, ..)| (kind == WATCH_FLAG) == flag)
                .min_by_key(|(_, client_turn_id, _, id)| (client_turn_id.is_none(), *id))
        };
        let next = [oldest(false), oldest(true)]
            .into_iter()
            .flatten()
            .min_by_key(|(kind, client_turn_id, created_at, id)| {
                (
                    client_turn_id.is_none(),
                    *created_at,
                    *id,
                    kind == WATCH_FLAG,
                )
            })
            .map(|(kind, client_turn_id, ..)| (kind == WATCH_FLAG, client_turn_id.clone()));
        let Some((is_flag, assigned)) = next else {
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
                let kind = n::kind.eq(WATCH_FLAG);
                let unassigned = n::table
                    .filter(n::chat_session_id.eq(chat_session_id))
                    .filter(n::client_turn_id.is_null())
                    .filter(pending_notice());
                let assign = n::client_turn_id.eq(&id);
                if is_flag {
                    diesel::update(unassigned.filter(kind))
                        .set(assign)
                        .execute(&mut *self.conn())?;
                } else {
                    diesel::update(unassigned.filter(diesel::dsl::not(kind)))
                        .set(assign)
                        .execute(&mut *self.conn())?;
                }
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
        use schema::run_notices as n;
        let details = RunNotice::terminal_signal_details(&notice.run_id, cause);
        let needle = format!("{SIGNAL_AVAILABILITY_PREFIX}{details}");
        let tx = self.begin_immediate()?;
        let covered = diesel::select(diesel::dsl::exists(
            n::table
                .filter(n::run_id.eq(&notice.run_id))
                .filter(n::chat_session_id.eq(&notice.chat_session_id))
                .filter(n::dedupe.eq(TERMINAL))
                .filter(turns::db::accepted_turn_mentions(
                    store_sql::fragment(n::chat_session_id),
                    store_sql::fragment(n::client_turn_id),
                    needle,
                )),
        ))
        .get_result::<bool>(&mut *self.conn())?;
        if !covered {
            return Ok(false);
        }
        let acknowledged = diesel::update(
            n::table
                .filter(n::id.eq(notice.id))
                .filter(n::delivered_at.is_null())
                .filter(diesel::dsl::not(notice_has_turn())),
        )
        .set((
            n::delivered_at.eq(now_ms()),
            n::next_delivery_at.eq(None::<i64>),
        ))
        .execute(&mut *self.conn())?;
        tx.commit()?;
        Ok(acknowledged == 1)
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

mod legacy {
    diesel::table! {
        legacy.chat_run_wakeups (run_id, chat_session_id) {
            run_id -> Text,
            chat_session_id -> Text,
            state -> Text,
            requested_at -> BigInt,
            delivered_at -> Nullable<BigInt>,
            monitoring_alerted -> Bool,
            engine_migrated -> Bool,
        }
    }

    diesel::table! {
        legacy.runs (id) {
            id -> Text,
            status -> Text,
        }
    }

    diesel::joinable!(chat_run_wakeups -> runs (run_id));
    diesel::allow_tables_to_appear_in_same_query!(chat_run_wakeups, runs);
}

struct LegacyWakeup {
    run_id: String,
    chat_session_id: String,
    state: String,
    status: String,
    requested_at: i64,
    delivered_at: Option<i64>,
    monitoring_alerted: bool,
}

pub fn adopt_legacy_notices(
    owners: store::Owners,
    store: &store::Store,
    lost: &[compute::StoredRun],
    lost_reason: &str,
    now: i64,
) -> Result<()> {
    for run in lost {
        let body =
            crate::notify::terminal_notice_body(owners, store, run).unwrap_or_else(|error| {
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
            RunsDb(store).insert_run_notice(
                owners,
                NoticeTarget {
                    run: &run.id,
                    chat: &chat,
                },
                TERMINAL,
                TERMINAL,
                &body,
                now,
            )?;
        }
    }

    let wakeups = legacy::chat_run_wakeups::table
        .inner_join(legacy::runs::table)
        .filter(legacy::chat_run_wakeups::engine_migrated.eq(false))
        .order((
            legacy::chat_run_wakeups::run_id,
            legacy::chat_run_wakeups::chat_session_id,
        ))
        .select((
            legacy::chat_run_wakeups::run_id,
            legacy::chat_run_wakeups::chat_session_id,
            legacy::chat_run_wakeups::state,
            legacy::runs::status,
            legacy::chat_run_wakeups::requested_at,
            legacy::chat_run_wakeups::delivered_at,
            legacy::chat_run_wakeups::monitoring_alerted,
        ))
        .load::<(String, String, String, String, i64, Option<i64>, bool)>(&mut *store.conn())?;
    let kept_runs = schema::runs::table
        .filter(schema::runs::id.eq_any(wakeups.iter().map(|wakeup| &wakeup.0)))
        .select(schema::runs::id)
        .load::<String>(&mut *store.conn())?
        .into_iter()
        .collect::<std::collections::HashSet<_>>();
    let kept_chats = owners.chats.existing_chats(
        store,
        wakeups.iter().map(|wakeup| wakeup.1.clone()).collect(),
    )?;
    let wakeups = wakeups
        .into_iter()
        .filter(|wakeup| kept_runs.contains(&wakeup.0) && kept_chats.contains(&wakeup.1))
        .map(
            |(
                run_id,
                chat_session_id,
                state,
                status,
                requested_at,
                delivered_at,
                monitoring_alerted,
            )| {
                LegacyWakeup {
                    run_id,
                    chat_session_id,
                    state,
                    status,
                    requested_at,
                    delivered_at,
                    monitoring_alerted,
                }
            },
        );
    let delivered = |run_id: &str, chat: &str, dedupe: &str, at: i64| -> Result<()> {
        use schema::run_notices as n;
        diesel::update(
            n::table
                .filter(n::run_id.eq(run_id))
                .filter(n::chat_session_id.eq(chat))
                .filter(n::dedupe.eq(dedupe)),
        )
        .set(n::delivered_at.eq(at))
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
            let body =
                crate::notify::terminal_notice_body(owners, store, &run).unwrap_or_else(|error| {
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
                owners,
                NoticeTarget { run: run_id, chat },
                TERMINAL,
                TERMINAL,
                &body,
                wakeup.requested_at,
            )?;
        } else if wakeup.state == "delivered" {
            RunsDb(store).insert_run_notice(
                owners,
                NoticeTarget { run: run_id, chat },
                TERMINAL,
                TERMINAL,
                "",
                wakeup.requested_at,
            )?;
            delivered(run_id, chat, TERMINAL, at)?;
        }
        if wakeup.monitoring_alerted {
            let generation: i64 = schema::run_notices::table
                .filter(schema::run_notices::run_id.eq(run_id))
                .filter(schema::run_notices::chat_session_id.eq(chat))
                .filter(schema::run_notices::kind.eq(RECOVERED))
                .count()
                .get_result(&mut *store.conn())?;
            let dedupe = format!("{ATTENTION}:{generation}");
            RunsDb(store).insert_run_notice(
                owners,
                NoticeTarget { run: run_id, chat },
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

pub const TERMINAL: &str = "terminal";

pub const ATTENTION: &str = "attention";

pub const RECOVERED: &str = "recovered";

pub fn chats_with_pending_notices(store: &store::Store) -> Result<Vec<String>> {
    RunsDb(store).pending_run_notice_sessions()
}
