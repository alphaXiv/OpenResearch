use super::TurnsDb;
use system::error::Result;

impl TurnsDb<'_> {
    pub(crate) fn swarm_member_is_running(self, session_id: &str) -> Result<bool> {
        let chats = store::owners()?.chats;
        let Some(swarm_id) = chats.swarm_of_member(self.0, session_id)? else {
            return Ok(false);
        };
        Ok(chats
            .swarm_status(self.0, &swarm_id)?
            .is_some_and(|(status, _)| status == "running"))
    }

    pub(crate) fn swarm_status(self, swarm_id: &str) -> Result<Option<(String, Option<String>)>> {
        store::owners()?.chats.swarm_status(self.0, swarm_id)
    }
}
