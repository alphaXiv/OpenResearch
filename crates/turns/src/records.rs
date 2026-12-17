use store::{InvocationIdentity, Store, StoredChatSession};
use system::error::Result;
use system::usage::Cost;

use crate::db::{AcpSessionState, ChatTurnAdmission, StoredChatMessage, StoredChatTurn, TurnsDb};
use crate::Turns;

impl Turns {
    pub fn messages(store: &Store, session_id: &str) -> Result<Vec<StoredChatMessage>> {
        TurnsDb(store).list_chat_messages(session_id)
    }

    pub fn messages_since(
        store: &Store,
        session_id: &str,
        since: i64,
    ) -> Result<Vec<StoredChatMessage>> {
        TurnsDb(store).list_chat_messages_since(session_id, since)
    }

    pub fn message(store: &Store, id: &str) -> Result<Option<StoredChatMessage>> {
        TurnsDb(store).get_chat_message(id)
    }

    pub fn latest_turn(store: &Store, session_id: &str) -> Result<Option<StoredChatTurn>> {
        TurnsDb(store).latest_chat_turn(session_id)
    }

    pub fn recent_turns(
        store: &Store,
        session_id: &str,
        limit: usize,
    ) -> Result<Vec<StoredChatTurn>> {
        TurnsDb(store).recent_chat_turns(session_id, limit)
    }

    pub fn turn_by_client_id(
        store: &Store,
        session_id: &str,
        client_turn_id: &str,
    ) -> Result<Option<StoredChatTurn>> {
        TurnsDb(store).get_chat_turn_by_client_id(session_id, client_turn_id)
    }

    pub fn upsert_message(store: &Store, message: &StoredChatMessage) -> Result<()> {
        TurnsDb(store).upsert_chat_message(message)
    }

    pub fn upsert_message_on_branch(
        store: &Store,
        message: &StoredChatMessage,
    ) -> Result<Option<String>> {
        TurnsDb(store).upsert_chat_message_on_branch(message)
    }

    pub fn insert_message(store: &Store, message: &StoredChatMessage) -> Result<()> {
        TurnsDb(store).insert_chat_message(message)
    }

    pub fn fail_turn(
        store: &Store,
        turn_id: &str,
        delivery_state: &str,
        error_kind: &str,
        error_message: &str,
        recovery_action: Option<&str>,
    ) -> Result<bool> {
        TurnsDb(store).fail_chat_turn(
            turn_id,
            delivery_state,
            error_kind,
            error_message,
            recovery_action,
        )
    }

    pub fn append_turn(
        store: &Store,
        user_message: Option<&StoredChatMessage>,
        turn: &StoredChatTurn,
    ) -> Result<ChatTurnAdmission> {
        TurnsDb(store).append_chat_turn(user_message, turn)
    }

    pub fn turns_to_resume(store: &Store) -> Result<Vec<StoredChatTurn>> {
        TurnsDb(store).chat_turns_to_resume()
    }

    pub fn acp_state(store: &Store, session_id: &str) -> Result<Option<AcpSessionState>> {
        TurnsDb(store).acp_session_state(session_id)
    }

    pub fn ensure_acp_state(store: &Store, session_id: &str) -> Result<Option<AcpSessionState>> {
        TurnsDb(store).ensure_acp_session_state(session_id)
    }

    pub fn save_acp_state(store: &Store, session_id: &str, state: &AcpSessionState) -> Result<()> {
        TurnsDb(store).save_acp_session_state(session_id, state)
    }

    pub fn acp_launch_for(
        store: &Store,
        session: &StoredChatSession,
    ) -> Result<Option<AcpSessionState>> {
        TurnsDb(store).acp_launch_for_session(session)
    }

    pub fn record_native_reroute(
        store: &Store,
        call_id: &str,
        identity: &InvocationIdentity,
    ) -> Result<()> {
        TurnsDb(store).record_native_reroute(call_id, identity)
    }

    pub fn invocation_models(
        store: &Store,
        harness: &str,
        session_id: &str,
        since: i64,
    ) -> Result<Vec<String>> {
        TurnsDb(store).chat_invocation_models(harness, session_id, since)
    }

    pub fn last_reported_model(store: &Store, session_id: &str) -> Result<Option<String>> {
        TurnsDb(store).last_reported_chat_model(session_id)
    }

    pub fn finalize_usage_turns(store: &Store, turn_prefix: &str, outcome: &str) -> Result<()> {
        TurnsDb(store).finalize_usage_turns(turn_prefix, outcome)
    }

    pub fn chat_cost(store: &Store, session_id: &str) -> Result<Vec<Cost>> {
        TurnsDb(store).chat_cost(session_id)
    }
}
