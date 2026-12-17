use super::TurnsDb;
use diesel::prelude::*;
use store::schema;
use system::error::Result;
use system::now_ms;

impl TurnsDb<'_> {
    pub fn set_chat_session_native_id(self, id: &str, native_id: Option<&str>) -> Result<()> {
        self.set_chat_session_native_fork(id, native_id, None)
    }

    pub fn set_chat_session_native_fork(
        self,
        id: &str,
        native_id: Option<&str>,
        fork_at: Option<&str>,
    ) -> Result<()> {
        use schema::chat_sessions as c;
        self.update_chat_session(
            id,
            (
                c::native_session_id.eq(native_id),
                c::native_fork_at.eq(fork_at),
                c::updated_at.eq(now_ms()),
            ),
        )
    }

    pub fn set_chat_session_active_leaf(self, id: &str, leaf_id: Option<&str>) -> Result<()> {
        self.update_chat_session(id, schema::chat_sessions::active_leaf_id.eq(leaf_id))
    }

    pub(crate) fn set_chat_session_context_usage(
        self,
        id: &str,
        usage: &serde_json::Value,
    ) -> Result<()> {
        self.update_chat_session(id, schema::chat_sessions::context_usage_json.eq(usage))
    }

    pub(crate) fn clear_chat_session_context_usage(self, id: &str) -> Result<()> {
        self.update_chat_session(
            id,
            schema::chat_sessions::context_usage_json.eq(None::<serde_json::Value>),
        )
    }

    pub(crate) fn set_chat_session_bootstrap_context(
        self,
        id: &str,
        context: Option<&str>,
    ) -> Result<()> {
        self.update_chat_session(id, schema::chat_sessions::bootstrap_context.eq(context))
    }

    pub(crate) fn clear_chat_session_plan_reset(self, id: &str) -> Result<()> {
        self.update_chat_session(id, schema::chat_sessions::plan_reset_pending.eq(false))
    }

    pub fn set_chat_session_archived(self, id: &str, archived: bool) -> Result<()> {
        self.update_chat_session(id, schema::chat_sessions::archived.eq(archived))
    }

    pub fn touch_chat_session(self, id: &str) -> Result<()> {
        self.update_chat_session(id, schema::chat_sessions::updated_at.eq(now_ms()))
    }
}
