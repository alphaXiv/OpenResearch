mod acp;
mod artifacts;
mod chat_runs;
mod chats;
mod collections;
mod costs;
mod data_dir;
mod env;
mod flags;
mod hosts;
mod import;
mod leases;
mod notices;
mod open;
mod projects;
mod report;
mod rows;
mod runs;
pub(crate) mod schema;
pub(crate) mod search;
mod swarm;
mod telemetry;
mod turns;
mod ui_state;
mod usage_limits;
mod watch;
use artifacts::{runs_past_newest, CANCEL_LOCK, REMOTE_RUNS};
pub(crate) use artifacts::{RUN_ARTIFACTS_POLL, RUN_ARTIFACTS_WAIT};
pub use chat_runs::{ReadyChatSubscription, RunDismissal, ToldEvent};
pub use chats::StoredChatSession;
use collections::queue_remote_cleanups;
pub(crate) use collections::CollectionKind;
pub(crate) use costs::{BilledRun, Per, Quote};
pub(crate) use data_dir::{
    acquire_data_dir_move_lock, acquire_data_dir_read_lock, claim_owner, is_owner,
    lifecycle_lock_path_in, open_lifecycle_lock, open_lifecycle_lock_at, open_lifecycle_lock_in,
};
pub use data_dir::{
    data_dir, data_dir_source, default_data_dir, human_bytes, log_path, DataDirSource,
};
use data_dir::{data_dir_move_lock_path, require_owner};
pub(crate) use env::ProjectEnvVar;
pub(crate) use flags::{
    flag_ask_dedupe, Chosen, FlagChoice, FlagEvent, FlagNotice, NewFlag, Raise,
    FLAG_DELIVERY_UNCONFIRMED, WATCH_FLAG,
};
pub use hosts::SshHostTest;
pub(crate) use import::remove_with_sidecars;
pub(crate) use leases::CHAT_TURN_LEASE_TTL;
pub use notices::{last_error, RunNotice, ATTENTION, NOTIFY, RECOVERED, TERMINAL};
pub(crate) use notices::{INCOMPLETE_SIGNAL_NOTICE, SIGNAL_AVAILABILITY_PREFIX};
pub use open::Store;
pub(crate) use open::{is_db_locked, LEGACY_STORE_FILE, STORE_FILE};
pub use projects::{ChatProjectMove, ComputeDefault, OverleafLink, ProjectSettings, SlurmDefaults};
pub(crate) use report::{ChatReport, ReportOutcome, ReportTaken};
pub use runs::{
    is_terminal_status, public_backend, Contact, EngineRunState, LaunchSpec, NotifyCursor,
    RunStatus, StopBy, StopContext, StoredRun, SubmissionFence, SubmitterIdentity, SubmittingRun,
};
pub(crate) use runs::{AfterQuit, PendingWork};
pub use swarm::{
    StoredSwarm, StoredSwarmMember, StoredSwarmPost, SwarmAgentConfig, SwarmConfig, SwarmPostMeta,
    SwarmProvider,
};
pub(crate) use telemetry::{Cost, InvocationIdentity, SampleCost, TokenUsage};
pub(crate) use turns::QUIT_ERROR_KIND;
pub use turns::{
    ChatTurnAdmission, StoredChatMessage, StoredChatTurn, StoredQueuedChatMessage,
    StoredTurnCheckpoint, TurnCheckpointWrite,
};
pub use ui_state::{RunBannerLevel, StoredAgentSelection, StoredUiState};
pub(crate) use usage_limits::UsageLimit;
pub(crate) use watch::{LookResult, WatchCount, WatchLook, WatchLookRun};

use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};
use serde::{Deserialize, Serialize};

use crate::error::{anyhow, Context, Result};

#[derive(QueryableByName)]
struct ChatIdRow {
    #[diesel(sql_type = Text)]
    id: String,
}

fn bumped_updated_at() -> diesel::expression::SqlLiteral<BigInt> {
    diesel::dsl::sql(&format!("MAX(updated_at + 1, {})", now_ms()))
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
