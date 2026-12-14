use std::sync::Arc;

pub mod chats;
pub mod swarm;

#[derive(Clone)]
pub struct Cx {
    pub chat: Arc<crate::chat::ChatHost>,
    pub harnesses: Arc<orx_turns::commands::harnesses::Harnesses>,
    pub gates: orx_projects::commands::gate::Gates,
    pub swarm_coordinator: crate::swarm::SwarmCoordinatorHandle,
    pub project_creation_lock: Arc<tokio::sync::Mutex<()>>,
}
