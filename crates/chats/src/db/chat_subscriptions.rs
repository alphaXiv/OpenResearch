use super::ChatsDb;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Nullable, Text};
use store::rows::{Exists, IdRow};
use store::schema;
use system::error::Result;
use system::lease::Leases;
use system::now_ms;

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

impl ChatsDb<'_> {
    pub fn subscribe_chat(
        self,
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

    pub fn pause_chat_subscription(self, subscriber: &str, target: &str) -> Result<bool> {
        use schema::chat_subscriptions as s;
        Ok(diesel::update(s::table.find((subscriber, target)))
            .set(s::paused.eq(true))
            .execute(&mut *self.conn())?
            == 1)
    }

    pub fn unsubscribe_chat(self, subscriber: &str, target: &str) -> Result<bool> {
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
        self,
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

    pub fn list_ready_chat_subscriptions(
        self,
        leases: &Leases,
    ) -> Result<Vec<ReadyChatSubscription>> {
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
            if !leases.at(self.data_dir()).chat_subscription_claimed(
                &subscription.subscriber_session_id,
                &subscription.target_session_id,
            )? {
                unclaimed.push(subscription);
            }
        }
        Ok(unclaimed)
    }

    pub fn untold_chat_answers(self, ready: &ReadyChatSubscription) -> Result<Vec<String>> {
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
        .load::<IdRow>(&mut *self.conn())?;
        Ok(answers.into_iter().map(|answer| answer.id).collect())
    }

    pub fn claim_chat_subscription(
        self,
        leases: &Leases,
        subscriber: &str,
        target: &str,
        event: ToldEvent,
    ) -> Result<Option<String>> {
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
             ) AS found"
        ))
        .bind::<Text, _>(subscriber)
        .bind::<Text, _>(target)
        .bind::<Text, _>(id)
        .get_result::<Exists>(&mut *self.conn())?
        .found;
        if !untold {
            return Ok(None);
        }
        let token = leases
            .at(self.data_dir())
            .claim_chat_subscription_lease(subscriber, target)?;
        tx.commit()?;
        Ok(token)
    }

    pub fn settle_chat_subscription(
        self,
        leases: &Leases,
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
        if !leases
            .at(self.data_dir())
            .release_chat_subscription_lease(subscriber, target, token)?
        {
            return Ok(false);
        }
        tx.commit()?;
        Ok(settled == 1)
    }
}
