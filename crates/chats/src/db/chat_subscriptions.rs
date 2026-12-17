use super::ChatsDb;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Nullable, Text};
use store::schema;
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

#[derive(Queryable)]
struct LatestTurn {
    id: String,
    state: String,
    assistant_message_id: String,
    updated_at: i64,
}

#[derive(Queryable)]
struct Subscribed {
    subscriber_session_id: String,
    target_session_id: String,
    paused: bool,
    told_turn_id: Option<String>,
    told_prompt_id: Option<String>,
    created_at: i64,
    turn: Option<LatestTurn>,
}

struct Latest {
    row: Subscribed,
    idle: bool,
    pending: bool,
}

impl ChatsDb<'_> {
    fn latest_subscribed_turns(self, subscriber: Option<&str>) -> Result<Vec<Latest>> {
        use schema::{chat_queued_messages as q, chat_subscriptions as s, chat_turns as t};
        let newest = diesel::alias!(schema::chat_turns as newest);
        let mut query = s::table
            .left_join(
                t::table.on(t::id.nullable().eq(newest
                    .filter(newest.field(t::session_id).eq(s::target_session_id))
                    .order((
                        newest.field(t::created_at).desc(),
                        store_sql::alias_rowid(newest).desc(),
                    ))
                    .select(newest.field(t::id))
                    .limit(1)
                    .single_value())),
            )
            .select((
                s::subscriber_session_id,
                s::target_session_id,
                s::paused,
                s::told_turn_id,
                s::told_prompt_id,
                s::created_at,
                (t::id, t::state, t::assistant_message_id, t::updated_at).nullable(),
            ))
            .into_boxed();
        if let Some(subscriber) = subscriber {
            query = query.filter(s::subscriber_session_id.eq(subscriber));
        }
        let rows: Vec<Subscribed> = query.load(&mut *self.conn())?;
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
        let mut latest = self.latest_subscribed_turns(subscriber)?;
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
    ) -> Result<Vec<ReadyChatSubscription>> {
        use schema::chat_sessions as c;
        let latest = self.latest_subscribed_turns(None)?;
        let targets: Vec<&str> = latest
            .iter()
            .map(|latest| latest.row.target_session_id.as_str())
            .collect();
        let delegates: std::collections::HashMap<String, Option<String>> = c::table
            .filter(c::id.eq_any(&targets))
            .select((c::id, c::delegate_parent_id))
            .load::<(String, Option<String>)>(&mut *self.conn())?
            .into_iter()
            .collect();
        let waits_on_own_delegate = |subscriber: &str| {
            latest.iter().any(|own| {
                own.pending
                    && own.row.subscriber_session_id == subscriber
                    && delegates
                        .get(&own.row.target_session_id)
                        .and_then(Option::as_deref)
                        == Some(own.row.subscriber_session_id.as_str())
            })
        };
        let mut ready: Vec<(i64, ReadyChatSubscription)> = Vec::new();
        for l in &latest {
            let Some(turn) = l.row.turn.as_ref() else {
                continue;
            };
            if !l.idle
                || l.row.paused
                || l.row.told_turn_id.as_deref() == Some(turn.id.as_str())
                || waits_on_own_delegate(&l.row.target_session_id)
            {
                continue;
            }
            ready.push((
                turn.updated_at,
                ReadyChatSubscription {
                    subscriber_session_id: l.row.subscriber_session_id.clone(),
                    target_session_id: l.row.target_session_id.clone(),
                    turn_id: turn.id.clone(),
                    turn_state: turn.state.clone(),
                    assistant_message_id: turn.assistant_message_id.clone(),
                    subscribed_at: l.row.created_at,
                    told_turn_id: l.row.told_turn_id.clone(),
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

    pub fn untold_chat_answers(self, ready: &ReadyChatSubscription) -> Result<Vec<String>> {
        use diesel::dsl::{exists, not};
        use schema::chat_turns as e;
        let (now, told) = diesel::alias!(schema::chat_turns as now, schema::chat_turns as told);
        let mut query = e::table
            .inner_join(now.on(now.field(e::id).eq(&ready.turn_id)))
            .filter(e::session_id.eq(&ready.target_session_id))
            .filter(e::id.ne(now.field(e::id)))
            .filter(e::state.eq_any(["completed", "failed", "interrupted"]))
            .filter(e::updated_at.ge(ready.subscribed_at))
            .filter(store_sql::row_lt(
                (e::created_at, store_sql::rowid(e::table)),
                (now.field(e::created_at), store_sql::alias_rowid(now)),
            ))
            .select(e::assistant_message_id)
            .order((e::created_at, store_sql::rowid(e::table)))
            .into_boxed();
        if let Some(told_turn_id) = ready.told_turn_id.as_deref() {
            query = query.filter(not(exists(
                told.filter(told.field(e::id).eq(told_turn_id))
                    .filter(store_sql::row_le(
                        (e::created_at, store_sql::rowid(e::table)),
                        (told.field(e::created_at), store_sql::alias_rowid(told)),
                    )),
            )));
        }
        Ok(query.load(&mut *self.conn())?)
    }

    pub fn claim_chat_subscription(
        self,
        leases: &Leases,
        subscriber: &str,
        target: &str,
        event: ToldEvent,
    ) -> Result<Option<String>> {
        use schema::{chat_subscriptions as s, chat_turns as t};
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
                            let position = |turn: &str| {
                                t::table
                                    .find(turn)
                                    .select((t::created_at, store_sql::rowid(t::table)))
                                    .first::<(i64, i64)>(&mut *self.conn())
                                    .optional()
                            };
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
