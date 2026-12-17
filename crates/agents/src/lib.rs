mod accounts;
mod acp;
mod antigravity;
pub mod catalog;
mod claude;
mod codex;
pub mod commands;
pub mod contract;
mod cursor;
pub mod hooks;
mod isolated_sessions;
mod lifecycle;
pub mod managed;
pub mod models;
pub mod native_chats;
pub mod native_store;
mod one_shots;
mod opencode;
mod options;
mod plan_gate;
pub mod profiles;
mod registry;
pub mod setup;
mod shared;
pub mod subagents;
pub mod title;
pub mod transcript;
pub mod usage;

pub use acp::{
    presets as custom_agent_presets, registered_definitions as custom_agent_definitions,
    telemetry_id as custom_agent_telemetry_id,
};
pub use antigravity::invocation_sample_id as gate_invocation_sample_id;
pub use contract::{
    Adoption, CompactOutcome, FailureCause, HarnessAuthState, HarnessInfo, OneShot,
    OneShotAuthError, OneShotQuality, OneShotUsage, ResumeAction, SetupFailure, TurnFailure,
    TurnOutcome, TurnResult,
};
pub use isolated_sessions::{delete_isolated_sessions, sweep_isolated_sessions};
pub use models::selection::{
    catalog_default, catalog_entry, concrete_model, selected_model, ModelSelectionError,
};
pub use one_shots::{generate_name, one_shot, ONE_SHOTS};
pub use opencode::local_models::is_loopback_url;
pub use options::{HarnessOptions, PermissionMode, PlanActivation, REASONING_DEFAULT_ID};
pub use plan_gate::command_is_readonly;
pub use plan_gate::decide as plan_gate_decide;
pub use plan_gate::subcommand as plan_gate_subcommand;
pub use registry::{
    agent, all, builtin_agents, detect, detect_all, detect_launched, end_session, failure_cause,
    harness_options, known_origin, launched, resolve_model, shutdown, sign_in_revision,
    skips_saved_env, start, start_hosts, Depth, StarterAgent, BUILTIN_HARNESSES,
};
pub use shared::detect::ModelView;
pub use shared::{
    orx_retry_delay, prepare_env, CLAUDE_SKILL, CODEX_PROMPT, ORX_MAX_ATTEMPTS, ORX_RETRY_BUDGET,
    PLAYBOOK_REL, SKIPPED_QUESTION_MESSAGE,
};
pub use system::settings::HarnessId;

pub fn gate_asks_before_tools(session_id: &str) -> bool {
    let path = antigravity::approvals_path(session_id);
    path.try_exists().unwrap_or_else(|error| {
        eprintln!(
            "orx antigravity-gate: could not read {}: {error}",
            path.display()
        );
        false
    })
}

pub fn gate_save_stop_error(session_id: &str, saved: &serde_json::Value) {
    if let Err(failure) =
        std::fs::write(antigravity::stop_error_path(session_id), saved.to_string())
    {
        eprintln!("orx antigravity-gate: could not save agy's turn error: {failure}");
    }
}

pub fn auth_unknown_causes() -> impl Iterator<Item = &'static str> {
    cursor::CursorStatusError::ALL
        .into_iter()
        .map(cursor::CursorStatusError::excerpt)
}

pub async fn watcher_model(
    profile: Option<&str>,
) -> system::error::Result<Option<(String, String)>> {
    codex::codex_luna(profile).await
}

pub fn running_turn_attribution(thread: &str) -> Option<(&'static str, String, Option<String>)> {
    codex::running_turn_attribution(thread)
}
