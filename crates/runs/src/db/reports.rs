use super::rows::RunRow;
use super::schema::{chat_runs, run_notices, runs};
use compute::StoredRun;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Nullable, Text};
use store::Store;
use store_sql::{fragment, Fragment};
use system::error::Result;

pub fn first_run_end(session: Fragment<Text>) -> Fragment<Nullable<BigInt>> {
    fragment(
        runs::table
            .filter(runs::ended_at.is_not_null())
            .filter(
                runs::chat_session_id
                    .eq(session.clone().nullable())
                    .or(runs::id.eq_any(
                        chat_runs::table
                            .filter(chat_runs::chat_session_id.eq(session))
                            .filter(chat_runs::subscribed_at.is_not_null())
                            .select(chat_runs::run_id),
                    )),
            )
            .select(diesel::dsl::min(runs::ended_at))
            .single_value(),
    )
}

pub fn chats_with_run_after_ended(
    store: &Store,
    now: i64,
    recent: i64,
    keep: impl FnOnce(Fragment<Text>) -> Fragment<Bool>,
) -> Result<Vec<String>> {
    let later = diesel::alias!(runs as later);
    let later_chat = later.field(runs::chat_session_id);
    Ok(later
        .inner_join(
            runs::table.on(runs::chat_session_id.eq(later_chat).or(runs::id.eq_any(
                chat_runs::table
                    .filter(chat_runs::chat_session_id.nullable().eq(later_chat))
                    .filter(chat_runs::subscribed_at.is_not_null())
                    .select(chat_runs::run_id),
            ))),
        )
        .filter(later_chat.is_not_null())
        .filter(later.field(runs::created_at).gt(now - recent))
        .filter(runs::ended_at.is_not_null())
        .filter(later.field(runs::created_at).nullable().gt(runs::ended_at))
        .filter(later.field(runs::id).ne(runs::id))
        .filter(keep(fragment(later_chat.assume_not_null())))
        .select(later_chat.assume_not_null())
        .distinct()
        .load::<String>(&mut *store.conn())?)
}

pub fn chat_report_runs(
    store: &Store,
    chat: &str,
    since: i64,
    limit: usize,
) -> Result<Vec<StoredRun>> {
    use chat_runs as cr;
    use runs as r;
    Ok(r::table
        .filter(
            r::chat_session_id.eq(chat).or(r::id.eq_any(
                cr::table
                    .filter(cr::chat_session_id.eq(chat))
                    .filter(cr::subscribed_at.is_not_null())
                    .select(cr::run_id),
            )),
        )
        .filter(
            r::updated_at
                .gt(since)
                .or(r::status.eq_any(["submitting", "starting", "running"])),
        )
        .order(r::created_at.desc())
        .limit(i64::try_from(limit)?)
        .select(RunRow::as_select())
        .load::<RunRow>(&mut *store.conn())?
        .into_iter()
        .map(StoredRun::from)
        .collect())
}

pub fn chat_report_notices(
    store: &Store,
    chat: &str,
    since: i64,
    limit: usize,
) -> Result<Vec<(String, String)>> {
    Ok(run_notices::table
        .filter(run_notices::chat_session_id.eq(chat))
        .filter(run_notices::kind.ne(super::WATCH_FLAG))
        .filter(run_notices::delivered_at.gt(since))
        .order((run_notices::delivered_at.desc(), run_notices::id.desc()))
        .limit(i64::try_from(limit)?)
        .select((run_notices::run_id, run_notices::body))
        .load(&mut *store.conn())?)
}

pub fn chat_launched_run_since(store: &Store, chat: &str, since: i64) -> Result<bool> {
    Ok(diesel::select(diesel::dsl::exists(
        runs::table
            .filter(runs::chat_session_id.eq(chat))
            .filter(runs::created_at.ge(since)),
    ))
    .get_result(&mut *store.conn())?)
}

pub fn chat_results_since(store: &Store, chat: &str, since: i64) -> Result<i64> {
    Ok(run_notices::table
        .filter(run_notices::chat_session_id.eq(chat))
        .filter(run_notices::kind.eq(super::TERMINAL))
        .filter(run_notices::delivered_at.ge(since))
        .select(diesel::dsl::count(run_notices::run_id).aggregate_distinct())
        .get_result(&mut *store.conn())?)
}

pub fn chats_with_pending_notices(store: &Store) -> Result<Vec<String>> {
    super::RunsDb(store).pending_run_notice_sessions()
}
