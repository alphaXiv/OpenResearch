use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Jsonb, Nullable, Text};

use super::{is_terminal_status, now_ms, schema, ChatIdRow, Contact, Store, StoredRun};
use crate::error::Result;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delegation {
    pub depth: u32,
    pub parent: Option<String>,
    pub may_delegate: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, QueryableByName)]
pub struct ChatSubscription {
    #[diesel(sql_type = Text)]
    pub subscriber_session_id: String,
    #[diesel(sql_type = Text)]
    pub target_session_id: String,
    #[diesel(sql_type = Bool)]
    pub paused: bool,
    #[diesel(sql_type = Nullable<Text>)]
    pub told_prompt_id: Option<String>,
    #[diesel(sql_type = Bool)]
    pub outstanding: bool,
}

#[derive(Debug, Clone, Copy)]
pub enum ToldEvent<'a> {
    Turn(&'a str),
    Prompt(&'a str),
}

#[derive(Debug, Clone, QueryableByName)]
pub struct ReadyChatSubscription {
    #[diesel(sql_type = Text)]
    pub subscriber_session_id: String,
    #[diesel(sql_type = Text)]
    pub target_session_id: String,
    #[diesel(sql_type = Text)]
    pub turn_id: String,
    #[diesel(sql_type = Text)]
    pub turn_state: String,
    #[diesel(sql_type = Text)]
    pub assistant_message_id: String,
    #[diesel(sql_type = BigInt)]
    subscribed_at: i64,
    #[diesel(sql_type = Nullable<Text>)]
    told_turn_id: Option<String>,
}

const LATEST_SUBSCRIBED_TURNS: &str = "subscribed AS (
    SELECT s.subscriber_session_id, s.target_session_id, s.paused, s.told_turn_id,
           s.told_prompt_id, s.created_at,
           t.id AS turn_id, t.state,
           t.assistant_message_id, t.updated_at,
           t.state IN ('completed', 'failed', 'interrupted') AND NOT EXISTS (
               SELECT 1 FROM chat_queued_messages q
               WHERE q.session_id = s.target_session_id
           ) AS idle
    FROM chat_subscriptions s
    LEFT JOIN chat_turns t ON t.id = (
        SELECT id FROM chat_turns WHERE session_id = s.target_session_id
        ORDER BY created_at DESC, rowid DESC LIMIT 1
    )
),
latest AS (
    SELECT *, NOT (idle IS 1 AND told_turn_id IS turn_id) AS pending FROM subscribed
)";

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

    pub fn record_chat_delegate(
        &self,
        child: &str,
        parent: &str,
        may_delegate: bool,
    ) -> Result<()> {
        diesel::sql_query(
            "UPDATE chat_sessions SET delegate_parent_id = ?2, may_delegate = ?3, delegated_at = ?4
             WHERE id = ?1 AND delegate_parent_id IS NULL
               AND EXISTS (SELECT 1 FROM chat_sessions WHERE id = ?2)",
        )
        .bind::<Text, _>(child)
        .bind::<Text, _>(parent)
        .bind::<Bool, _>(may_delegate)
        .bind::<BigInt, _>(now_ms())
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn remove_chat_delegate(&self, id: &str) -> Result<bool> {
        use schema::chat_sessions;
        Ok(diesel::update(
            chat_sessions::table
                .filter(chat_sessions::id.eq(id))
                .filter(chat_sessions::delegate_parent_id.is_not_null()),
        )
        .set((
            chat_sessions::delegate_parent_id.eq(None::<String>),
            chat_sessions::may_delegate.eq(None::<bool>),
            chat_sessions::delegated_at.eq(None::<i64>),
        ))
        .execute(&mut *self.conn())?
            == 1)
    }

    pub fn chat_delegates_of(&self, parent: &str) -> Result<Vec<String>> {
        use schema::chat_sessions;
        Ok(chat_sessions::table
            .filter(chat_sessions::delegate_parent_id.eq(parent))
            .order((chat_sessions::delegated_at, chat_sessions::id))
            .select(chat_sessions::id)
            .load(&mut *self.conn())?)
    }

    pub fn delegation(&self, id: &str) -> Result<Delegation> {
        #[derive(QueryableByName)]
        struct Chain {
            #[diesel(sql_type = BigInt)]
            depth: i64,
            #[diesel(sql_type = Nullable<Text>)]
            parent: Option<String>,
            #[diesel(sql_type = Bool)]
            may_delegate: bool,
        }
        let chain = diesel::sql_query(
            "WITH RECURSIVE chain(id, depth) AS (
                 SELECT ?1, 0
                 UNION ALL
                 SELECT d.delegate_parent_id, chain.depth + 1 FROM chain
                 JOIN chat_sessions d ON d.id = chain.id AND d.delegate_parent_id IS NOT NULL
             )
             SELECT (SELECT MAX(depth) FROM chain) AS depth, d.delegate_parent_id AS parent,
                    CASE WHEN d.delegate_parent_id IS NULL THEN 1
                         ELSE COALESCE(d.may_delegate, 1) END AS may_delegate
             FROM (SELECT 1) LEFT JOIN chat_sessions d ON d.id = ?1",
        )
        .bind::<Text, _>(id)
        .get_result::<Chain>(&mut *self.conn())?;
        Ok(Delegation {
            depth: u32::try_from(chain.depth)?,
            parent: chain.parent,
            may_delegate: chain.may_delegate,
        })
    }

    pub fn subscribe_chat(
        &self,
        subscriber: &str,
        target: &str,
        told_turn_id: Option<&str>,
    ) -> Result<()> {
        diesel::sql_query(
            "INSERT INTO chat_subscriptions
             (subscriber_session_id, target_session_id, told_turn_id, created_at)
             SELECT ?1, ?2, ?3, ?4
             WHERE EXISTS (SELECT 1 FROM chat_sessions WHERE id = ?1)
               AND EXISTS (SELECT 1 FROM chat_sessions WHERE id = ?2)
             ON CONFLICT DO NOTHING",
        )
        .bind::<Text, _>(subscriber)
        .bind::<Text, _>(target)
        .bind::<Nullable<Text>, _>(told_turn_id)
        .bind::<BigInt, _>(now_ms())
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn pause_chat_subscription(&self, subscriber: &str, target: &str) -> Result<bool> {
        use schema::chat_subscriptions as s;
        Ok(diesel::update(s::table.find((subscriber, target)))
            .set(s::paused.eq(true))
            .execute(&mut *self.conn())?
            == 1)
    }

    pub fn unsubscribe_chat(&self, subscriber: &str, target: &str) -> Result<bool> {
        use schema::chat_subscriptions as s;
        Ok(diesel::delete(
            s::table
                .find((subscriber, target))
                .filter(s::paused.eq(false)),
        )
        .execute(&mut *self.conn())?
            == 1)
    }

    pub fn list_chat_subscriptions(
        &self,
        subscriber: Option<&str>,
    ) -> Result<Vec<ChatSubscription>> {
        Ok(diesel::sql_query(format!(
            "WITH {LATEST_SUBSCRIBED_TURNS}
             SELECT subscriber_session_id, target_session_id, paused, told_prompt_id,
                    pending AS outstanding
             FROM latest
             WHERE ?1 IS NULL OR subscriber_session_id = ?1
             ORDER BY created_at, target_session_id"
        ))
        .bind::<Nullable<Text>, _>(subscriber)
        .load(&mut *self.conn())?)
    }

    pub fn list_ready_chat_subscriptions(&self) -> Result<Vec<ReadyChatSubscription>> {
        let ready = diesel::sql_query(format!(
            "WITH {LATEST_SUBSCRIBED_TURNS}
             SELECT subscriber_session_id, target_session_id, turn_id, state AS turn_state,
                    assistant_message_id, created_at AS subscribed_at, told_turn_id
             FROM latest l
             WHERE l.idle AND l.paused = 0
               AND l.told_turn_id IS NOT l.turn_id
               AND NOT EXISTS (
                   SELECT 1 FROM latest own
                   JOIN chat_sessions d ON d.id = own.target_session_id
                       AND d.delegate_parent_id = own.subscriber_session_id
                   WHERE own.subscriber_session_id = l.target_session_id
                     AND own.pending
               )
             ORDER BY l.updated_at"
        ))
        .load::<ReadyChatSubscription>(&mut *self.conn())?;
        let mut unclaimed = Vec::with_capacity(ready.len());
        for subscription in ready {
            if !self.chat_subscription_claimed(
                &subscription.subscriber_session_id,
                &subscription.target_session_id,
            )? {
                unclaimed.push(subscription);
            }
        }
        Ok(unclaimed)
    }

    pub fn untold_chat_answers(&self, ready: &ReadyChatSubscription) -> Result<Vec<String>> {
        let answers = diesel::sql_query(
            "SELECT e.assistant_message_id AS id FROM chat_turns e
             JOIN chat_turns now ON now.id = ?2
             WHERE e.session_id = ?1 AND e.id != now.id
               AND e.state IN ('completed', 'failed', 'interrupted')
               AND e.updated_at >= ?3
               AND (e.created_at, e.rowid) < (now.created_at, now.rowid)
               AND NOT EXISTS (
                   SELECT 1 FROM chat_turns told WHERE told.id = ?4
                     AND (e.created_at, e.rowid) <= (told.created_at, told.rowid)
               )
             ORDER BY e.created_at, e.rowid",
        )
        .bind::<Text, _>(&ready.target_session_id)
        .bind::<Text, _>(&ready.turn_id)
        .bind::<BigInt, _>(ready.subscribed_at)
        .bind::<Nullable<Text>, _>(ready.told_turn_id.as_deref())
        .load::<ChatIdRow>(&mut *self.conn())?;
        Ok(answers.into_iter().map(|answer| answer.id).collect())
    }

    pub fn claim_chat_subscription(
        &self,
        subscriber: &str,
        target: &str,
        event: ToldEvent,
    ) -> Result<Option<String>> {
        #[derive(QueryableByName)]
        struct Untold {
            #[diesel(sql_type = Bool)]
            untold: bool,
        }
        let (told, id, newer) = match event {
            ToldEvent::Turn(id) => (
                "told_turn_id",
                id,
                "AND NOT EXISTS (
                     SELECT 1 FROM chat_turns e JOIN chat_turns t ON t.id = told_turn_id
                     WHERE e.id = ?3 AND (e.created_at, e.rowid) <= (t.created_at, t.rowid)
                 )",
            ),
            ToldEvent::Prompt(id) => ("told_prompt_id", id, ""),
        };
        let tx = self.begin_immediate()?;
        let untold = diesel::sql_query(format!(
            "SELECT EXISTS (
                 SELECT 1 FROM chat_subscriptions
                 WHERE subscriber_session_id = ?1 AND target_session_id = ?2
                   AND {told} IS NOT ?3 {newer}
             ) AS untold"
        ))
        .bind::<Text, _>(subscriber)
        .bind::<Text, _>(target)
        .bind::<Text, _>(id)
        .get_result::<Untold>(&mut *self.conn())?
        .untold;
        if !untold {
            return Ok(None);
        }
        let token = self.claim_chat_subscription_lease(subscriber, target)?;
        tx.commit()?;
        Ok(token)
    }

    pub fn settle_chat_subscription(
        &self,
        subscriber: &str,
        target: &str,
        token: &str,
        told: Option<ToldEvent>,
    ) -> Result<bool> {
        let (turn, prompt) = match told {
            Some(ToldEvent::Turn(id)) => (Some(id), None),
            Some(ToldEvent::Prompt(id)) => (None, Some(id)),
            None => (None, None),
        };
        let tx = self.begin_immediate()?;
        let settled = diesel::sql_query(
            "UPDATE chat_subscriptions
             SET told_turn_id = COALESCE(?3, told_turn_id),
                 told_prompt_id = COALESCE(?4, told_prompt_id)
             WHERE subscriber_session_id = ?1 AND target_session_id = ?2",
        )
        .bind::<Text, _>(subscriber)
        .bind::<Text, _>(target)
        .bind::<Nullable<Text>, _>(turn)
        .bind::<Nullable<Text>, _>(prompt)
        .execute(&mut *self.conn())?;
        if !self.release_chat_subscription_lease(subscriber, target, token)? {
            return Ok(false);
        }
        tx.commit()?;
        Ok(settled == 1)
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
