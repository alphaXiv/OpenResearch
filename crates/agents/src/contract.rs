use std::borrow::Cow;
use std::collections::HashSet;
use std::ffi::OsString;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::options::{HarnessOptions, PermissionMode};
use crate::transcript::{
    ContextUsage, OrxDisplay, PromptAnswer, SteerMessage, WirePart, WirePrompt,
};
use keep::KeptHandle;
use system::error::{Error, Result};

mod info;
pub mod native_chats;
mod one_shot;
mod outcome;
pub mod usage;

pub use info::{
    free, hosted, FoundProvider, HarnessAuthState, HarnessInfo, ModelInfo, ProfileIdentity,
    HOSTED_PROVIDER_PREFIX,
};
pub use one_shot::{OneShot, OneShotAuthError, OneShotQuality, OneShotReply, OneShotUsage};
pub use outcome::{
    Adoption, CompactOutcome, ResumeAction, SetupFailure, TurnFailure, TurnOutcome, TurnResult,
};

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "behavior", rename_all = "lowercase")]
pub enum PermissionDecision {
    Allow {
        #[serde(rename = "updatedInput", skip_serializing_if = "Option::is_none")]
        updated_input: Option<Value>,
    },
    Deny {
        message: String,
    },
}

impl PermissionDecision {
    pub fn deny(message: impl Into<String>) -> Self {
        Self::Deny {
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryState {
    NotSent,
    Rejected,
    Accepted,
    Unknown,
}

impl DeliveryState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotSent => "not_sent",
            Self::Rejected => "rejected",
            Self::Accepted => "accepted",
            Self::Unknown => "unknown",
        }
    }

    pub fn recovery_action(self) -> &'static str {
        match self {
            Self::NotSent | Self::Rejected => "retry",
            Self::Accepted | Self::Unknown => "continue",
        }
    }
}

pub struct AgentSpec {
    pub id: Cow<'static, str>,
    pub name: Cow<'static, str>,
    pub caps: AgentCaps,
    pub options: fn() -> HarnessOptions,
    pub session_skills_dir: &'static str,
    pub skill_shim: Option<&'static str>,
    pub login: Option<CliCommand>,
    pub update: Option<CliCommand>,
    pub plan_provider: Option<&'static str>,
    pub profile_prefix: Option<&'static str>,
    pub model_maker: Option<&'static str>,
    pub aliases: &'static [&'static str],
    pub sign_in_hosts: &'static [&'static str],
    pub wait_limit_secs: Option<u64>,
    pub failure_kind_prefix: Option<&'static str>,
    pub failure_kinds: &'static [(&'static str, FailureCause)],
}

impl AgentSpec {
    pub fn owns_profile(&self, id: &str) -> bool {
        let Some((prefix, suffix)) = id.split_once('-') else {
            return false;
        };
        self.profile_prefix == Some(prefix)
            && suffix.len() == 10
            && suffix
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
    }
}

pub type CliCommand = (&'static str, &'static [&'static str]);

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FailureCause {
    SignIn,
    UsageLimit,
    Credits,
    ModelUnavailable,
    ContextFull,
    Overloaded,
    Network,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct AgentCaps {
    pub steering: bool,
    pub resume: bool,
    pub compaction: bool,
    pub one_shot_without_tools: bool,
    pub one_shot_honours_model: bool,
    pub forks_at_message: bool,
    pub requires_model: bool,
    pub fresh_branches: bool,
    pub service_tiers: bool,
    pub plan_reset: bool,
    pub native_permissions: bool,
    pub spells_variants: bool,
    pub context_suffix: bool,
    pub model_in_thread: bool,
    pub watcher_catalog: bool,
    pub skill_name_from_dir: bool,
    pub skills_ignore_config_dir: bool,
    pub flagship: Option<Family>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Family {
    Opus,
    Sol,
    Other,
}

impl AgentCaps {
    pub fn service_tier<'a>(&self, id: &'a str) -> Option<&'a str> {
        (self.service_tiers && matches!(id, "default" | "priority")).then_some(id)
    }
}

#[derive(Debug, Clone)]
pub struct Resume {
    pub keep_id: String,
    pub offset: u64,
    pub state: Value,
}

#[derive(Debug, Clone)]
pub struct OrxMcp {
    pub command: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub tool_timeout_secs: u64,
}

#[derive(Debug, Clone, Default)]
pub struct OrxTools {
    pub mcp: Option<OrxMcp>,
    pub alphaxiv_write_tools: Vec<&'static str>,
    pub alphaxiv_read_tools: Vec<&'static str>,
}

pub type ReadonlyCommand = fn(tokens: &[&str], stage: &str) -> bool;

pub struct TurnInput {
    pub session_id: String,
    pub project_id: String,
    pub turn_id: String,
    pub profile: Option<String>,
    pub text: String,
    pub native_session_id: Option<String>,
    pub native_fork_at: Option<String>,
    pub continuation: bool,
    pub reset_native_model: bool,
    pub model: Option<String>,
    pub service_tier: Option<String>,
    pub permission_mode: Option<PermissionMode>,
    pub plan_mode: bool,
    pub plan_reset_pending: bool,
    pub reasoning_level: Option<String>,
    pub resume: Option<Resume>,
    pub swarm_answer: Option<String>,
    pub tools: OrxTools,
    pub steering: Option<Steering>,
    pub events: Arc<dyn SessionEvents>,
}

pub struct CompactInput {
    pub session_id: String,
    pub project_id: String,
    pub profile: Option<String>,
    pub native_session_id: Option<String>,
    pub model: Option<String>,
    pub reasoning_level: Option<String>,
    pub permission_mode: Option<PermissionMode>,
    pub plan_mode: bool,
    pub service_tier: Option<String>,
    pub tools: OrxTools,
}

pub struct SessionRef {
    pub session_id: String,
    pub native_session_id: Option<String>,
    pub events: Arc<dyn SessionEvents>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndReason {
    Ended,
    Moved,
    Deleted,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TokenCounts {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
}

impl TokenCounts {
    pub fn total(&self) -> Option<u64> {
        self.input_tokens?.checked_add(self.output_tokens?)
    }
}

#[derive(Debug, Clone)]
pub enum UsageEvent {
    Tokens {
        scope: String,
        turn: String,
        model: Option<String>,
        total: TokenCounts,
        last: TokenCounts,
    },
    TurnEnded {
        scope: String,
        turn: String,
        outcome: &'static str,
    },
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct UsageSample {
    pub id: String,
    pub model: Option<String>,
    pub provider: Option<String>,
    pub tokens: TokenCounts,
    pub cost_usd: Option<f64>,
}

#[derive(Debug, Clone)]
pub enum NativeUsage {
    Prompts(Vec<(Option<String>, system::usage::TokenUsage, bool)>),
    SessionCost {
        native_session: String,
        cost: system::usage::Cost,
        restored: bool,
    },
}

#[derive(Debug, Clone, Copy)]
pub struct DetectInput {
    pub snapshot: bool,
    pub offer_free_models: fn() -> bool,
}

#[derive(Debug, Clone, Default)]
pub struct NativeOptions {
    pub model: Option<String>,
    pub models: Vec<ModelInfo>,
}

pub enum NativeConfiguration<'a> {
    Replace(&'a Value),
    Update(&'a Value),
    Set { path: &'a str, value: &'a Value },
}

pub struct PromptAnswers {
    session_id: String,
    answered: tokio::sync::broadcast::Receiver<String>,
}

impl PromptAnswers {
    pub fn new(session_id: &str, answered: tokio::sync::broadcast::Receiver<String>) -> Self {
        Self {
            session_id: session_id.to_string(),
            answered,
        }
    }

    pub async fn next(&mut self) {
        use tokio::sync::broadcast::error::RecvError;
        loop {
            match self.answered.recv().await {
                Ok(session) if session != self.session_id => continue,
                Ok(_) | Err(RecvError::Lagged(_)) => return,
                Err(RecvError::Closed) => std::future::pending().await,
            }
        }
    }
}

pub type Reconcile = Box<dyn FnOnce(&mut Vec<WirePart>) + Send>;

#[derive(Default)]
pub struct InterruptOutcome {
    pub read: Vec<String>,
    pub retained: Vec<String>,
    pub unknown: Vec<String>,
    pub unknown_reason: Option<String>,
    pub reconcile: Option<Reconcile>,
}

pub trait SteerSource: Send {
    fn poll_steer(&mut self, cx: &mut Context<'_>) -> Poll<Option<SteerMessage>>;
}

pub struct Steering(Box<dyn SteerSource>);

impl Steering {
    pub fn new(source: impl SteerSource + 'static) -> Self {
        Self(Box::new(source))
    }

    pub async fn recv(&mut self) -> Option<SteerMessage> {
        std::future::poll_fn(|cx| self.0.poll_steer(cx)).await
    }
}

pub async fn next_steer(steering: &mut Option<Steering>) -> SteerMessage {
    match steering {
        Some(steering) => match steering.recv().await {
            Some(message) => message,
            None => std::future::pending().await,
        },
        None => std::future::pending().await,
    }
}

pub type FlushDue = Pin<Box<dyn Future<Output = ()> + Send>>;

pub trait HeldReply: Send + Sync {
    fn claim(&self) -> bool;
}

#[derive(Debug, Clone)]
pub struct BackgroundTasks {
    pub session_id: String,
    pub tasks: Vec<(String, String)>,
    pub since: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UsageResets {
    pub account: Option<i64>,
    pub model: Option<i64>,
}

pub enum Report<'a> {
    Usage(UsageEvent),
    Sample(UsageSample),
    Samples {
        prefix: &'a str,
        scope: &'a str,
        samples: Vec<UsageSample>,
    },
    Native(NativeUsage),
    Context(ContextUsage),
    CompactAt(Option<u64>),
    PlanLimitsChanged,
    NativeSession(Option<&'a str>),
    NativeMessage(&'a str),
    FinalTextTail,
    Delivery(DeliveryState),
    Failed {
        kind: &'a str,
        message: String,
    },
    SetupFailed {
        kind: &'static str,
        error: &'a Error,
    },
    FailureCleared,
    UsageResets(UsageResets),
    NativeRetry {
        reason: &'a str,
        attempt: i64,
        next_retry_at: Option<i64>,
    },
    RetryCleared,
    NativeRetryExhausted,
    RetryPaused(Duration),
}

pub struct TurnView<'a> {
    pub message_id: &'a str,
    pub started_at: i64,
    pub delivery: DeliveryState,
    pub usage_attempt: i64,
    pub context_usage: Option<&'a ContextUsage>,
    pub usage_resets: &'a UsageResets,
    pub retry_remaining: Option<Duration>,
    pub commit_due: Option<std::time::Instant>,
}

pub enum Write<'a> {
    Part(WirePart),
    Text { part_id: &'a str, delta: &'a str },
    Error(String),
}

pub enum Commit<'a> {
    Message,
    Checkpoint {
        keeper: &'a KeptHandle,
        offset: u64,
        state: &'a Value,
    },
    CheckpointIfDue {
        keeper: &'a KeptHandle,
        offset: u64,
        state: &'a Value,
    },
}

pub enum Record<'a> {
    Delivery(DeliveryState),
    NativeSession(Option<&'a str>),
    UsageAttempt(&'a str),
    PlanResetApplied,
    StalePrompts,
}

pub enum SteerFate<'a> {
    Delivered(&'a SteerMessage),
    DeliveredAt(&'a SteerMessage, usize),
    Released(&'a str),
    ReleasedAll,
    ReleasedExcept(&'a HashSet<String>),
    Forgotten(&'a str),
    Held { steer_id: &'a str, reason: &'a str },
}

pub enum PendingSteer<'a> {
    Id(&'a str),
    Unread(&'a dyn Fn(&SteerMessage) -> bool),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptQuery {
    PermissionPending,
    Prompted,
    TakePrompted,
}

pub trait TurnHost: Send {
    fn view(&self) -> TurnView<'_>;
    fn parts(&mut self) -> &mut Vec<WirePart>;
    fn write(&mut self, write: Write<'_>);
    fn commit(&mut self, commit: Commit<'_>) -> Result<()>;
    fn report(&mut self, report: Report<'_>);
    fn record(&mut self, record: Record<'_>) -> Result<()>;
    fn replay(&self, agent: &str) -> Result<Option<String>>;
    fn back_off(&mut self, reason: &str, explicit: Option<Duration>) -> Option<Duration>;
    fn steer(&mut self, fate: SteerFate<'_>) -> bool;
    fn pending_steer(&self, which: PendingSteer<'_>) -> Option<SteerMessage>;
    fn hold_steers(&mut self, steers: Vec<SteerMessage>) -> Result<Vec<SteerMessage>>;
    fn prompts(&mut self, query: PromptQuery) -> bool;
    fn answers(&self) -> PromptAnswers;
}

pub async fn commit_due(due: Option<std::time::Instant>) {
    match due {
        Some(due) => tokio::time::sleep_until(due.into()).await,
        None => std::future::pending().await,
    }
}

pub trait TurnSink: TurnHost {
    fn message_id(&self) -> &str;
    fn started_at(&self) -> i64;
    fn upsert(&mut self, part: WirePart);
    fn append(&mut self, part_id: &str, delta: &str);
    fn push_error(&mut self, message: String);
    fn save(&mut self) -> Result<()>;

    fn checkpoint(&mut self, keeper: &KeptHandle, offset: u64, state: &Value) -> Result<()>;
    fn maybe_checkpoint(&mut self, keeper: &KeptHandle, offset: u64, state: &Value);
    fn flush_due(&self) -> FlushDue;

    fn current_context_usage(&self) -> Option<ContextUsage>;
    fn forget_native_session(&mut self) -> Result<()>;
    fn persist_native_session(&mut self, id: &str) -> Result<()>;
    fn usage_attempt(&self) -> i64;
    fn begin_usage_attempt(&mut self, prefix: &str) -> Result<()>;
    fn usage_resets(&mut self) -> &mut UsageResets;
    fn plan_reset_applied(&mut self) -> Result<()>;

    fn delivery(&self) -> DeliveryState;
    fn mark_delivery(&mut self, delivery: DeliveryState);
    fn persist_delivery(&mut self, delivery: DeliveryState) -> Result<()>;
    fn fail(&mut self, kind: &str, message: String);
    fn fail_setup(&mut self, kind: &'static str, error: &Error);
    fn clear_failure(&mut self);
    fn recovery_context(&self, agent: &str) -> Result<Option<String>>;

    fn retry(&mut self) -> &mut dyn Retry;
    fn steers(&mut self) -> &mut dyn Steers;
}

pub trait Retry {
    fn schedule(&mut self, explicit: Option<Duration>) -> Option<(u32, Duration)>;
    fn remaining(&self) -> Option<Duration>;
    fn pause_budget(&mut self, paused: Duration);
    fn show(
        &mut self,
        owner: &str,
        reason: &str,
        attempt: i64,
        max_attempts: Option<i64>,
        next_retry_at: Option<i64>,
    );
    fn clear(&mut self);
    fn native_exhausted(&mut self);
}

pub trait Steers {
    fn take(&mut self) -> Option<Steering>;
    fn pending(&self, steer_id: &str) -> bool;
    fn first_pending(&self, sent: &dyn Fn(&SteerMessage) -> bool) -> Option<SteerMessage>;
    fn record(&mut self, steer: &SteerMessage);
    fn record_at(&mut self, steer: &SteerMessage, index: usize);
    fn hold(&mut self, steers: Vec<SteerMessage>) -> Result<Vec<SteerMessage>>;
    fn release(&mut self, steer_id: &str);
    fn release_all(&mut self);
    fn release_except(&mut self, keep: &HashSet<String>);
    fn forget(&mut self, steer_id: &str);
    fn block_stop(&mut self, steer_id: &str, reason: &str) -> bool;
}

pub enum SessionNote<'a> {
    Closed,
    BackgroundChanged,
    Continuation,
    AuthChanged {
        profile: Option<&'a str>,
        state: HarnessAuthState,
    },
    Title {
        title: &'a str,
        busy: bool,
    },
    SessionChanged {
        busy: bool,
    },
    Rerouted {
        key: &'a str,
        model: &'a str,
    },
}

#[async_trait]
pub trait SessionEvents: Send + Sync {
    fn notify(&self, note: SessionNote<'_>);
    fn prepare_command(&self, command: &mut tokio::process::Command) -> Result<()>;
    async fn playbook(&self, skills_dir: Option<&'static str>) -> Result<(PathBuf, String)>;
    async fn playbook_file(&self, skills_dir: Option<&'static str>) -> Result<(PathBuf, PathBuf)>;
    fn up_port(&self) -> Option<u16>;
    fn agent_token(&self) -> String;
    fn delegated(&self) -> bool;
    fn idle_usage(&self, events: &[UsageEvent]) -> Result<()>;
    async fn is_busy(&self) -> bool;
    fn resolve_zombie_prompt(&self, prompt_id: &str);
    async fn steer(&self, text: String, shown: Option<OrxDisplay>) -> Result<()>;
    fn steer_pending(&self, steer_id: &str) -> bool;
    fn release_steer(&self, steer_id: &str);
    fn mint_gate(&self, plan: bool, bypass: bool) -> String;
    fn restore_gate(&self, token: &str, plan: bool, bypass: bool);
    fn settle_permission(&self, prompt_id: &str, decision: PermissionDecision) -> Result<()>;
    fn permission_mode(&self) -> Result<Option<PermissionMode>>;
    async fn permission_mode_changed(
        &self,
        previous: PermissionMode,
        mode: PermissionMode,
    ) -> Result<()>;
    fn permission_id(&self) -> Result<Option<String>>;
    fn resolve_stale_prompts(&self) -> Result<()>;
    async fn set_plan_mode(&self, plan_mode: bool) -> Result<()>;
    fn workdir(&self) -> Result<PathBuf>;
    fn saved_parts(&self) -> Result<Vec<WirePart>>;
    fn models(&self) -> &dyn SessionModels;
    fn native(&self) -> &dyn NativeState;
}

#[async_trait]
pub trait SessionModels: Send + Sync {
    fn invocation_context(&self, model: &str) -> Result<String>;
    async fn resolved(&self, profile: Option<&str>, model: &str) -> Option<String>;
    fn rerouted(&self, key: &str) -> Option<String>;
    fn used_since(&self, since: i64) -> Result<Vec<String>>;
    fn review(&self) -> Result<Option<String>>;
}

#[async_trait]
pub trait NativeState: Send + Sync {
    fn configuration(&self) -> Result<Option<Value>>;
    fn configure(&self, change: NativeConfiguration<'_>) -> Result<()>;
    fn handed_off(&self) -> Result<bool>;
    async fn reserve(&self) -> Result<Box<dyn Send>>;
}

pub(crate) trait HostEvents: Send + Sync {
    fn auth_changed(&self, harness: &str, state: HarnessAuthState);
    fn catalog_changed(&self);
    fn catalog_filling(&self) -> bool;
}

#[async_trait]
pub trait Driver: Send + Sync {
    fn spec(&self) -> &AgentSpec;
    async fn run_turn(&self, input: TurnInput, sink: &mut dyn TurnSink) -> TurnResult;
    async fn answer(
        &self,
        session: &SessionRef,
        prompt: &WirePrompt,
        answer: &PromptAnswer,
    ) -> Result<ResumeAction>;
    async fn interrupt(
        &self,
        session_id: &str,
        native_session_id: Option<&str>,
        steers: &[String],
    ) -> InterruptOutcome;
    async fn adopt(&self, adoption: Adoption, events: Arc<dyn SessionEvents>) -> Result<()>;
    async fn compact(
        &self,
        input: CompactInput,
        events: Arc<dyn SessionEvents>,
    ) -> Result<CompactOutcome>;
    async fn one_shot(&self, request: OneShot<'_>, tools: bool) -> Result<OneShotReply>;
    async fn end_session(&self, session_id: &str, why: EndReason);
    async fn shutdown(&self);
    fn skills(&self) -> SkillPaths;

    fn check_mode(&self, _mode: PermissionMode) -> Result<()> {
        Ok(())
    }

    async fn stop_idle(&self, _session_id: &str) -> Result<()> {
        Ok(())
    }

    async fn compact_ready(
        &self,
        _session_id: &str,
        _model: Option<&str>,
        _native_session_id: Option<&str>,
    ) -> Result<()> {
        Ok(())
    }

    fn background(&self) -> Option<&dyn Background> {
        None
    }

    fn native_config(&self) -> Option<&dyn NativeConfig> {
        None
    }
}

#[async_trait]
pub trait Background: Send + Sync {
    async fn held_reply(&self, session_id: &str) -> Option<Arc<dyn HeldReply>>;
    async fn tasks(&self) -> Vec<BackgroundTasks>;
    async fn stop(&self, session_id: &str, task_id: &str) -> Result<bool>;
    async fn interrupt(&self, session_id: &str) -> bool;
}

#[async_trait]
pub trait NativeConfig: Send + Sync {
    fn options(&self, configuration: &Value) -> NativeOptions;
    fn missing_prompt(&self) -> Result<()>;
    async fn configure(
        &self,
        session: &SessionRef,
        tools: OrxTools,
        option_id: &str,
        value: &str,
    ) -> Result<()>;
}

pub struct SkillPaths {
    pub config_home: Option<PathBuf>,
    pub roots: Vec<PathBuf>,
    pub target: Option<PathBuf>,
    pub extra_targets: Vec<(PathBuf, &'static str)>,
    pub plugins: fn() -> Vec<(String, PathBuf)>,
}

impl SkillPaths {
    pub(crate) fn new(config_home: Option<PathBuf>, roots: Vec<PathBuf>) -> Self {
        let target = roots.first().map(|root| root.join("orx").join("SKILL.md"));
        Self {
            config_home,
            roots,
            target,
            extra_targets: Vec::new(),
            plugins: Vec::new,
        }
    }
}

#[async_trait]
pub(crate) trait Account: Send + Sync {
    async fn detect(&self, input: &DetectInput) -> Option<HarnessInfo>;

    fn candidates(&self) -> Vec<PathBuf> {
        Vec::new()
    }

    async fn read_plan(&self, _account: &usage::Reader, _home: Option<PathBuf>) -> usage::Read {
        usage::Read::Unsupported
    }

    fn sign_in_sources(&self, _profile: Option<&str>) -> Result<(Vec<PathBuf>, Vec<String>)> {
        Ok(Default::default())
    }

    fn prepare_profile_home(&self, _root: &Path) -> Result<()> {
        Ok(())
    }

    fn native_chats(&self) -> Option<&'static dyn native_chats::NativeChats> {
        None
    }

    fn profile_login_env(&self, _profile: &str) -> Result<Vec<(&'static str, OsString)>> {
        Ok(Vec::new())
    }

    fn profile_snapshot(&self, info: &mut HarnessInfo, _profile: &str, pending: bool) {
        info.await_catalog(pending);
    }

    async fn detect_profile(
        &self,
        base: &HarnessInfo,
        _home: &Path,
        identity: ProfileIdentity,
    ) -> HarnessInfo {
        base.profile_base(identity)
    }
}

pub(crate) trait Harness: Driver + Account {}

impl<T: Driver + Account> Harness for T {}
