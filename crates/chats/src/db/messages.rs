use super::ChatsDb;
use super::StoredQueuedChatMessage;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Jsonb, Text};
use store::schema;
use system::error::{anyhow, Result};
use turns::db::StoredChatMessage;
use turns::db::StoredChatTurn;

impl ChatsDb<'_> {
    pub fn chat_turn_for_user_message(
        self,
        session_id: &str,
        message_id: &str,
    ) -> Result<Option<StoredChatTurn>> {
        use schema::chat_turns as t;
        Ok(t::table
            .filter(t::session_id.eq(session_id))
            .filter(t::user_message_id.eq(message_id))
            .order((t::created_at, store_sql::rowid(t::table)))
            .select(StoredChatTurn::as_select())
            .first(&mut *self.conn())
            .optional()?)
    }

    pub fn insert_queued_chat_message(self, message: &StoredQueuedChatMessage) -> Result<()> {
        use diesel::dsl::{exists, not};
        use schema::{chat_queued_messages as q, chat_sessions as s, chat_steer_receipts as r};
        let changed = diesel::insert_into(q::table)
            .values(
                s::table
                    .find(&message.session_id)
                    .filter(not(exists(
                        r::table
                            .filter(r::session_id.eq(&message.session_id))
                            .filter(r::client_turn_id.eq(&message.client_turn_id)),
                    )))
                    .select((
                        message.id.as_str().into_sql::<Text>(),
                        s::id,
                        message.client_turn_id.as_str().into_sql::<Text>(),
                        message.request_hash.as_str().into_sql::<Text>(),
                        (&message.payload_json).into_sql::<Jsonb>(),
                        message.created_at.into_sql::<BigInt>(),
                    )),
            )
            .into_columns((
                q::id,
                q::session_id,
                q::client_turn_id,
                q::request_hash,
                q::payload_json,
                q::created_at,
            ))
            .execute(&mut *self.conn())?;
        if changed == 0 {
            return Err(anyhow!(
                "chat session not found or message already admitted as steering"
            ));
        }
        Ok(())
    }

    pub fn update_queued_chat_message(self, id: &str, payload: &serde_json::Value) -> Result<()> {
        use schema::chat_queued_messages;
        diesel::update(chat_queued_messages::table.find(id))
            .set(chat_queued_messages::payload_json.eq(payload))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn delete_queued_chat_message(self, id: &str) -> Result<()> {
        use schema::chat_queued_messages;
        diesel::delete(chat_queued_messages::table.find(id)).execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn delete_queued_chat_messages_for_session(self, session_id: &str) -> Result<()> {
        use schema::chat_queued_messages;
        diesel::delete(
            chat_queued_messages::table.filter(chat_queued_messages::session_id.eq(session_id)),
        )
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn list_queued_chat_messages(self) -> Result<Vec<StoredQueuedChatMessage>> {
        use schema::chat_queued_messages as q;
        Ok(q::table
            .order((q::created_at.asc(), store_sql::rowid(q::table).asc()))
            .select(StoredQueuedChatMessage::as_select())
            .load(&mut *self.conn())?)
    }

    pub fn list_queued_chat_messages_for_session(
        self,
        session_id: &str,
    ) -> Result<Vec<StoredQueuedChatMessage>> {
        use schema::chat_queued_messages as q;
        Ok(q::table
            .filter(q::session_id.eq(session_id))
            .order((q::created_at.asc(), store_sql::rowid(q::table).asc()))
            .select(StoredQueuedChatMessage::as_select())
            .load(&mut *self.conn())?)
    }

    pub fn mark_chat_turn_recovered_with_message(
        self,
        id: &str,
        recovered_by: &str,
        message: &StoredChatMessage,
    ) -> Result<bool> {
        let transaction = self.begin_immediate()?;
        let changed = self.mark_chat_turn_recovered(id, recovered_by)?;
        if changed {
            turns::Turns::upsert_message(self.0, message)?;
        }
        transaction.commit()?;
        Ok(changed)
    }

    pub fn has_chat_messages(self, session_id: &str) -> Result<bool> {
        use schema::chat_messages;
        Ok(diesel::select(diesel::dsl::exists(
            chat_messages::table.filter(chat_messages::session_id.eq(session_id)),
        ))
        .get_result(&mut *self.conn())?)
    }

    pub fn chat_message_ids_with_prefix(self, hex: &str) -> Result<Vec<String>> {
        use schema::chat_messages;
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(Vec::new());
        }
        Ok(chat_messages::table
            .filter(store_sql::glob(format!("msg_{hex}*"), chat_messages::id))
            .select(chat_messages::id)
            .limit(2)
            .load(&mut *self.conn())?)
    }

    pub fn steer_receipt(
        self,
        session_id: &str,
        client_turn_id: &str,
    ) -> Result<Option<(String, bool)>> {
        use schema::chat_steer_receipts;
        Ok(chat_steer_receipts::table
            .find((session_id, client_turn_id))
            .select((
                chat_steer_receipts::request_hash,
                chat_steer_receipts::delivered,
            ))
            .first(&mut *self.conn())
            .optional()?)
    }

    pub fn claim_steer(
        self,
        session_id: &str,
        client_turn_id: &str,
        request_hash: &str,
    ) -> Result<bool> {
        use diesel::dsl::{exists, not};
        use schema::{
            chat_queued_messages as q, chat_sessions as s, chat_steer_receipts as r,
            chat_turns as t,
        };
        Ok(diesel::insert_or_ignore_into(r::table)
            .values(
                s::table
                    .find(session_id)
                    .filter(not(exists(
                        t::table
                            .filter(t::session_id.eq(session_id))
                            .filter(t::client_turn_id.eq(client_turn_id)),
                    )))
                    .filter(not(exists(
                        q::table
                            .filter(q::session_id.eq(session_id))
                            .filter(q::client_turn_id.eq(client_turn_id)),
                    )))
                    .select((
                        s::id,
                        client_turn_id.into_sql::<Text>(),
                        request_hash.into_sql::<Text>(),
                    )),
            )
            .into_columns((r::session_id, r::client_turn_id, r::request_hash))
            .execute(&mut *self.conn())?
            == 1)
    }

    pub fn consume_queued_steer(self, id: &str) -> Result<()> {
        use schema::{chat_queued_messages as q, chat_steer_receipts as r};
        let tx = self.begin_immediate()?;
        diesel::insert_or_ignore_into(r::table)
            .values(q::table.find(id).select((
                q::session_id,
                q::client_turn_id,
                q::request_hash,
                true.into_sql::<Bool>(),
            )))
            .into_columns((
                r::session_id,
                r::client_turn_id,
                r::request_hash,
                r::delivered,
            ))
            .execute(&mut *self.conn())?;
        diesel::delete(q::table.find(id)).execute(&mut *self.conn())?;
        tx.commit()?;
        Ok(())
    }

    pub fn finish_steer(self, session_id: &str, client_turn_id: &str) -> Result<()> {
        use schema::chat_steer_receipts;
        diesel::update(chat_steer_receipts::table.find((session_id, client_turn_id)))
            .set(chat_steer_receipts::delivered.eq(true))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn discard_steer(self, session_id: &str, client_turn_id: &str) -> Result<()> {
        use schema::chat_steer_receipts;
        diesel::delete(
            chat_steer_receipts::table
                .find((session_id, client_turn_id))
                .filter(chat_steer_receipts::delivered.eq(false)),
        )
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn has_chat_submission(self, session_id: &str, client_turn_id: &str) -> Result<bool> {
        use diesel::dsl::exists;
        use schema::{chat_queued_messages, chat_steer_receipts, chat_turns};
        Ok(diesel::select(
            exists(
                chat_queued_messages::table
                    .filter(chat_queued_messages::session_id.eq(session_id))
                    .filter(chat_queued_messages::client_turn_id.eq(client_turn_id)),
            )
            .or(exists(
                chat_turns::table
                    .filter(chat_turns::session_id.eq(session_id))
                    .filter(chat_turns::client_turn_id.eq(client_turn_id)),
            ))
            .or(exists(
                chat_steer_receipts::table
                    .find((session_id, client_turn_id))
                    .filter(chat_steer_receipts::delivered.eq(true)),
            )),
        )
        .get_result(&mut *self.conn())?)
    }
}
