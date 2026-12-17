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
        Ok(diesel::sql_query(
            "SELECT * FROM chat_turns
             WHERE session_id = ?1 AND user_message_id = ?2
             ORDER BY created_at, rowid LIMIT 1",
        )
        .bind::<Text, _>(session_id)
        .bind::<Text, _>(message_id)
        .get_result::<StoredChatTurn>(&mut *self.conn())
        .optional()?)
    }

    pub fn insert_queued_chat_message(self, message: &StoredQueuedChatMessage) -> Result<()> {
        let changed = diesel::sql_query(
            "INSERT INTO chat_queued_messages
             (id, session_id, client_turn_id, request_hash, payload_json, created_at)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6
             WHERE EXISTS (SELECT 1 FROM chat_sessions WHERE id = ?2)
             AND NOT EXISTS (SELECT 1 FROM chat_steer_receipts WHERE session_id = ?2 AND client_turn_id = ?3)",
        )
        .bind::<Text, _>(&message.id)
        .bind::<Text, _>(&message.session_id)
        .bind::<Text, _>(&message.client_turn_id)
        .bind::<Text, _>(&message.request_hash)
        .bind::<Jsonb, _>(&message.payload_json)
        .bind::<BigInt, _>(message.created_at)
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
        Ok(diesel::sql_query(
            "SELECT * FROM chat_queued_messages ORDER BY created_at ASC, rowid ASC",
        )
        .load(&mut *self.conn())?)
    }

    pub fn list_queued_chat_messages_for_session(
        self,
        session_id: &str,
    ) -> Result<Vec<StoredQueuedChatMessage>> {
        Ok(diesel::sql_query(
            "SELECT * FROM chat_queued_messages WHERE session_id = ?1
             ORDER BY created_at ASC, rowid ASC",
        )
        .bind::<diesel::sql_types::Text, _>(session_id)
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
            .filter(diesel::dsl::sql::<Bool>("id GLOB ").bind::<Text, _>(format!("msg_{hex}*")))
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
        Ok(diesel::sql_query(
            "INSERT OR IGNORE INTO chat_steer_receipts (session_id, client_turn_id, request_hash)
             SELECT ?1, ?2, ?3 WHERE EXISTS (SELECT 1 FROM chat_sessions WHERE id = ?1)
             AND NOT EXISTS (SELECT 1 FROM chat_turns WHERE session_id = ?1 AND client_turn_id = ?2)
             AND NOT EXISTS (SELECT 1 FROM chat_queued_messages WHERE session_id = ?1 AND client_turn_id = ?2)",
        )
        .bind::<Text, _>(session_id)
        .bind::<Text, _>(client_turn_id)
        .bind::<Text, _>(request_hash)
        .execute(&mut *self.conn())?
            == 1)
    }

    pub fn consume_queued_steer(self, id: &str) -> Result<()> {
        use schema::chat_queued_messages;
        let tx = self.begin_immediate()?;
        diesel::sql_query(
            "INSERT OR IGNORE INTO chat_steer_receipts (session_id, client_turn_id, request_hash, delivered)
             SELECT session_id, client_turn_id, request_hash, 1
             FROM chat_queued_messages
             WHERE id = ?1",
        )
        .bind::<Text, _>(id)
        .execute(&mut *self.conn())?;
        diesel::delete(chat_queued_messages::table.find(id)).execute(&mut *self.conn())?;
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
