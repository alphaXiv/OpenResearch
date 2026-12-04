use diesel::prelude::*;
use diesel::sql_types::{BigInt, Jsonb, Nullable, Text};

use super::rows::ChatIdRow;
use super::{is_terminal_status, schema, Contact, Store, StoredRun};
use crate::error::Result;

#[derive(Debug, PartialEq, Eq)]
pub enum RunDismissal {
    Dismissed,
    NotAssociated,
    Refused(&'static str),
}

pub struct StoredChatShownRun {
    pub session_id: String,
    pub run: StoredRun,
    pub experiment_name: Option<String>,
    pub experiment_slug: String,
    pub run_no: i64,
    pub run_count: i64,
}

const UNSETTLED_RUN: &str = "(status NOT IN ('done', 'failed', 'cancelled', 'lost')
     OR cancel_unconfirmed IS NOT NULL
     OR contact ->> '$.type' = 'stopping')";

const OPEN_FLAG: &str = "(f.kind = 'flag' AND r.cancel_requested = 0
     AND NOT EXISTS (SELECT 1 FROM run_monitor_events c WHERE c.run_id = r.id AND c.kind = 'choice'
                     AND json_extract(c.body_json, '$.flagId') = json_extract(f.body_json, '$.id')
                     AND json_extract(c.body_json, '$.c') IN ('keep', 'stop')))";

impl Store {
    pub fn latest_chat_run(&self, session_id: &str) -> Result<Option<StoredRun>> {
        use schema::runs;
        let run = runs::table
            .filter(runs::chat_session_id.eq(session_id))
            .order((runs::created_at.desc(), runs::id.desc()))
            .select(StoredRun::as_select())
            .first(&mut *self.conn())
            .optional()?;
        Ok(run)
    }

    pub fn chat_active_runs(&self) -> Result<Vec<(String, StoredRun)>> {
        #[derive(QueryableByName)]
        struct ChatRunRow {
            #[diesel(sql_type = Text)]
            chat: String,
            #[diesel(embed)]
            run: StoredRun,
        }

        let rows = diesel::sql_query(
            "SELECT c.chat, r.* FROM (
                 SELECT chat_session_id AS chat, id AS run FROM runs
                 WHERE chat_session_id IS NOT NULL
                 UNION SELECT chat_session_id, run_id FROM chat_runs
                 WHERE subscribed_at IS NOT NULL
             ) c JOIN runs r ON r.id = c.run
             WHERE r.status IN ('submitting', 'starting', 'running')
             ORDER BY c.chat, r.id",
        )
        .load::<ChatRunRow>(&mut *self.conn())?;
        Ok(rows.into_iter().map(|row| (row.chat, row.run)).collect())
    }

    pub fn chat_shown_runs(&self) -> Result<Vec<StoredChatShownRun>> {
        #[derive(QueryableByName)]
        struct ShownRunRow {
            #[diesel(sql_type = Text)]
            chat: String,
            #[diesel(sql_type = Nullable<Text>)]
            experiment_name: Option<String>,
            #[diesel(sql_type = Text)]
            experiment_slug: String,
            #[diesel(sql_type = BigInt)]
            run_no: i64,
            #[diesel(sql_type = BigInt)]
            run_count: i64,
            #[diesel(embed)]
            run: StoredRun,
        }

        let rows = diesel::sql_query(shown_runs_sql()).load::<ShownRunRow>(&mut *self.conn())?;
        Ok(rows
            .into_iter()
            .map(|row| StoredChatShownRun {
                session_id: row.chat,
                experiment_name: row.experiment_name,
                experiment_slug: row.experiment_slug,
                run_no: row.run_no,
                run_count: row.run_count,
                run: row.run,
            })
            .collect())
    }

    pub fn dismiss_chat_run(&self, session_id: &str, run_id: &str) -> Result<RunDismissal> {
        use schema::chat_runs;
        #[derive(QueryableByName)]
        struct RunState {
            #[diesel(sql_type = Text)]
            status: String,
            #[diesel(sql_type = Nullable<Jsonb>)]
            contact: Option<serde_json::Value>,
            #[diesel(sql_type = Nullable<Jsonb>)]
            cancel_unconfirmed: Option<serde_json::Value>,
        }
        let tx = self.begin_immediate()?;
        let state = diesel::sql_query(
            "SELECT status, contact, cancel_unconfirmed FROM runs r WHERE id = ?2
             AND EXISTS (SELECT 1 FROM chat_sessions WHERE id = ?1)
             AND (chat_session_id = ?1 OR EXISTS (
                 SELECT 1 FROM chat_runs s WHERE s.run_id = r.id AND s.chat_session_id = ?1
                   AND s.subscribed_at IS NOT NULL))",
        )
        .bind::<Text, _>(session_id)
        .bind::<Text, _>(run_id)
        .get_result::<RunState>(&mut *self.conn())
        .optional()?;
        let Some(RunState {
            status,
            contact,
            cancel_unconfirmed,
        }) = state
        else {
            return Ok(RunDismissal::NotAssociated);
        };
        if !is_terminal_status(&status) {
            return Ok(RunDismissal::Refused(
                "This run is still active. Stop it before dismissing it.",
            ));
        }
        let Ok(contact) = contact.map(serde_json::from_value::<Contact>).transpose() else {
            return Ok(RunDismissal::Refused(
                "This run's process state was written by a newer orx, so this one cannot tell whether its processes have stopped. Update orx before dismissing it.",
            ));
        };
        if matches!(contact, Some(Contact::Stopping { .. })) {
            return Ok(RunDismissal::Refused("This run has processes that are still stopping. Wait for them to stop before dismissing it."));
        }
        if cancel_unconfirmed.is_some() {
            return Ok(RunDismissal::Refused(
                "This run's stop is not confirmed. Check its processes before dismissing it.",
            ));
        }
        diesel::insert_into(chat_runs::table)
            .values((
                chat_runs::chat_session_id.eq(session_id),
                chat_runs::run_id.eq(run_id),
                chat_runs::dismissed.eq(true),
            ))
            .on_conflict((chat_runs::chat_session_id, chat_runs::run_id))
            .do_update()
            .set(chat_runs::dismissed.eq(true))
            .execute(&mut *self.conn())?;
        tx.commit()?;
        Ok(RunDismissal::Dismissed)
    }

    pub fn subscribe_run(
        &self,
        run_id: &str,
        chat_session_id: &str,
        created_at: i64,
    ) -> Result<()> {
        diesel::sql_query(
            "INSERT INTO chat_runs (chat_session_id, run_id, subscribed_at)
             SELECT ?2, ?1, ?3
             WHERE EXISTS (SELECT 1 FROM runs WHERE id = ?1)
               AND EXISTS (SELECT 1 FROM chat_sessions WHERE id = ?2)
             ON CONFLICT(chat_session_id, run_id) DO UPDATE SET
               subscribed_at = COALESCE(chat_runs.subscribed_at, excluded.subscribed_at)",
        )
        .bind::<Text, _>(run_id)
        .bind::<Text, _>(chat_session_id)
        .bind::<BigInt, _>(created_at)
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn run_subscribers(&self, run_id: &str) -> Result<Vec<String>> {
        let rows = diesel::sql_query(
            "SELECT chat_session_id AS id FROM runs WHERE id = ?1 AND chat_session_id IS NOT NULL
             UNION SELECT chat_session_id FROM chat_runs
                   WHERE run_id = ?1 AND subscribed_at IS NOT NULL
             ORDER BY 1",
        )
        .bind::<Text, _>(run_id)
        .load::<ChatIdRow>(&mut *self.conn())?;
        Ok(rows.into_iter().map(|row| row.id).collect())
    }
}

fn shown_runs_sql() -> String {
    format!(
        "WITH notices(chat, run, delivered_at, client_turn_id) AS (
             SELECT chat_session_id, run_id, delivered_at, client_turn_id FROM run_notices
             WHERE kind = 'terminal' AND delivered_at IS NULL
             UNION ALL
             SELECT n.chat_session_id, n.run_id, n.delivered_at, n.client_turn_id FROM chat_sessions c
             CROSS JOIN run_notices n ON n.chat_session_id = c.id AND n.kind = 'terminal'
             WHERE n.delivered_at >= COALESCE((SELECT MAX(reply.updated_at) FROM chat_turns reply
                                               WHERE reply.session_id = c.id AND reply.state = 'completed'), -1)
         ), candidates(chat, run) AS (
             SELECT chat_session_id, id FROM runs
             WHERE chat_session_id IS NOT NULL AND {UNSETTLED_RUN}
             UNION SELECT s.chat_session_id, s.run_id FROM chat_runs s
                   WHERE s.subscribed_at IS NOT NULL
                     AND s.run_id IN (SELECT id FROM runs WHERE {UNSETTLED_RUN})
             UNION SELECT r.chat_session_id, r.id FROM run_monitor_events f
                   JOIN runs r ON r.id = f.run_id
                   WHERE r.chat_session_id IS NOT NULL AND {OPEN_FLAG}
             UNION SELECT s.chat_session_id, s.run_id FROM run_monitor_events f
                   JOIN runs r ON r.id = f.run_id
                   JOIN chat_runs s ON s.run_id = r.id AND s.subscribed_at IS NOT NULL
                   WHERE {OPEN_FLAG}
             UNION SELECT chat, run FROM notices n
                   WHERE NOT EXISTS (
                       SELECT 1 FROM chat_turns own
                       WHERE own.session_id = n.chat AND own.client_turn_id = n.client_turn_id
                         AND own.state = 'completed')
                     AND NOT EXISTS (
                       SELECT 1 FROM chat_turns reply
                       WHERE reply.session_id = n.chat AND reply.state = 'completed'
                         AND reply.updated_at > CASE WHEN n.delivered_at IS NOT NULL
                             THEN COALESCE((SELECT t.created_at FROM chat_turns t
                                            WHERE t.session_id = n.chat AND t.client_turn_id = n.client_turn_id),
                                           n.delivered_at)
                             ELSE (SELECT recovery.created_at FROM chat_turns t
                                   JOIN chat_turns recovery ON recovery.id = t.recovered_by_turn_id
                                   WHERE t.session_id = n.chat AND t.client_turn_id = n.client_turn_id)
                             END)
         ), shown(chat, run) AS (
             SELECT a.chat, r.id FROM candidates a
             JOIN runs r ON r.id = a.run
             WHERE {UNSETTLED_RUN} OR {kept_in_a}
         ), together(chat, run) AS (
             SELECT chat, run FROM shown
             UNION
             SELECT s.chat, r.id FROM shown s
             JOIN runs o ON o.id = s.run AND o.chat_session_id = s.chat
             JOIN runs r ON r.chat_session_id = s.chat AND r.id != o.id
                         AND r.created_at >= {launched_o}
                         AND r.created_at < COALESCE(
                             (SELECT MIN(t.created_at) FROM chat_turns t
                              WHERE t.session_id = s.chat AND t.created_at > o.created_at),
                             9223372036854775807)
             WHERE {kept_in_s}
         )
         SELECT a.chat, COALESCE(e.title, e.slug) AS experiment_name,
                COALESCE(e.slug, r.experiment_id) AS experiment_slug,
                (SELECT COUNT(*) FROM runs o WHERE o.experiment_id = r.experiment_id
                    AND (o.created_at, o.id) <= (r.created_at, r.id)) AS run_no,
                (SELECT COUNT(*) FROM runs o WHERE o.experiment_id = r.experiment_id) AS run_count,
                r.id, r.experiment_id, r.project_id, r.status, r.backend_json, r.command,
                r.created_at, r.updated_at, r.ended_at, r.exit_code, r.commit_sha,
                CASE WHEN r.status IN ('failed', 'lost') THEN r.result_markdown END
                    AS result_markdown,
                r.cancel_requested, r.chat_session_id, r.cancel_reason
         FROM together a
         JOIN runs r ON r.id = a.run
         LEFT JOIN local_experiments e ON e.id = r.experiment_id
         ORDER BY a.chat, r.id",
        kept_in_a = kept("r", "a.chat"),
        kept_in_s = kept("r", "s.chat"),
        launched_o = launched_in("s.chat", "o"),
    )
}

fn followed(run: &str, chat: &str) -> String {
    format!(
        "({run}.chat_session_id = {chat}
          OR EXISTS (SELECT 1 FROM chat_runs sub
                     WHERE sub.run_id = {run}.id AND sub.chat_session_id = {chat}
                       AND sub.subscribed_at IS NOT NULL))"
    )
}

fn kept(run: &str, chat: &str) -> String {
    format!(
        "({followed}
          AND NOT EXISTS (SELECT 1 FROM chat_runs d
                          WHERE d.run_id = {run}.id AND d.chat_session_id = {chat}
                            AND d.dismissed)
          AND NOT EXISTS (SELECT 1 FROM runs newer
                          WHERE newer.experiment_id = {run}.experiment_id
                            AND (newer.created_at, newer.id) > ({run}.created_at, {run}.id)
                            AND {newer_followed}))",
        followed = followed(run, chat),
        newer_followed = followed("newer", chat),
    )
}

fn launched_in(chat: &str, run: &str) -> String {
    format!(
        "(SELECT MAX(t.created_at) FROM chat_turns t
          WHERE t.session_id = {chat} AND t.created_at <= {run}.created_at)"
    )
}
