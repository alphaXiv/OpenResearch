use super::TurnsDb;
use diesel::prelude::*;
use diesel::OptionalExtension;
use store::schema::{swarm_members, swarms};
use system::error::Result;

impl TurnsDb<'_> {
    pub(crate) fn swarm_member_is_running(self, session_id: &str) -> Result<bool> {
        let Some(swarm_id) = swarm_members::table
            .filter(swarm_members::session_id.eq(session_id))
            .select(swarm_members::swarm_id)
            .first::<String>(&mut *self.conn())
            .optional()?
        else {
            return Ok(false);
        };
        Ok(self
            .swarm_status(&swarm_id)?
            .is_some_and(|(status, _)| status == "running"))
    }

    pub(crate) fn swarm_status(self, swarm_id: &str) -> Result<Option<(String, Option<String>)>> {
        Ok(swarms::table
            .find(swarm_id)
            .select((swarms::status, swarms::companion_session_id))
            .first(&mut *self.conn())
            .optional()?)
    }
}
