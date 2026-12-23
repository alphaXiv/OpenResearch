pub mod catalog;
pub mod commands;
mod failure;
mod isolated_sessions;
pub mod managed;
pub mod models;
pub mod native_chats;
mod one_shots;
pub mod profiles;
mod registry;
pub mod setup;
pub mod subagents;
pub mod title;
pub mod usage;

pub mod contract {
    pub use agents_contract::{
        Commit, CompactInput, DeliveryState, Driver, EndReason, HeldReply, NativeUsage, OrxMcp,
        OrxTools, PendingSteer, PermissionDecision, PromptAnswers, Provisions, ReadonlyCommand,
        Reconcile, Record, Report, Resume, SessionHost, SessionNote, SessionRef, SkillsFingerprint,
        SteerFate, SteerSource, Steering, TokenCounts, TurnHost, TurnInput, TurnView, UsageEvent,
        UsageResets, UsageSample, Write,
    };
}
pub use agents_contract::transcript;
pub use agents_shared::native_store;

pub use agents_acp::{
    definition as acp_definition, presets as custom_agent_presets, start as start_native_state,
    SessionState as AcpSessionState,
};
pub use agents_antigravity::invocation_sample_id as gate_invocation_sample_id;
pub use agents_contract::options::{
    HarnessOptions, PermissionMode, PlanActivation, REASONING_DEFAULT_ID,
};
pub use agents_contract::playbook::{CLAUDE_SKILL, CODEX_PROMPT, PLAYBOOK_REL};
pub use agents_contract::{
    Adoption, CompactOutcome, FailureCause, HarnessAuthState, HarnessInfo, NativeOptions, OneShot,
    OneShotAuthError, OneShotQuality, OneShotUsage, ResumeAction, SetupFailure, TurnFailure,
    TurnOutcome, TurnResult,
};
pub use agents_contract::{Harness, NewerHarness, UnknownHarness};
pub use agents_opencode::local_models::is_loopback_url;
pub use agents_shared::detect::ModelView;
pub use agents_shared::models::selection::{
    catalog_default, catalog_entry, concrete_model, selected_model, ModelSelectionError,
};
pub use agents_shared::plan_gate::command_is_readonly;
pub use agents_shared::plan_gate::decide as plan_gate_decide;
pub use agents_shared::plan_gate::subcommand as plan_gate_subcommand;
pub use agents_shared::{
    orx_retry_delay, prepare_env, ORX_MAX_ATTEMPTS, ORX_RETRY_BUDGET, SKIPPED_QUESTION_MESSAGE,
};
pub use isolated_sessions::{delete_isolated_sessions, sweep_isolated_sessions};
pub use one_shots::{generate_name, one_shot, ONE_SHOTS};
pub use registry::{
    agent, all, builtin_agents, detect, detect_all, detect_launched, end_session, failure_cause,
    harness_options, known_origin, launched, origin_markers, require, require_requested,
    resolve_model, shutdown, sign_in_revision, skips_saved_env, spec, start, telemetry_harness,
    unknown_agent, AgentRef, Depth, StarterAgent,
};

pub fn gate_asks_before_tools(session_id: &str) -> bool {
    let path = agents_antigravity::approvals_path(session_id);
    path.try_exists().unwrap_or_else(|error| {
        eprintln!(
            "orx antigravity-gate: could not read {}: {error}",
            path.display()
        );
        false
    })
}

pub fn gate_save_stop_error(session_id: &str, saved: &serde_json::Value) {
    if let Err(failure) = std::fs::write(
        agents_antigravity::stop_error_path(session_id),
        saved.to_string(),
    ) {
        eprintln!("orx antigravity-gate: could not save agy's turn error: {failure}");
    }
}

pub fn proposes_plan(part: &transcript::WirePart) -> bool {
    agents_cursor::proposed_plan(part)
        .or_else(|| agents_antigravity::proposed_plan(part))
        .is_some()
}

pub fn auth_unknown_causes() -> impl Iterator<Item = &'static str> {
    agents_cursor::CursorStatusError::ALL
        .into_iter()
        .map(agents_cursor::CursorStatusError::excerpt)
}

pub async fn watcher_model(
    profile: Option<&str>,
) -> system::error::Result<Option<(String, String)>> {
    agents_codex::codex_luna(profile).await
}

pub fn running_turn_attribution(
    thread: &str,
) -> Option<(agents_contract::Harness, String, Option<String>)> {
    agents_codex::running_turn_attribution(thread)
}
