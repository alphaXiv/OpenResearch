use super::schema;
use super::ChatsDb;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Nullable, Text};
use system::error::Result;
use system::lease::Leases;
use system::now_ms;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatSubscription {
    pub subscriber_session_id: String,
    pub target_session_id: String,
    pub paused: bool,
    pub told_prompt_id: Option<String>,
    pub outstanding: bool,
}

#[derive(Debug, Clone, Copy)]
pub enum ToldEvent<'a> {
    Turn(&'a str),
    Prompt(&'a str),
}

#[derive(Debug, Clone)]
pub struct ReadyChatSubscription {
    pub subscriber_session_id: String,
    pub target_session_id: String,
    pub turn_id: String,
    pub turn_state: String,
    pub assistant_message_id: String,
    subscribed_at: i64,
    told_turn_id: Option<String>,
}

type SubscriptionRow = (String, String, bool, Option<String>, Option<String>, i64);

struct Subscribed {
    subscriber_session_id: String,
    target_session_id: String,
    paused: bool,
    told_turn_id: Option<String>,
    told_prompt_id: Option<String>,
    created_at: i64,
    turn: Option<turns::db::LatestTurn>,
}

struct Latest {
    row: Subscribed,
    idle: bool,
    pending: bool,
}

impl ChatsDb<'_> {
    fn latest_subscribed_turns(self, subscribers: Option<&[&str]>) -> Result<Vec<Latest>> {
        use schema::{chat_queued_messages as q, chat_subscriptions as s};
        let tx = self.begin_read()?;
        let mut query = s::table
            .select((
                s::subscriber_session_id,
                s::target_session_id,
                s::paused,
                s::told_turn_id,
                s::told_prompt_id,
                s::created_at,
            ))
            .into_boxed();
        if let Some(subscribers) = subscribers {
            query = query.filter(s::subscriber_session_id.eq_any(subscribers));
        }
        let subscriptions: Vec<SubscriptionRow> = query.load(&mut *self.conn())?;
        let latest = turns::db::latest_turns(
            self.0,
            &subscriptions
                .iter()
                .map(|row| row.1.as_str())
                .collect::<Vec<_>>(),
        )?;
        let rows: Vec<Subscribed> = subscriptions
            .into_iter()
            .map(
                |(
                    subscriber_session_id,
                    target_session_id,
                    paused,
                    told_turn_id,
                    told_prompt_id,
                    created_at,
                )| Subscribed {
                    turn: latest.get(&target_session_id).cloned(),
                    subscriber_session_id,
                    target_session_id,
                    paused,
                    told_turn_id,
                    told_prompt_id,
                    created_at,
                },
            )
            .collect();
        let targets: Vec<&str> = rows
            .iter()
            .map(|row| row.target_session_id.as_str())
            .collect();
        let queued: std::collections::HashSet<String> = q::table
            .filter(q::session_id.eq_any(&targets))
            .select(q::session_id)
            .distinct()
            .load::<String>(&mut *self.conn())?
            .into_iter()
            .collect();
        tx.commit()?;
        Ok(rows
            .into_iter()
            .map(|row| {
                let idle = row.turn.as_ref().is_some_and(|turn| {
                    matches!(turn.state.as_str(), "completed" | "failed" | "interrupted")
                }) && !queued.contains(&row.target_session_id);
                let told_latest =
                    row.turn.as_ref().map(|turn| turn.id.as_str()) == row.told_turn_id.as_deref();
                Latest {
                    pending: !(idle && told_latest),
                    idle,
                    row,
                }
            })
            .collect())
    }

    pub fn subscribe_chat(
        self,
        subscriber: &str,
        target: &str,
        told_turn_id: Option<&str>,
    ) -> Result<()> {
        use diesel::dsl::exists;
        use schema::{chat_sessions as c, chat_subscriptions as s};
        let targets = diesel::alias!(schema::chat_sessions as targets);
        diesel::insert_into(s::table)
            .values(
                c::table
                    .find(subscriber)
                    .filter(exists(targets.filter(targets.field(c::id).eq(target))))
                    .select((
                        c::id,
                        target.into_sql::<Text>(),
                        told_turn_id.into_sql::<Nullable<Text>>(),
                        now_ms().into_sql::<BigInt>(),
                    )),
            )
            .into_columns((
                s::subscriber_session_id,
                s::target_session_id,
                s::told_turn_id,
                s::created_at,
            ))
            .on_conflict_do_nothing()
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
        let mut latest =
            self.latest_subscribed_turns(subscriber.as_ref().map(std::slice::from_ref))?;
        latest.sort_by(|a, b| {
            (a.row.created_at, &a.row.target_session_id)
                .cmp(&(b.row.created_at, &b.row.target_session_id))
        });
        Ok(latest
            .into_iter()
            .map(|latest| ChatSubscription {
                subscriber_session_id: latest.row.subscriber_session_id,
                target_session_id: latest.row.target_session_id,
                paused: latest.row.paused,
                told_prompt_id: latest.row.told_prompt_id,
                outstanding: latest.pending,
            })
            .collect())
    }

    pub fn list_ready_chat_subscriptions(
        self,
        leases: &Leases,
        subscriber: Option<&str>,
    ) -> Result<Vec<ReadyChatSubscription>> {
        let tx = self.begin_read()?;
        let mut untold =
            self.latest_subscribed_turns(subscriber.as_ref().map(std::slice::from_ref))?;
        untold.retain(|latest| latest.idle && latest.pending && !latest.row.paused);
        let waiting = self.chats_waiting_on_own_delegates(
            &untold
                .iter()
                .map(|latest| latest.row.target_session_id.as_str())
                .collect::<Vec<_>>(),
        )?;
        tx.commit()?;
        let mut ready: Vec<(i64, ReadyChatSubscription)> = Vec::new();
        for Latest { row, .. } in untold {
            let Some(turn) = row.turn else {
                continue;
            };
            if waiting.contains(&row.target_session_id) {
                continue;
            }
            ready.push((
                turn.updated_at,
                ReadyChatSubscription {
                    subscriber_session_id: row.subscriber_session_id,
                    target_session_id: row.target_session_id,
                    turn_id: turn.id,
                    turn_state: turn.state,
                    assistant_message_id: turn.assistant_message_id,
                    subscribed_at: row.created_at,
                    told_turn_id: row.told_turn_id,
                },
            ));
        }
        ready.sort_by_key(|(updated_at, _)| *updated_at);
        let mut unclaimed = Vec::with_capacity(ready.len());
        for (_, subscription) in ready {
            if !leases.at(self.data_dir()).chat_subscription_claimed(
                &subscription.subscriber_session_id,
                &subscription.target_session_id,
            )? {
                unclaimed.push(subscription);
            }
        }
        Ok(unclaimed)
    }

    fn chats_waiting_on_own_delegates(
        self,
        chats: &[&str],
    ) -> Result<std::collections::HashSet<String>> {
        use schema::chat_sessions as c;
        let mut own = self.latest_subscribed_turns(Some(chats))?;
        own.retain(|latest| latest.pending);
        let parents: std::collections::HashMap<String, Option<String>> = c::table
            .filter(
                c::id.eq_any(
                    own.iter()
                        .map(|latest| latest.row.target_session_id.as_str()),
                ),
            )
            .select((c::id, c::delegate_parent_id))
            .load::<(String, Option<String>)>(&mut *self.conn())?
            .into_iter()
            .collect();
        Ok(own
            .into_iter()
            .filter(|latest| {
                parents
                    .get(&latest.row.target_session_id)
                    .and_then(Option::as_deref)
                    == Some(latest.row.subscriber_session_id.as_str())
            })
            .map(|latest| latest.row.subscriber_session_id)
            .collect())
    }

    pub fn untold_chat_answers(self, ready: &ReadyChatSubscription) -> Result<Vec<String>> {
        turns::db::untold_answers(
            self.0,
            &ready.target_session_id,
            &ready.turn_id,
            ready.subscribed_at,
            ready.told_turn_id.as_deref(),
        )
    }

    pub fn claim_chat_subscription(
        self,
        leases: &Leases,
        subscriber: &str,
        target: &str,
        event: ToldEvent,
    ) -> Result<Option<String>> {
        use schema::chat_subscriptions as s;
        let tx = self.begin_immediate()?;
        let Some((told_turn, told_prompt)) = s::table
            .find((subscriber, target))
            .select((s::told_turn_id, s::told_prompt_id))
            .first::<(Option<String>, Option<String>)>(&mut *self.conn())
            .optional()?
        else {
            return Ok(None);
        };
        let untold = match event {
            ToldEvent::Prompt(id) => told_prompt.as_deref() != Some(id),
            ToldEvent::Turn(id) => {
                told_turn.as_deref() != Some(id)
                    && match told_turn {
                        None => true,
                        Some(told_turn) => {
                            let position = |turn: &str| turns::db::turn_position(self.0, turn);
                            match (position(id)?, position(&told_turn)?) {
                                (Some(event), Some(told)) => event > told,
                                _ => true,
                            }
                        }
                    }
            }
        };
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
        let settled = {
            use schema::chat_subscriptions as s;
            let row = s::table.find((subscriber, target));
            if turn.is_none() && prompt.is_none() {
                usize::try_from(row.count().get_result::<i64>(&mut *self.conn())?)?
            } else {
                diesel::update(row)
                    .set((
                        turn.map(|turn| s::told_turn_id.eq(turn)),
                        prompt.map(|prompt| s::told_prompt_id.eq(prompt)),
                    ))
                    .execute(&mut *self.conn())?
            }
        };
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
