mod plan_gate;

pub use orx_turns::harness::*;
pub use plan_gate::decide as plan_gate_decide;

pub struct OrxPlanGate;

impl orx_turns::chat::PlanGate for OrxPlanGate {
    fn command_is_readonly(&self, command: &str) -> bool {
        plan_gate::command_is_readonly(command)
    }
}
