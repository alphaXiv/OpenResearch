use std::path::PathBuf;

use crate::chat::TurnObserver;
use crate::error::Result;
pub use orx_store::*;

pub trait TurnStoreExt: Sized {
    fn open() -> Result<Self>;
    fn open_at(dir: PathBuf) -> Result<Self>;
    fn create_chat_session(&self, s: &StoredChatSession) -> Result<()>;
    fn open_read_only(dir: PathBuf) -> Result<Self>;
    fn ensure_acp_session_state(&self, session_id: &str) -> Result<Option<AcpSessionState>>;
    fn update_chat_turn_progress(
        &self,
        observer: &dyn TurnObserver,
        id: &str,
        state: &str,
        delivery_state: &str,
        attempt_count: i64,
        next_retry_at: Option<i64>,
    ) -> Result<()>;
}

impl TurnStoreExt for Store {
    fn open() -> Result<Self> {
        Store::open_with(require_imported)
    }

    fn open_at(dir: PathBuf) -> Result<Self> {
        Store::open_at_with(dir, require_imported)
    }

    fn open_read_only(dir: PathBuf) -> Result<Self> {
        Store::open_read_only_with(dir, require_imported)
    }

    fn create_chat_session(&self, s: &StoredChatSession) -> Result<()> {
        self.create_chat_session_with(s, crate::acp::registered_definitions)
    }

    fn ensure_acp_session_state(&self, session_id: &str) -> Result<Option<AcpSessionState>> {
        self.ensure_acp_session_state_with(session_id, crate::acp::registered_definitions)
    }

    fn update_chat_turn_progress(
        &self,
        observer: &dyn TurnObserver,
        id: &str,
        state: &str,
        delivery_state: &str,
        attempt_count: i64,
        next_retry_at: Option<i64>,
    ) -> Result<()> {
        if self.update_chat_turn_progress_raw(
            id,
            state,
            delivery_state,
            attempt_count,
            next_retry_at,
        )? {
            observer.turn_progressed(self, id);
        }
        Ok(())
    }
}
