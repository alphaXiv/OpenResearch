#![forbid(clippy::disallowed_methods, clippy::disallowed_macros)]

use std::borrow::Cow;
use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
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

mod harness;
mod info;
pub mod native_chats;
mod one_shot;
pub mod options;
mod outcome;
pub mod playbook;
pub mod transcript;
pub mod usage;

pub use harness::{Harness, NewerHarness, UnknownHarness};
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

#[derive(Debug, Clone, Copy)]
pub struct UnsupportedSkills {
    pub names: &'static [&'static str],
    pub turn_off_config: fn(names: &[&str]) -> Value,
}

pub struct AgentSpec {
    pub id: Harness,
    pub name: Cow<'static, str>,
    pub caps: AgentCaps,
    pub options: fn() -> HarnessOptions,
    pub session_skills_dir: &'static str,
    pub unsupported_skills: Option<UnsupportedSkills>,
    pub skill_shim: Option<&'static str>,
    pub login: Option<CliCommand>,
    pub update: Option<CliCommand>,
    pub plan_provider: Option<&'static str>,
    pub profile_prefix: Option<&'static str>,
    pub model_maker: Option<&'static str>,
    pub aliases: &'static [&'static str],
    pub sign_in_hosts: &'static [&'static str],
    pub wait_limit_secs: Option<u64>,
    pub origin_env: Option<&'static str>,
    pub placeholder_model: Option<&'static str>,
    pub routing_model: Option<&'static str>,
    pub first_party: Option<FirstParty>,
    pub own_watcher: Option<OwnWatcher>,
    pub sign_in_env: &'static [&'static str],
    pub failure_kind_prefix: Option<&'static str>,
    pub failure_kinds: &'static [(&'static str, FailureCause)],
}

impl AgentSpec {
    pub const fn base(
        id: Harness,
        name: &'static str,
        options: fn() -> HarnessOptions,
        session_skills_dir: &'static str,
        unsupported_skills: Option<UnsupportedSkills>,
    ) -> Self {
        Self {
            id,
            name: Cow::Borrowed(name),
            caps: AgentCaps::NONE,
            options,
            session_skills_dir,
            unsupported_skills,
            skill_shim: None,
            login: None,
            update: None,
            plan_provider: None,
            profile_prefix: None,
            model_maker: None,
            aliases: &[],
            sign_in_hosts: &[],
            wait_limit_secs: None,
            origin_env: None,
            placeholder_model: None,
            routing_model: None,
            first_party: None,
            own_watcher: None,
            sign_in_env: &[],
            failure_kind_prefix: None,
            failure_kinds: &[],
        }
    }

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

#[derive(Debug, Clone, Copy)]
pub struct FirstParty {
    pub prefix: &'static str,
    pub cheap: &'static str,
}

#[derive(Debug, Clone, Copy)]
pub enum OwnWatcher {
    Fixed {
        label: &'static str,
    },
    Catalog {
        agent: &'static str,
        family: &'static str,
    },
}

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
    pub skill_name_from_dir: bool,
    pub skills_ignore_config_dir: bool,
    pub reports_own_cost: bool,
    pub flagship: Option<Family>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Family {
    Opus,
    Sol,
    Other,
}

impl AgentCaps {
    pub const NONE: Self = Self {
        steering: false,
        resume: false,
        compaction: false,
        one_shot_without_tools: false,
        one_shot_honours_model: false,
        forks_at_message: false,
        requires_model: false,
        fresh_branches: false,
        service_tiers: false,
        plan_reset: false,
        native_permissions: false,
        spells_variants: false,
        context_suffix: false,
        model_in_thread: false,
        skill_name_from_dir: false,
        skills_ignore_config_dir: false,
        reports_own_cost: false,
        flagship: None,
    };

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
    pub skills_turned_off: Option<Value>,
}

pub type ReadonlyCommand = fn(tokens: &[&str], stage: &str) -> bool;

pub type SkillsFingerprint = fn(harness: &Harness) -> Option<u64>;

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
    pub readonly_orx: ReadonlyCommand,
    pub skills_fingerprint: SkillsFingerprint,
    pub events: Arc<dyn SessionHost>,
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
    pub skills_fingerprint: SkillsFingerprint,
}

pub struct SessionRef {
    pub session_id: String,
    pub native_session_id: Option<String>,
    pub skills_fingerprint: SkillsFingerprint,
    pub events: Arc<dyn SessionHost>,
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
    NativeSessionSeen(&'a str),
    NativeSessionDropped,
    NativeMessage(&'a str),
    FinalTextTail,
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
    ModelSwitched(&'a str),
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
}

pub enum PendingSteer<'a> {
    Id(&'a str),
    Unread(&'a dyn Fn(&SteerMessage) -> bool),
}

pub trait TurnHost: Send {
    fn view(&self) -> TurnView<'_>;
    fn parts(&mut self) -> &mut Vec<WirePart>;
    fn upsert(&mut self, part: WirePart);
    fn write(&mut self, write: Write<'_>);
    fn commit(&mut self, commit: Commit<'_>) -> Result<()>;
    fn report(&mut self, report: Report<'_>);
    fn record(&mut self, record: Record<'_>) -> Result<()>;
    fn replay(&self, agent: &str) -> Result<Option<String>>;
    fn back_off(&mut self, reason: &str, explicit: Option<Duration>) -> Option<Duration>;
    fn steer(&mut self, fate: SteerFate<'_>);
    fn block_steer(&mut self, steer_id: &str, reason: &str) -> bool;
    fn pending_steer(&self, which: PendingSteer<'_>) -> Option<SteerMessage>;
    fn hold_steers(&mut self, steers: Vec<SteerMessage>) -> Result<Vec<SteerMessage>>;
    fn permission_pending(&self) -> bool;
    fn prompted(&self) -> bool;
    fn answers(&self) -> PromptAnswers;
}

pub async fn commit_due(due: Option<std::time::Instant>) {
    match due {
        Some(due) => tokio::time::sleep_until(due.into()).await,
        None => std::future::pending().await,
    }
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
    PromptGone(&'a str),
    SteerReleased(&'a str),
    GateRestored {
        token: &'a str,
        plan: bool,
        bypass: bool,
    },
}

pub struct Provisions {
    pub up_port: Option<u16>,
    pub agent_token: String,
}

#[async_trait]
pub trait SessionHost: Send + Sync {
    fn notify(&self, note: SessionNote<'_>);
    async fn prepare_command(&self, command: &mut tokio::process::Command) -> Result<()>;
    async fn playbook(&self, skills_dir: Option<&'static str>) -> Result<(PathBuf, PathBuf)>;
    fn provisions(&self) -> Provisions;
    fn delegated(&self) -> bool;
    fn idle_usage(&self, events: &[UsageEvent]) -> Result<()>;
    async fn is_busy(&self) -> bool;
    async fn steer(&self, text: String, shown: Option<OrxDisplay>) -> Result<()>;
    fn steer_pending(&self, steer_id: &str) -> bool;
    fn mint_gate(&self, plan: bool, bypass: bool) -> String;
    fn settle_permission(&self, prompt_id: &str, decision: PermissionDecision) -> Result<()>;
    fn permission_mode(&self) -> Result<Option<PermissionMode>>;
    async fn permission_mode_changed(
        &self,
        previous: PermissionMode,
        mode: PermissionMode,
    ) -> Result<()>;
    fn resolve_stale_prompts(&self) -> Result<()>;
    async fn set_plan_mode(&self, plan_mode: bool) -> Result<()>;
    fn workdir(&self) -> Result<PathBuf>;
    fn saved_parts(&self) -> Result<Vec<WirePart>>;
    fn invocation_context(&self, model: &str) -> Result<String>;
    async fn resolved_model(&self, profile: Option<&str>, model: &str) -> Option<String>;
    fn rerouted(&self, key: &str) -> Option<String>;
    fn models_used_since(&self, since: i64) -> Result<Vec<String>>;
    fn review_model(&self) -> Result<Option<String>>;
    fn native_state(&self) -> Result<Option<Value>>;
    fn set_native_state(&self, path: &str, value: &Value) -> Result<bool>;
    fn handed_off(&self) -> Result<bool>;
    async fn reserve(&self) -> Result<Box<dyn Send>>;
}

pub type NativeSessionIds = Arc<dyn Fn(&Harness) -> Result<Vec<String>> + Send + Sync>;

pub struct HostStart {
    pub model_override: Option<String>,
    pub events: Arc<dyn HostEvents>,
    pub native_session_ids: NativeSessionIds,
}

pub trait HostEvents: Send + Sync {
    fn auth_changed(&self, harness: &Harness, state: HarnessAuthState);
    fn catalog_changed(&self);
    fn catalog_filling(&self) -> bool;
}

#[async_trait]
pub trait Driver: Send + Sync {
    fn spec(&self) -> &AgentSpec;
    async fn run_turn(&self, input: TurnInput, turn: &mut dyn TurnHost) -> TurnResult;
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
    async fn adopt(&self, adoption: Adoption, events: Arc<dyn SessionHost>) -> Result<()>;
    async fn compact(
        &self,
        input: CompactInput,
        events: Arc<dyn SessionHost>,
    ) -> Result<CompactOutcome>;
    async fn one_shot(&self, request: OneShot<'_>, tools: bool) -> Result<OneShotReply>;
    async fn end_session(&self, session_id: &str, why: EndReason);
    async fn shutdown(&self);
    fn skills(&self) -> SkillPaths;

    fn start(&self, _start: &HostStart) {}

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
    pub fn new(config_home: Option<PathBuf>, roots: Vec<PathBuf>) -> Self {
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
pub trait Account: Send + Sync {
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

    fn prepare_login_env(&self, _profile: Option<&str>) -> Result<Vec<(&'static str, OsString)>> {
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

    fn accepts_provider(&self, _provider: &str) -> bool {
        false
    }

    fn login_refused(&self, _profile: Option<&str>, _info: &HarnessInfo) -> bool {
        false
    }

    fn login_args(&self, _browser_elsewhere: bool) -> Vec<String> {
        Vec::new()
    }

    fn profile_login_args(&self) -> Vec<String> {
        Vec::new()
    }

    fn login_completed(&self) -> Option<fn(&str) -> bool> {
        None
    }

    async fn sign_in_lease(&self) -> Result<Option<SignInLease>> {
        Ok(None)
    }

    fn sign_in_finished(&self, _profile: Option<&str>) {}

    async fn login_changed(&self, _profile: Option<&str>) {}

    fn model_override(&self) -> Option<String> {
        None
    }

    fn auth_settled(&self, _info: &mut HarnessInfo) -> bool {
        false
    }

    fn auth_shown(&self, _info: &mut HarnessInfo) {}

    fn auth_cached(&self, _info: &HarnessInfo) {}

    fn auth_detected(&self, _info: &HarnessInfo, _switched_account: bool) {}

    fn before_auth_check(&self) {}

    fn retry_auth(&self) -> bool {
        false
    }

    fn auth_announcement(&self) -> Option<HarnessAuthState> {
        None
    }
}

pub struct SignInLease {
    env: (&'static str, OsString),
    _held: Box<dyn Send + Sync>,
}

impl SignInLease {
    pub fn new(env: (&'static str, OsString), held: impl Send + Sync + 'static) -> Self {
        Self {
            env,
            _held: Box::new(held),
        }
    }

    pub fn env(&self) -> (&'static str, OsString) {
        self.env.clone()
    }
}

pub trait Agent: Driver + Account {}

impl<T: Driver + Account> Agent for T {}
