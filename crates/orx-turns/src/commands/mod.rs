use std::sync::Arc;

pub mod agents;
pub mod harnesses;

#[derive(Clone)]
pub struct Cx {
    pub harnesses: Arc<harnesses::Harnesses>,
    pub gates: orx_projects::commands::gate::Gates,
    pub opencode_signins: Arc<crate::opencode_signin::SignIns>,
}
