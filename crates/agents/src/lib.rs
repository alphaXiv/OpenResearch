pub mod acp;
pub mod antigravity;
pub mod api;
pub mod claude;
pub mod codex;
pub mod commands;
pub mod cursor;
mod detect;
pub mod hooks;
mod kit;
pub mod lifecycle;
pub use opencode::local_models;
pub mod managed;
pub mod model_routes;
pub mod native_chats;
pub mod native_store;
pub mod opencode;
mod options;
mod plan_gate;
pub mod prices;
pub mod profiles;
mod roster;
pub mod title;
pub mod usage;

pub use claude::question_prompt;
pub use codex::codex_luna;
pub use cursor::CursorStatusError;
pub use detect::{detect_spawn_output_timed, spawn_retrying_busy, unique as unique_bins};
pub use detect::{HarnessAuthState, HarnessInfo, ModelInfo, ModelView};
pub use kit::selection::{
    catalog_default, catalog_entry, concrete_model, selected_model, ModelSelectionError,
};
pub use kit::{
    child_path, one_line, one_shot_exit_error, orx_bin_dir, orx_retry_delay, prepare_env,
    should_synthesize_plan, synthesize_resume, xdg_config_home, Adoption, CompactOutcome, OneShot,
    OneShotAuthError, OneShotQuality, OneShotReply, OneShotUsage, ResumeAction, SetupFailure,
    SignedOut, TurnFailure, TurnOutcome, TurnResult, Waited, CLAUDE_SKILL, CODEX_PROMPT,
    ORX_MAX_ATTEMPTS, ORX_MAX_RETRIES, ORX_RETRY_BUDGET, PLAYBOOK_REL, SKIPPED_QUESTION_MESSAGE,
    TURN_WATCHDOG,
};
pub use options::{HarnessOptions, PermissionMode, PlanActivation, REASONING_DEFAULT_ID};
pub use plan_gate::command_is_readonly;
pub use plan_gate::decide as plan_gate_decide;
pub use plan_gate::subcommand as plan_gate_subcommand;
pub use roster::{
    builtin, builtin_agents, catalog_harness_ids, delete_isolated_sessions, detect_harness,
    detect_harness_snapshot, detect_harnesses, detect_harnesses_each, detect_harnesses_snapshot,
    detect_one, effective_permission_id, end_session, failure_cause, generate_name, get, install,
    one_shot, permission_id_for_mode, permission_mode_for, registry, resets_plan, resolve,
    resolve_model, service_tier_for, shutdown, sign_in_revision, supports_command_plan,
    supports_steering, sweep_isolated_sessions, FailureCause, OneShots, StarterAgent,
    BUILTIN_HARNESSES, ONE_SHOTS,
};
pub use system::settings::HarnessId;
