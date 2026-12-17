use super::ChatsDb;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Jsonb, Text};
use store::schema;
use system::error::{anyhow, Result};
use turns::db::StoredChatMessage;
use turns::db::StoredChatTurn;
use turns::db::StoredQueuedChatMessage;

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

    pub fn consume_queued_steer_message(self, id: &str) -> Result<()> {
        use schema::chat_queued_messages;
        let tx = self.begin_immediate()?;
        diesel::sql_query(
            "INSERT OR IGNORE INTO chat_steer_receipts (session_id, client_turn_id, request_hash, delivered)
             SELECT session_id, client_turn_id, request_hash, 1
             FROM chat_queued_messages
             WHERE id = ?1",
        )
        .bind::<diesel::sql_types::Text, _>(id)
        .execute(&mut *self.conn())?;
        diesel::delete(chat_queued_messages::table.find(id)).execute(&mut *self.conn())?;
        tx.commit()?;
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
        let changed = turns::db::TurnsDb(self.0).mark_chat_turn_recovered(id, recovered_by)?;
        if changed {
            turns::db::TurnsDb(self.0).upsert_chat_message(message)?;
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
}
