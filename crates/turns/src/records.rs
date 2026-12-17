use store::{InvocationIdentity, Store, StoredChatSession};
use system::error::Result;
use system::usage::Cost;

use crate::db::{AcpSessionState, ChatTurnAdmission, StoredChatMessage, StoredChatTurn, TurnsDb};
use crate::Turns;

impl Turns {
    pub fn set_native_session(
        store: &Store,
        session_id: &str,
        native_id: Option<&str>,
        fork_at: Option<&str>,
    ) -> Result<()> {
        TurnsDb(store).set_chat_session_native_fork(session_id, native_id, fork_at)
    }

    pub fn set_active_leaf(store: &Store, session_id: &str, leaf_id: Option<&str>) -> Result<()> {
        TurnsDb(store).set_chat_session_active_leaf(session_id, leaf_id)
    }

    pub fn set_archived(store: &Store, session_id: &str, archived: bool) -> Result<()> {
        TurnsDb(store).set_chat_session_archived(session_id, archived)
    }

    pub fn touch_chat(store: &Store, session_id: &str) -> Result<()> {
        TurnsDb(store).touch_chat_session(session_id)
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

    pub fn has_submission(store: &Store, session_id: &str, client_turn_id: &str) -> Result<bool> {
        TurnsDb(store).has_chat_submission(session_id, client_turn_id)
    }

    pub fn turns_to_resume(store: &Store) -> Result<Vec<StoredChatTurn>> {
        TurnsDb(store).chat_turns_to_resume()
    }

    pub fn steer_receipt(
        store: &Store,
        session_id: &str,
        client_turn_id: &str,
    ) -> Result<Option<(String, bool)>> {
        TurnsDb(store).steer_receipt(session_id, client_turn_id)
    }

    pub fn claim_steer(
        store: &Store,
        session_id: &str,
        client_turn_id: &str,
        request_hash: &str,
    ) -> Result<bool> {
        TurnsDb(store).claim_steer(session_id, client_turn_id, request_hash)
    }

    pub fn finish_steer(store: &Store, session_id: &str, client_turn_id: &str) -> Result<()> {
        TurnsDb(store).finish_steer(session_id, client_turn_id)
    }

    pub fn discard_steer(store: &Store, session_id: &str, client_turn_id: &str) -> Result<()> {
        TurnsDb(store).discard_steer(session_id, client_turn_id)
    }

    pub fn consume_queued_steer(store: &Store, queued_id: &str) -> Result<()> {
        TurnsDb(store).consume_queued_steer(queued_id)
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
