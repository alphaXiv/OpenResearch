#![forbid(clippy::disallowed_methods, clippy::disallowed_macros)]

mod artifacts;
mod hosts;
mod idle;
mod model;
mod open;
mod owner;
mod owners;
mod projects;
pub mod rows;
pub use artifacts::log_path;
pub use hosts::{SshHostTest, SOURCE_IDLE_MINUTES};
pub use idle::close_idle;
pub use model::{scratch_root, LocalExperiment, LocalProject, UNNAMED_SCRATCH};
pub use open::{
    connect, establish, is_db_locked, is_transient, migrate, read_only_uri, BranchScope,
    ReadVersion, Store, Transaction, BUSY_TIMEOUT, IMPORTING_STORE_FILE, LEGACY_STORE_FILE,
    STORE_FILE,
};
pub use owner::{claim_owner, is_owner};
pub use owners::{
    ChatProjectMove, ChatTables, Delegation, Owners, RunTables, StoredChatSession, TurnTables,
    WorkingChat,
};
pub use projects::{ComputeDefault, ComputeTargetId, SlurmDefaults};
