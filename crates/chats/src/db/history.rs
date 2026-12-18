use super::schema;
use diesel::prelude::*;

#[derive(Debug, Clone, Queryable, Selectable)]
#[diesel(table_name = schema::chat_queued_messages, check_for_backend(diesel::sqlite::Sqlite))]
pub struct StoredQueuedChatMessage {
    pub id: String,
    pub session_id: String,
    pub client_turn_id: String,
    pub request_hash: String,
    pub payload_json: serde_json::Value,
    pub created_at: i64,
}
