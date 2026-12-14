mod plan_gate;

pub use orx_turns::harness::*;
pub use plan_gate::decide as plan_gate_decide;

pub struct OrxPlanGate;

impl orx_turns::chat::PlanGate for OrxPlanGate {
    fn command_is_readonly(&self, command: &str) -> bool {
        plan_gate::command_is_readonly(command)
    }
}

pub trait NewChatHost {
    fn new(
        opencode: std::sync::Arc<orx_turns::opencode::AgentHost>,
        codex: std::sync::Arc<orx_agents::codex::CodexHost>,
        claude: std::sync::Arc<orx_turns::claude::ClaudeHost>,
    ) -> Self;
}

impl NewChatHost for orx_chats::chat::ChatHost {
    fn new(
        opencode: std::sync::Arc<orx_turns::opencode::AgentHost>,
        codex: std::sync::Arc<orx_agents::codex::CodexHost>,
        claude: std::sync::Arc<orx_turns::claude::ClaudeHost>,
    ) -> Self {
        Self::with_plan_gate(opencode, codex, claude, std::sync::Arc::new(OrxPlanGate))
    }
}
