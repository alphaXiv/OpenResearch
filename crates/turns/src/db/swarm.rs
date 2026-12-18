use super::TurnsDb;
use system::error::Result;

impl TurnsDb<'_> {
    pub(crate) fn swarm_member_is_running(
        self,
        owners: store::Owners,
        session_id: &str,
    ) -> Result<bool> {
        let chats = owners.chats;
        let Some(swarm_id) = chats.swarm_of_member(self.0, session_id)? else {
            return Ok(false);
        };
        Ok(chats
            .swarm_status(self.0, &swarm_id)?
            .is_some_and(|(status, _)| status == "running"))
    }
}
