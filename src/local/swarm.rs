use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::{broadcast, Mutex, Notify};

use crate::error::{anyhow, bail, Result};
use crate::local::chat::{
    ChatHost, OrxDisplay, OrxKind, OrxSource, TurnOverrides, WirePrompt, ORX_MESSAGE_PREFIX,
};
use crate::local::harness::{self, FailureCause, PermissionMode};
use crate::store::{
    is_terminal_status, now_ms, Store, StoredAgentSelection, StoredChatSession, StoredRun,
    StoredSwarm, StoredSwarmMember, StoredSwarmPost, SwarmAgentConfig, SwarmConfig, SwarmPostMeta,
    SwarmProvider,
};

const MEMBER_NAMES: &[&str] = &[
    "blip", "whir", "thrum", "chirp", "thud", "boop", "tilde", "caret", "brace", "serif", "kern",
    "pica", "folio", "verso", "recto", "breve", "glyph", "macron", "wug", "fip", "tov", "gup",
    "zob", "pib", "kib", "vub", "nub", "pof", "bap", "mip", "dob", "fub", "tup", "wib", "yob",
    "mup",
];

const MEMBER_ADJECTIVES: &[&str] = &[
    "swift", "bright", "steady", "clear", "crisp", "keen", "calm", "bold", "sharp", "prime",
    "vivid", "brisk",
];

const MEMBER_SHAPES: &[&str] = &[
    "diamond", "triangle", "hexagon", "circle", "square", "pentagon",
];

const MEMBER_TONES: &[&str] = &[
    "blue", "green", "purple", "orange", "teal", "pink", "amber", "indigo",
];

const MAX_SWARM_MEMBERS: usize = 48;
const MAX_POST_BODY_CHARS: usize = 16_000;
const MAX_STATUS_CHARS: usize = 140;
const DEFAULT_CHECKIN_INTERVAL_MS: i64 = 60 * 60 * 1000;
const MIN_CHECKIN_INTERVAL_MS: i64 = 5 * 60 * 1000;
const MAX_CHECKIN_INTERVAL_MS: i64 = 240 * 60 * 1000;
const FRONTIER_WAKE_DELAY_MS: i64 = 60 * 1000;
const BLOCKER_WAKE_DELAY_MS: i64 = 15 * 1000;
const POST_STEER_FOLLOWUP_MS: i64 = 10 * 60 * 1000;
const FRONTIER_WAKE_COOLDOWN_MS: i64 = 5 * 60 * 1000;
const BLOCKER_WAKE_COOLDOWN_MS: i64 = 3 * 60 * 1000;
const HEADROOM_DISPATCH_GRACE_MS: i64 = 60 * 1000;
const HEADROOM_END_BUFFER_MS: i64 = 5 * 60 * 1000;
const HEADROOM_WAKE_COOLDOWN_MS: i64 = 2 * 60 * 1000;
const HEADROOM_SWARM_MIN_GAP_MS: i64 = 20 * 1000;
const HEADROOM_MAX_PER_SWEEP: usize = 4;
const HEADROOM_LAUNCH_CLAIM_TTL_MS: i64 = 3 * 60 * 1000;
const IDLE_PARTICIPATION_THRESHOLD_MS: i64 = 10 * 60 * 1000;
const IDLE_PARTICIPATION_SWARM_GAP_MS: i64 = 3 * 60 * 1000;
const FAILING_RETRY_MS: i64 = 10 * 60 * 1000;
const ORX_RESTART_FAILURES: &[&str] = &["server_quit", "server_restarted"];
const ENDED_RUN_CARD_SYNC_WINDOW_MS: i64 = 7 * 24 * 60 * 60 * 1000;

fn swarm_dispatch_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

pub(crate) async fn lock_swarm_dispatch() -> tokio::sync::MutexGuard<'static, ()> {
    swarm_dispatch_lock().lock().await
}

#[derive(Default)]
struct HeadroomState {
    member_last_wake: HashMap<String, i64>,
    swarm_last_wave: HashMap<String, i64>,
    in_flight_launchers: HashMap<String, i64>,
    member_last_activity: HashMap<String, i64>,
    swarm_last_idle_nudge: HashMap<String, i64>,
}

fn headroom_state() -> &'static std::sync::Mutex<HeadroomState> {
    static STATE: OnceLock<std::sync::Mutex<HeadroomState>> = OnceLock::new();
    STATE.get_or_init(|| std::sync::Mutex::new(HeadroomState::default()))
}

pub fn forget_swarm_runtime(swarm_id: &str, member_ids: &[String]) {
    let mut state = headroom_state()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    state.swarm_last_wave.remove(swarm_id);
    state.swarm_last_idle_nudge.remove(swarm_id);
    for id in member_ids {
        state.member_last_wake.remove(id);
        state.in_flight_launchers.remove(id);
        state.member_last_activity.remove(id);
    }
}

fn count_active_launchers(
    members: &[StoredSwarmMember],
    busy_sessions: &HashSet<&str>,
    active_by_session: &HashMap<String, usize>,
    in_flight_launchers: &HashMap<String, i64>,
    now: i64,
) -> usize {
    members
        .iter()
        .filter(|m| {
            busy_sessions.contains(m.session_id.as_str())
                && active_by_session
                    .get(m.session_id.as_str())
                    .copied()
                    .unwrap_or(0)
                    == 0
                && in_flight_launchers
                    .get(m.id.as_str())
                    .is_some_and(|&claimed_at| {
                        now.saturating_sub(claimed_at) < HEADROOM_LAUNCH_CLAIM_TTL_MS
                    })
        })
        .count()
}

fn pick_idle_participation_candidate<'a>(
    members: &'a [StoredSwarmMember],
    busy_sessions: &HashSet<&str>,
    just_woken_ids: &HashSet<&str>,
    active_by_session: &HashMap<String, usize>,
    member_last_activity: &HashMap<String, i64>,
    swarm_started_at: i64,
    now: i64,
) -> Option<&'a StoredSwarmMember> {
    let mut eligible: Vec<(&StoredSwarmMember, i64)> = members
        .iter()
        .filter_map(|m| {
            if busy_sessions.contains(m.session_id.as_str())
                || just_woken_ids.contains(m.id.as_str())
            {
                return None;
            }
            let active = active_by_session
                .get(m.session_id.as_str())
                .copied()
                .unwrap_or(0);
            if active > 0 {
                return None;
            }
            let last_seen = member_last_activity
                .get(m.id.as_str())
                .copied()
                .unwrap_or(swarm_started_at);
            if now.saturating_sub(last_seen) < IDLE_PARTICIPATION_THRESHOLD_MS {
                return None;
            }
            Some((m, last_seen))
        })
        .collect();
    eligible.sort_by(|(a, a_seen), (b, b_seen)| {
        a_seen
            .cmp(b_seen)
            .then_with(|| a.last_woken_post_id.cmp(&b.last_woken_post_id))
            .then_with(|| a.created_at.cmp(&b.created_at))
            .then_with(|| a.name.cmp(&b.name))
    });
    eligible.into_iter().next().map(|(m, _)| m)
}

fn pick_headroom_candidates<'a>(
    members: &'a [StoredSwarmMember],
    busy_sessions: &HashSet<&str>,
    just_woken_ids: &HashSet<&str>,
    active_by_session: &HashMap<String, usize>,
    member_last_wake: &HashMap<String, i64>,
    now: i64,
    max_pick: usize,
) -> Vec<&'a StoredSwarmMember> {
    if max_pick == 0 {
        return Vec::new();
    }
    let mut eligible: Vec<(&StoredSwarmMember, usize, i64)> = members
        .iter()
        .filter_map(|m| {
            if busy_sessions.contains(m.session_id.as_str())
                || just_woken_ids.contains(m.id.as_str())
            {
                return None;
            }
            let active = active_by_session
                .get(m.session_id.as_str())
                .copied()
                .unwrap_or(0);
            if active >= 2 {
                return None;
            }
            let last_wake = member_last_wake.get(m.id.as_str()).copied().unwrap_or(0);
            if last_wake > 0 && now.saturating_sub(last_wake) < HEADROOM_WAKE_COOLDOWN_MS {
                return None;
            }
            Some((m, active, last_wake))
        })
        .collect();
    eligible.sort_by(|(a, a_active, a_wake), (b, b_active, b_wake)| {
        a_active
            .cmp(b_active)
            .then_with(|| a_wake.cmp(b_wake))
            .then_with(|| a.last_woken_post_id.cmp(&b.last_woken_post_id))
            .then_with(|| a.created_at.cmp(&b.created_at))
            .then_with(|| a.name.cmp(&b.name))
    });
    eligible
        .into_iter()
        .take(max_pick)
        .map(|(m, _, _)| m)
        .collect()
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartSwarmRequest {
    pub project_id: String,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub source_session_id: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    pub goal: String,
    #[serde(default)]
    pub config: SwarmConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SwarmProposedAgent {
    pub harness: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_id: Option<String>,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_level: Option<String>,
    pub count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwarmSetupProposal {
    pub title: String,
    pub goal: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kickoff_notes: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agents: Vec<SwarmProposedAgent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compute_backend: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_concurrent_runs: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spend_limit_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compute_spend_limit_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_limit_ms: Option<i64>,
    #[serde(default = "default_true")]
    pub auto_post_runs: bool,
    #[serde(default = "default_true")]
    pub assign_reviewers: bool,
    #[serde(default)]
    pub revision: u32,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Default)]
pub struct SwarmCoordinatorHandle {
    wake: Arc<Notify>,
}

impl SwarmCoordinatorHandle {
    pub fn new() -> Self {
        Self {
            wake: Arc::new(Notify::new()),
        }
    }

    pub fn notify(&self) {
        self.wake.notify_one();
    }
}

pub fn default_swarm_effort(model: &str) -> Option<String> {
    let lower = model.to_ascii_lowercase();
    if lower.contains("haiku") || lower.contains("luna") {
        Some("max".to_string())
    } else {
        Some("high".to_string())
    }
}

fn swarm_permission_mode(harness_id: &str) -> Option<String> {
    let child = harness::chat_harness(harness_id)?;
    let choices = child.options().permission_modes;
    if choices.is_empty() {
        return None;
    }
    let bypass_unconfirmed = harness_id == "claude-code"
        && harness::claude::full_access() == harness::claude::FullAccess::NeedsRootConsent;
    let rank = |mode: PermissionMode| match mode {
        PermissionMode::Plan | PermissionMode::Ask => 0,
        PermissionMode::AcceptEdits => 1,
        PermissionMode::Auto => 2,
        PermissionMode::Bypass => 3,
    };
    choices
        .iter()
        .filter_map(|choice| {
            PermissionMode::from_id(&choice.id)
                .filter(|mode| *mode != PermissionMode::Plan)
                .filter(|mode| !(bypass_unconfirmed && *mode == PermissionMode::Bypass))
                .map(|mode| (rank(mode), choice.id.clone()))
        })
        .max_by_key(|(r, _)| *r)
        .map(|(_, id)| id)
}

fn member_name_for(index: usize) -> String {
    let n = MEMBER_NAMES.len();
    if index < n {
        return MEMBER_NAMES[index].to_string();
    }
    let tier = (index / n) - 1;
    if tier < MEMBER_ADJECTIVES.len() {
        return format!("{}-{}", MEMBER_ADJECTIVES[tier], MEMBER_NAMES[index % n]);
    }
    let overflow = index - (n + n * MEMBER_ADJECTIVES.len());
    let base_idx = (overflow.wrapping_mul(7) + 5) % n;
    let round = overflow / n;
    let code = if round < 900 {
        100 + ((round.wrapping_mul(137) + base_idx.wrapping_mul(29)) % 900)
    } else {
        1000 + (round - 900)
    };
    format!("{}-{code}", MEMBER_NAMES[base_idx])
}

fn derive_title(explicit: Option<&str>, goal: &str) -> String {
    if let Some(title) = explicit.map(str::trim).filter(|t| !t.is_empty()) {
        return title.chars().take(80).collect();
    }
    let first_line = goal
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("Research Swarm");
    let chars: Vec<char> = first_line.chars().collect();
    if chars.len() <= 64 {
        first_line.to_string()
    } else {
        let truncated: String = chars[..63].iter().collect();
        format!("{}…", truncated.trim_end())
    }
}

pub fn emit_swarm_updated(chat: &ChatHost, swarm: &StoredSwarm) {
    chat.emit_event(
        "swarm.updated",
        json!({
            "swarmId": swarm.id,
            "sessionId": swarm.session_id,
            "projectId": swarm.project_id,
            "status": swarm.status,
        }),
    );
}

pub async fn start_swarm(
    chat: &Arc<ChatHost>,
    coordinator: &SwarmCoordinatorHandle,
    req: StartSwarmRequest,
    launch_turns: bool,
) -> Result<(StoredSwarm, Vec<StoredSwarmMember>)> {
    let goal = req.goal.trim().to_string();
    if goal.is_empty() {
        bail!("Describe a goal for the swarm before starting.");
    }
    let expanded_agents = expand_agents(&req.config.agents)?;
    if expanded_agents.is_empty() {
        bail!("Add at least one agent to the swarm before starting.");
    }
    if expanded_agents.len() > MAX_SWARM_MEMBERS {
        bail!("A swarm can have at most {MAX_SWARM_MEMBERS} agents.");
    }
    for limit in [
        req.config.spend_limit_usd,
        req.config.compute_spend_limit_usd,
    ]
    .into_iter()
    .flatten()
    {
        if !limit.is_finite() || limit <= 0.0 {
            bail!("Spend limits must be greater than $0.");
        }
    }
    if let Some(ms) = req.config.time_limit_ms {
        if ms <= 0 {
            bail!("Time limit must be positive.");
        }
    }

    let store = Store::open()?;
    let project = store
        .get_local_project(&req.project_id)?
        .ok_or_else(|| anyhow!("Project `{}` was not found.", req.project_id))?;
    if !crate::local::git::is_repository(std::path::Path::new(&project.repo_path)) {
        bail!("Initialize Git in this project before starting a swarm so each agent gets an isolated worktree.");
    }

    let now = now_ms();
    let title = derive_title(req.title.as_deref(), &goal);
    let first_agent = &expanded_agents[0];

    let parent_session = if let Some(existing_id) = req.session_id.as_deref() {
        let mut session = store
            .get_chat_session(existing_id)?
            .ok_or_else(|| anyhow!("Chat session `{existing_id}` was not found."))?;
        if session.project_id != project.id {
            bail!("Chat session `{existing_id}` belongs to a different project.");
        }
        if store.get_swarm_by_session(&session.id)?.is_some() {
            bail!("This chat already hosts a swarm.");
        }
        if session
            .title
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .is_empty()
        {
            session.title = Some(title.clone());
            session.title_source = Some("user".to_string());
            store.set_chat_session_title(&session.id, &title, "user")?;
        }
        session
    } else {
        let parent = StoredChatSession {
            id: format!("chat_{}", uuid::Uuid::new_v4()),
            project_id: project.id.clone(),
            harness: first_agent.harness.clone(),
            profile_id: first_agent.profile_id.clone(),
            native_session_id: None,
            native_fork_at: None,
            title: Some(title.clone()),
            title_source: Some("user".to_string()),
            model: Some(first_agent.model.clone()),
            service_tier: None,
            permission_mode: swarm_permission_mode(&first_agent.harness),
            plan_mode: false,
            plan_reset_pending: false,
            reasoning_level: first_agent.reasoning_level.clone(),
            archived: false,
            context_usage_json: None,
            bootstrap_context: None,
            goal: Some(goal.clone()),
            active_leaf_id: None,
            side_parent_session_id: None,
            side_parent_leaf_id: None,
            created_at: now,
            updated_at: now,
        };
        store.create_chat_session(&parent)?;
        parent
    };

    let swarm_id = format!("swarm_{}", uuid::Uuid::new_v4());
    let ends_at = req.config.time_limit_ms.map(|ms| now.saturating_add(ms));
    let checkin_interval_ms = req
        .config
        .checkin_interval_ms
        .map(|ms| ms.clamp(MIN_CHECKIN_INTERVAL_MS, MAX_CHECKIN_INTERVAL_MS))
        .or(Some(DEFAULT_CHECKIN_INTERVAL_MS));
    let next_checkin_at = checkin_interval_ms.map(|ms| now.saturating_add(ms));

    let companion_session = resolve_companion_session(
        &store,
        &project.id,
        &parent_session.id,
        &req,
        &title,
        &expanded_agents,
        now,
    )?;

    let swarm = StoredSwarm {
        id: swarm_id.clone(),
        project_id: project.id.clone(),
        session_id: parent_session.id.clone(),
        title: title.clone(),
        goal: goal.clone(),
        status: "running".to_string(),
        config: req.config.clone(),
        user_last_read_post_id: 0,
        started_at: now,
        ends_at,
        ended_at: None,
        stop_reason: None,
        created_at: now,
        updated_at: now,
        companion_session_id: Some(companion_session.id.clone()),
        companion_last_read_post_id: 0,
        checkin_interval_ms,
        checkin_paused: false,
        next_checkin_at,
        last_checkin_at: None,
    };

    let mut members = Vec::with_capacity(expanded_agents.len());
    let mut member_sessions = Vec::with_capacity(expanded_agents.len());
    for (idx, agent) in expanded_agents.iter().enumerate() {
        let name = member_name_for(idx);
        let shape = MEMBER_SHAPES[idx % MEMBER_SHAPES.len()].to_string();
        let tone = MEMBER_TONES[idx % MEMBER_TONES.len()].to_string();
        let session_id = format!("chat_{}", uuid::Uuid::new_v4());
        let reasoning = agent
            .reasoning_level
            .clone()
            .or_else(|| default_swarm_effort(&agent.model));
        let child = StoredChatSession {
            id: session_id.clone(),
            project_id: project.id.clone(),
            harness: agent.harness.clone(),
            profile_id: agent.profile_id.clone(),
            native_session_id: None,
            native_fork_at: None,
            title: Some(name.clone()),
            title_source: Some("user".to_string()),
            model: Some(agent.model.clone()),
            service_tier: None,
            permission_mode: swarm_permission_mode(&agent.harness),
            plan_mode: false,
            plan_reset_pending: false,
            reasoning_level: reasoning.clone(),
            archived: false,
            context_usage_json: None,
            bootstrap_context: None,
            goal: None,
            active_leaf_id: None,
            side_parent_session_id: None,
            side_parent_leaf_id: None,
            created_at: now + idx as i64,
            updated_at: now + idx as i64,
        };
        store.create_chat_session(&child)?;
        member_sessions.push(child);
        members.push(StoredSwarmMember {
            id: format!("smem_{}", uuid::Uuid::new_v4()),
            swarm_id: swarm_id.clone(),
            session_id,
            name,
            shape,
            tone,
            harness: agent.harness.clone(),
            profile_id: agent.profile_id.clone(),
            model: agent.model.clone(),
            reasoning_level: reasoning,
            status_line: "Joining swarm".to_string(),
            last_read_post_id: 0,
            last_woken_post_id: 0,
            review_count: 0,
            last_reviewed_at: None,
            created_at: now + idx as i64,
        });
    }

    store.create_swarm(&swarm, &members)?;
    let goal_post = store.create_swarm_post(&swarm.id, "user", None, None, &goal, None)?;
    for member in &members {
        store.mark_member_woken(&member.id, goal_post.id)?;
    }

    let companion_id = companion_session.id.clone();
    chat.emit_session(Some(parent_session)).await;
    chat.emit_session(Some(companion_session)).await;
    for child in member_sessions {
        chat.emit_session(Some(child)).await;
    }
    emit_swarm_updated(chat, &swarm);

    if launch_turns {
        if let Err(err) = chat
            .compact_for_director(&swarm.id, &companion_id, &swarm.title, &swarm.goal)
            .await
        {
            chat.report_director_compaction_error(&companion_id, &err);
        }
        {
            let mut state = headroom_state()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            for member in &members {
                state.in_flight_launchers.insert(member.id.clone(), now);
                state.member_last_activity.insert(member.id.clone(), now);
            }
        }
        let chat_bg = Arc::clone(chat);
        let coordinator_bg = coordinator.clone();
        let project_bg = project.clone();
        let swarm_bg = swarm.clone();
        let members_bg = members.clone();
        let goal_bg = goal.clone();
        tokio::spawn(async move {
            let peer_handles: Vec<String> =
                members_bg.iter().map(|m| format!("@{}", m.name)).collect();
            for member in &members_bg {
                let still_running = Store::open()
                    .ok()
                    .and_then(|s| s.get_swarm(&swarm_bg.id).ok().flatten())
                    .is_some_and(|s| s.status == "running");
                if !still_running {
                    break;
                }
                let project_for_wt = project_bg.clone();
                let sid_for_wt = member.session_id.clone();
                if let Err(err) = tokio::task::spawn_blocking(move || match Store::open() {
                    Ok(wt_store) => {
                        if let Err(err) = crate::local::git::ensure_session_worktree(
                            &wt_store,
                            &project_for_wt,
                            &sid_for_wt,
                        ) {
                            eprintln!(
                                "orx swarm: could not prepare worktree for {sid_for_wt}: {err}"
                            );
                        }
                    }
                    Err(err) => {
                        eprintln!(
                            "orx swarm: could not open store for worktree {sid_for_wt}: {err}"
                        );
                    }
                })
                .await
                {
                    eprintln!(
                        "orx swarm: worktree task failed for {}: {err}",
                        member.session_id
                    );
                }
                let prompt = build_kickoff_prompt(&swarm_bg, member, &peer_handles);
                let display = OrxDisplay {
                    text: format!("Swarm kickoff ({}) — {}", swarm_bg.title, goal_bg),
                    source: OrxSource {
                        kind: OrxKind::Task,
                        from: Some(swarm_bg.session_id.clone()),
                        status: None,
                        post_ids: Vec::new(),
                    },
                };
                if let Err(err) = chat_bg
                    .send_message(
                        &member.session_id,
                        prompt,
                        TurnOverrides::default(),
                        Vec::new(),
                        Vec::new(),
                        Some(format!("ct_swarm_kickoff_{}", member.id)),
                        Some(display),
                    )
                    .await
                {
                    eprintln!(
                        "orx swarm: failed to start kickoff turn for {} ({}): {err}",
                        member.name, member.session_id
                    );
                }
            }
            coordinator_bg.notify();
        });
    } else {
        coordinator.notify();
    }

    crate::telemetry::capture_swarm_started(
        members.len() as u64,
        members.iter().map(|member| member.harness.as_str()),
        swarm.config.compute_backend.as_deref(),
    );
    Ok((swarm, members))
}

fn resolve_companion_session(
    store: &Store,
    project_id: &str,
    parent_session_id: &str,
    req: &StartSwarmRequest,
    title: &str,
    expanded_agents: &[ExpandedAgent],
    now: i64,
) -> Result<StoredChatSession> {
    let goal = req.goal.trim();
    if let Some(source_id) = req
        .source_session_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some(source) = store.get_chat_session(source_id)? {
            if source.project_id == project_id && source.id != parent_session_id {
                let already_attached = source.side_parent_session_id.is_some()
                    || store.get_swarm_by_session(&source.id)?.is_some()
                    || store.get_swarm_member_by_session(&source.id)?.is_some()
                    || store.get_swarm_by_companion_session(&source.id)?.is_some();
                if !already_attached {
                    if source
                        .title
                        .as_deref()
                        .map(str::trim)
                        .unwrap_or("")
                        .is_empty()
                    {
                        store.set_chat_session_title(
                            &source.id,
                            &format!("Director · {title}"),
                            "user",
                        )?;
                    }
                    if let Some(updated) = store.get_chat_session(&source.id)? {
                        return Ok(updated);
                    }
                } else {
                    let source_snapshot = crate::local::harness::compaction_snapshot(&source.id)?;
                    let trimmed_snapshot = source_snapshot.trim();
                    let bootstrap_context = (!trimmed_snapshot.is_empty()).then(|| {
                        format!(
                            "<orx-compacted-context>\nThis Director session started from planning chat `{}` for swarm \"{title}\". Your Director playbook and `orx-swarm-director` rules are active in your system instructions. Use this planning handoff as prior context; do not repeat completed pre-launch steps.\n\n{trimmed_snapshot}\n</orx-compacted-context>",
                            source.id
                        )
                    });
                    let cloned = StoredChatSession {
                        id: format!("chat_{}", uuid::Uuid::new_v4()),
                        project_id: project_id.to_string(),
                        harness: source.harness.clone(),
                        profile_id: source.profile_id.clone(),
                        native_session_id: None,
                        native_fork_at: None,
                        title: Some(format!("Director · {title}")),
                        title_source: Some("user".to_string()),
                        model: source.model.clone(),
                        service_tier: source.service_tier.clone(),
                        permission_mode: source
                            .permission_mode
                            .clone()
                            .or_else(|| swarm_permission_mode(&source.harness)),
                        plan_mode: false,
                        plan_reset_pending: false,
                        reasoning_level: source.reasoning_level,
                        archived: false,
                        context_usage_json: None,
                        bootstrap_context,
                        goal: Some(goal.to_string()),
                        active_leaf_id: None,
                        side_parent_session_id: Some(parent_session_id.to_string()),
                        side_parent_leaf_id: None,
                        created_at: now,
                        updated_at: now,
                    };
                    store.create_chat_session(&cloned)?;
                    return Ok(cloned);
                }
            }
        }
    }

    let director_spec = pick_companion_agent(expanded_agents);
    let companion = StoredChatSession {
        id: format!("chat_{}", uuid::Uuid::new_v4()),
        project_id: project_id.to_string(),
        harness: director_spec.harness.clone(),
        profile_id: director_spec.profile_id.clone(),
        native_session_id: None,
        native_fork_at: None,
        title: Some(format!("Director · {title}")),
        title_source: Some("user".to_string()),
        model: Some(director_spec.model.clone()),
        service_tier: None,
        permission_mode: swarm_permission_mode(&director_spec.harness),
        plan_mode: false,
        plan_reset_pending: false,
        reasoning_level: director_spec
            .reasoning_level
            .clone()
            .or_else(|| default_swarm_effort(&director_spec.model)),
        archived: false,
        context_usage_json: None,
        bootstrap_context: None,
        goal: Some(goal.to_string()),
        active_leaf_id: None,
        side_parent_session_id: Some(parent_session_id.to_string()),
        side_parent_leaf_id: None,
        created_at: now,
        updated_at: now,
    };
    store.create_chat_session(&companion)?;
    Ok(companion)
}

struct ExpandedAgent {
    harness: String,
    profile_id: Option<String>,
    model: String,
    reasoning_level: Option<String>,
}

fn expand_agents(agents: &[SwarmAgentConfig]) -> Result<Vec<ExpandedAgent>> {
    let mut out = Vec::new();
    for entry in agents {
        if entry.count == 0 {
            continue;
        }
        let harness = entry.harness.trim();
        let model = entry.model.trim();
        if harness.is_empty() || model.is_empty() {
            bail!("Every swarm agent must specify both a harness and a model.");
        }
        for _ in 0..entry.count {
            out.push(ExpandedAgent {
                harness: harness.to_string(),
                profile_id: entry.profile_id.clone(),
                model: model.to_string(),
                reasoning_level: entry.reasoning_level.clone(),
            });
        }
    }
    Ok(out)
}

fn pick_companion_agent(agents: &[ExpandedAgent]) -> &ExpandedAgent {
    let rank = |model: &str| -> u8 {
        let lower = model.to_ascii_lowercase();
        if lower.contains("fable") {
            6
        } else if lower.contains("opus") {
            5
        } else if (lower.contains("gpt") || lower.contains("sol"))
            && !lower.contains("luna")
            && !lower.contains("mini")
        {
            4
        } else if lower.contains("hydrogen") || lower.contains("sonnet") {
            3
        } else if lower.contains("neon") || lower.contains("gemini") {
            2
        } else {
            1
        }
    };
    agents
        .iter()
        .max_by_key(|agent| rank(&agent.model))
        .expect("agents is non-empty")
}

fn model_family_nudge(model: &str) -> &'static str {
    let lower = model.to_ascii_lowercase();
    if lower.contains("fable") {
        "Keep board posts crisp (under ~450 chars unless posting a multi-run summary table) and lead with the 1-line bold verdict first."
    } else if lower.contains("opus") {
        "Pair your deep diagnostics with timely execution: once an audit points to a concrete experiment, launch a screen instead of polishing analysis indefinitely."
    } else if (lower.contains("gpt") || lower.contains("sol"))
        && !lower.contains("luna")
        && !lower.contains("mini")
    {
        "Balance your sharp peer audits with bold builder swings whenever compute has headroom — don't stick only to safe single-knob screens."
    } else if lower.contains("gemini") || lower.contains("hydrogen") || lower.contains("neon") {
        "Before calling a win or curve shape from n=1, inspect worst-case failure clips/outliers (not just headline averages) and verify across disjoint seeds."
    } else if lower.contains("haiku") {
        "Always call `swarm_read` immediately before claiming to avoid collisions, and double-check run IDs, file paths, and blank lines around Markdown tables before posting."
    } else {
        "Never post mid-run step-count polling updates; verify via `swarm_read` before launching to avoid duplicates, and focus idle turns on fast cross-lab bootstrap reproductions."
    }
}

fn build_kickoff_prompt(
    swarm: &StoredSwarm,
    member: &StoredSwarmMember,
    peer_handles: &[String],
) -> String {
    let mut constraints = Vec::new();
    if let Some(backend) = swarm.config.compute_backend.as_deref() {
        constraints.push(format!("Compute backend: `{backend}`"));
    }
    if let Some(cap) = swarm.config.max_concurrent_runs {
        constraints.push(format!(
            "Max concurrent runs across swarm: {cap} (queue target: keep {cap} running + ~1 queued; builders may keep up to 2 independent jobs in flight when `running + queued < {}`, and hold new launches when `queued >= 2`)",
            cap + 1
        ));
    }
    if let Some(limit) = swarm.config.spend_limit_usd {
        constraints.push(format!(
            "Agent spend limit (token spend outside subscriptions): ${limit:.2}"
        ));
    }
    if let Some(limit) = swarm.config.compute_spend_limit_usd {
        constraints.push(format!(
            "Compute spend limit (metered backends): ${limit:.2}"
        ));
    }
    let constraints_block = if constraints.is_empty() {
        String::new()
    } else {
        format!("\n\n**Limits & Compute**\n- {}", constraints.join("\n- "))
    };
    let notes_block = swarm
        .config
        .kickoff_notes
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|notes| format!("\n\n**Additional Coordinator Instructions**\n{notes}"))
        .unwrap_or_default();
    let nudge = model_family_nudge(&member.model);

    format!(
        "{ORX_MESSAGE_PREFIX}You are **@{name}** in an OpenResearch Swarm (**{title}**).\n\n\
         **Peers on the board:** {peers}\n\n\
         **Research Goal**\n\
         {goal}{constraints_block}{notes_block}\n\n\
         **How this Swarm works**\n\
         - Coordinate on the shared board via `swarm_read`, `swarm_post`, `swarm_reply`, `swarm_status`, and `swarm_who`. Your communication channel is the board — keep your private turn reply to 1 short line.\n\
         - Do NOT spawn `delegate` sub-agents (coordinate with peers via `@handle` instead; `@operator` pings the human running the swarm, so use it only for a question or decision that needs them) and do NOT run `orx milestone` (the Swarm Director maintains the unified status report).\n\
         - Your working directory is a plain Git worktree managed by `orx`. Do NOT initialize or run `jj`.\n\
         - Always call `swarm_read` and `swarm_who` before claiming or launching so you don't duplicate a peer's lane and can see live GPU/run queue depth.\n\
         - Complete **one concrete unit of work per turn** (inspect code/data, launch an experiment, review a finished peer run, or synthesize findings), lead your board post with a **1-line bold verdict + exact numbers** (using `<run id=\"...\" />` and `<file path=\"...\" />` tags when citing runs/files), call `swarm_status`, and **end your turn**.\n\
         - On a **verified breakthrough or new best result**, pass `signal: \"breakthrough\"` to `swarm_post` (wakes the Director after 1m so peer reactions land first). On an **infra outage or user-blocking issue**, pass `signal: \"blocker\"` (wakes the Director right away). For non-urgent Director notes, pass `signal: \"director\"` (queued for the next check-in). Never escalate routine replies.\n\
         - Never post mid-run \"still training at step X\" updates and never sleep/poll in a loop: `orx` wakes you automatically on `@mentions`, finished runs, or `[DIRECTOR STEER]` pivots.\n\
         - Check guardrails, worst-case slices/outliers, and potential confounds when evaluating or reviewing runs. Treat `[DIRECTOR STEER]` posts as authoritative phase pivots.\n\
         - **Style nudge:** {nudge}",
        name = member.name,
        title = swarm.title,
        peers = peer_handles.join(", "),
        goal = swarm.goal,
    )
}

pub fn open_swarm_proposal(
    chat: &ChatHost,
    session_id: &str,
) -> Result<Option<SwarmSetupProposal>> {
    let Some(prompt) = chat.latest_open_card_prompt(session_id, "swarm_setup")? else {
        return Ok(None);
    };
    let Some(value) = prompt.swarm_setup else {
        return Ok(None);
    };
    Ok(serde_json::from_value(value).ok())
}

pub async fn propose_swarm_setup(
    chat: &Arc<ChatHost>,
    session_id: &str,
    proposal: SwarmSetupProposal,
) -> Result<String> {
    let goal = proposal.goal.trim().to_string();
    if goal.is_empty() {
        bail!("`goal` is required for `propose_swarm`.");
    }
    let existing_revision = open_swarm_proposal(chat, session_id)?
        .map(|prev| prev.revision)
        .unwrap_or(0);
    let title = derive_title(Some(&proposal.title), &goal);
    let normalized = SwarmSetupProposal {
        title: title.clone(),
        goal,
        kickoff_notes: proposal
            .kickoff_notes
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        agents: proposal.agents,
        compute_backend: proposal
            .compute_backend
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        max_concurrent_runs: proposal.max_concurrent_runs.filter(|&n| n > 0),
        spend_limit_usd: proposal
            .spend_limit_usd
            .filter(|v| v.is_finite() && *v >= 0.0),
        compute_spend_limit_usd: proposal
            .compute_spend_limit_usd
            .filter(|v| v.is_finite() && *v >= 0.0),
        time_limit_ms: proposal.time_limit_ms.filter(|&ms| ms >= 0),
        auto_post_runs: proposal.auto_post_runs,
        assign_reviewers: proposal.assign_reviewers,
        revision: existing_revision.saturating_add(1),
    };
    let prompt = WirePrompt {
        kind: "swarm_setup".into(),
        swarm_setup: Some(serde_json::to_value(&normalized)?),
        ..Default::default()
    };
    let prompt_id = format!("swarm_setup_{}", uuid::Uuid::new_v4());
    let updated_existing = chat
        .upsert_open_card(session_id, &prompt_id, prompt)
        .await?;
    if !updated_existing {
        crate::telemetry::capture_swarm_proposed(
            normalized.agents.iter().map(|a| u64::from(a.count)).sum(),
            normalized
                .agents
                .iter()
                .filter(|a| a.count > 0)
                .map(|a| a.harness.as_str()),
            normalized.compute_backend.as_deref(),
        );
    }

    let mut summary = Vec::new();
    if !normalized.agents.is_empty() {
        let total: u32 = normalized.agents.iter().map(|a| a.count).sum();
        let roster: Vec<String> = normalized
            .agents
            .iter()
            .map(|a| {
                let effort = a
                    .reasoning_level
                    .as_deref()
                    .map(|e| format!(" ({e})"))
                    .unwrap_or_default();
                format!("{}x {}{effort} via {}", a.count, a.model, a.harness)
            })
            .collect();
        summary.push(format!("Roster ({total} agents): {}", roster.join(", ")));
    }
    if let Some(backend) = normalized.compute_backend.as_deref() {
        let slots = normalized
            .max_concurrent_runs
            .map(|n| format!(" ({n} max concurrent)"))
            .unwrap_or_default();
        summary.push(format!("Compute: {backend}{slots}"));
    } else if let Some(slots) = normalized.max_concurrent_runs {
        summary.push(format!("Max concurrent runs: {slots}"));
    }
    match normalized.time_limit_ms {
        Some(0) => summary.push("Time limit: none".to_string()),
        Some(ms) => summary.push(format!("Time limit: {} min", (ms / 60_000).max(1))),
        None => {}
    }
    for (what, limit) in [
        ("Agent spend limit", normalized.spend_limit_usd),
        ("Compute spend limit", normalized.compute_spend_limit_usd),
    ] {
        match limit {
            Some(usd) if usd > 0.0 => summary.push(format!("{what}: ${usd:.2}")),
            Some(_) => summary.push(format!("{what}: none")),
            None => {}
        }
    }
    let details = if summary.is_empty() {
        String::new()
    } else {
        format!("\n- {}", summary.join("\n- "))
    };
    let verb = if updated_existing {
        format!("Updated the open Swarm proposal card \"{title}\" in place.")
    } else {
        format!("Posted the Swarm proposal card \"{title}\" above the composer.")
    };
    Ok(format!(
        "{verb}{details}\n\nThe user can review/tweak it and click Start swarm, or ask you to change anything. Calling `propose_swarm` again edits this same card in place (all fields: title, goal, kickoffNotes, agents, computeBackend, maxConcurrentRuns, timeLimitMinutes, spendLimitUsd, computeSpendLimitUsd, autoPostRuns, assignReviewers)."
    ))
}

enum ReaderRole {
    Member(Box<StoredSwarmMember>),
    Companion,
    Observer,
}

fn resolve_swarm_for_reader(
    store: &Store,
    caller_session_id: &str,
    args: &Value,
) -> Result<(StoredSwarm, ReaderRole)> {
    if let Some(member) = store.get_swarm_member_by_session(caller_session_id)? {
        let swarm = require_swarm(store, &member.swarm_id)?;
        return Ok((swarm, ReaderRole::Member(Box::new(member))));
    }
    if let Some(swarm) = store.get_swarm_by_companion_session(caller_session_id)? {
        return Ok((swarm, ReaderRole::Companion));
    }
    if let Some(swarm_id) = args
        .get("swarmId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Ok((require_swarm(store, swarm_id)?, ReaderRole::Observer));
    }
    let caller = store
        .get_chat_session(caller_session_id)?
        .ok_or_else(|| anyhow!("Unknown chat session `{caller_session_id}`."))?;
    if let Some(parent_id) = caller.side_parent_session_id.as_deref() {
        if let Some(swarm) = store.get_swarm_by_session(parent_id)? {
            return Ok((swarm, ReaderRole::Observer));
        }
    }
    if let Some(swarm) = store.get_swarm_by_session(&caller.id)? {
        return Ok((swarm, ReaderRole::Observer));
    }
    let swarms = store.list_project_swarms(&caller.project_id)?;
    let swarm = swarms
        .into_iter()
        .find(|s| s.status == "running")
        .or_else(|| {
            store
                .list_project_swarms(&caller.project_id)
                .ok()
                .and_then(|list| list.into_iter().next())
        })
        .ok_or_else(|| anyhow!("No swarm found in this project."))?;
    Ok((swarm, ReaderRole::Observer))
}

pub fn mcp_swarm_read(caller_session_id: &str, args: &Value) -> Result<String> {
    let store = Store::open()?;
    let (swarm, role) = resolve_swarm_for_reader(&store, caller_session_id, args)?;
    let members = store.list_swarm_members(&swarm.id)?;
    let by_id: HashMap<&str, &StoredSwarmMember> =
        members.iter().map(|m| (m.id.as_str(), m)).collect();
    let default_limit = match role {
        ReaderRole::Member(_) => 40,
        ReaderRole::Companion => 80,
        ReaderRole::Observer => 60,
    };
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(default_limit)
        .clamp(1, 200) as usize;
    let explicit_after = args.get("after").and_then(Value::as_i64);

    match role {
        ReaderRole::Member(member) => {
            let after = explicit_after.unwrap_or(member.last_read_post_id);
            let posts = store.list_swarm_posts(&swarm.id, after, limit)?;
            if let Some(last) = posts.last() {
                store.mark_member_read(&member.id, last.id)?;
            }
            if posts.is_empty() {
                return Ok(format!("No new posts after #{after}."));
            }
            let lines: Vec<String> = posts
                .iter()
                .map(|post| format_post_for_agent(post, &by_id))
                .collect();
            Ok(lines.join("\n\n"))
        }
        ReaderRole::Companion => {
            let after = explicit_after.unwrap_or(swarm.companion_last_read_post_id);
            let posts = store.list_swarm_posts(&swarm.id, after, limit)?;
            if let Some(last) = posts.last() {
                store.mark_swarm_companion_read(&swarm.id, last.id)?;
            }
            if posts.is_empty() {
                return Ok(format!("No new posts after #{after}."));
            }
            let lines: Vec<String> = posts
                .iter()
                .map(|post| format_post_for_agent(post, &by_id))
                .collect();
            Ok(lines.join("\n\n"))
        }
        ReaderRole::Observer => {
            let posts = if let Some(after) = explicit_after {
                store.list_swarm_posts(&swarm.id, after, limit)?
            } else {
                store.list_recent_swarm_posts(&swarm.id, limit)?
            };
            let goal_head = swarm.goal.lines().next().unwrap_or("").trim();
            let mut header = format!(
                "Swarm: {} (id: {}, status: {}, {} members)\nGoal: {goal_head}",
                swarm.title,
                swarm.id,
                swarm.status,
                members.len()
            );
            if posts.is_empty() {
                header.push_str("\n\nNo posts yet.");
                return Ok(header);
            }
            let mut lines = Vec::with_capacity(posts.len() + 1);
            lines.push(header);
            for post in &posts {
                lines.push(format_post_for_agent(post, &by_id));
            }
            Ok(lines.join("\n\n"))
        }
    }
}

pub fn mcp_swarm_post(
    chat: &ChatHost,
    coordinator: &SwarmCoordinatorHandle,
    caller_session_id: &str,
    args: &Value,
) -> Result<String> {
    let body = args
        .get("body")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("`body` is required and cannot be empty."))?;
    if body.chars().count() > MAX_POST_BODY_CHARS {
        bail!("Post exceeds {MAX_POST_BODY_CHARS} characters; keep board posts concise.");
    }
    let signal = match args
        .get("signal")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
    {
        None => None,
        Some(s) if s == "frontier" => Some("breakthrough".to_string()),
        Some(s) if matches!(s.as_str(), "breakthrough" | "blocker" | "director") => Some(s),
        Some(other) => {
            bail!("Invalid `signal` `{other}`: expected `breakthrough`, `blocker`, or `director`.")
        }
    };
    let store = Store::open()?;
    let member = require_member(&store, caller_session_id)?;
    let swarm = require_swarm(&store, &member.swarm_id)?;
    let meta = signal.as_ref().map(|sig| SwarmPostMeta {
        kind: "signal".into(),
        frontier: sig == "breakthrough",
        signal: Some(sig.clone()),
        ..Default::default()
    });
    let post = store.create_swarm_post(
        &swarm.id,
        "member",
        Some(&member.id),
        None,
        body,
        meta.as_ref(),
    )?;

    let updated_swarm = match signal.as_deref() {
        Some(sig @ ("breakthrough" | "blocker")) => pull_checkin_for_signal(&store, swarm, sig),
        _ => swarm,
    };

    emit_swarm_updated(chat, &updated_swarm);
    coordinator.notify();
    let tag_note = signal
        .as_deref()
        .map(|s| format!(" [signal={s}]"))
        .unwrap_or_default();
    Ok(format!(
        "Posted #{}{tag_note} as @{}.",
        post.id, member.name
    ))
}

pub fn mcp_swarm_reply(
    chat: &ChatHost,
    coordinator: &SwarmCoordinatorHandle,
    caller_session_id: &str,
    args: &Value,
) -> Result<String> {
    let reply_to = args
        .get("replyTo")
        .and_then(Value::as_i64)
        .ok_or_else(|| anyhow!("`replyTo` must be a valid post id."))?;
    let body = args
        .get("body")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("`body` is required and cannot be empty."))?;
    if body.chars().count() > MAX_POST_BODY_CHARS {
        bail!("Reply exceeds {MAX_POST_BODY_CHARS} characters; keep board posts concise.");
    }
    let store = Store::open()?;
    let member = require_member(&store, caller_session_id)?;
    let swarm = require_swarm(&store, &member.swarm_id)?;
    if store.get_swarm_post(&swarm.id, reply_to)?.is_none() {
        bail!("Post #{reply_to} was not found in this swarm.");
    }
    let post = store.create_swarm_post(
        &swarm.id,
        "member",
        Some(&member.id),
        Some(reply_to),
        body,
        None,
    )?;
    emit_swarm_updated(chat, &swarm);
    coordinator.notify();
    Ok(format!(
        "Posted reply #{} to #{reply_to} as @{}.",
        post.id, member.name
    ))
}

pub fn mcp_swarm_status(chat: &ChatHost, caller_session_id: &str, args: &Value) -> Result<String> {
    let raw = args
        .get("status")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("`status` is required."))?;
    let status: String = raw
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_STATUS_CHARS)
        .collect();
    let store = Store::open()?;
    let member = require_member(&store, caller_session_id)?;
    let swarm = require_swarm(&store, &member.swarm_id)?;
    store.update_member_status(&member.id, &status)?;
    emit_swarm_updated(chat, &swarm);
    Ok(format!("Updated @{} status to: {status}", member.name))
}

fn swarm_run_counts(
    store: &Store,
    swarm: &StoredSwarm,
    members: &[StoredSwarmMember],
) -> Result<(usize, usize, usize, HashMap<String, usize>)> {
    let member_sessions: HashSet<&str> = members.iter().map(|m| m.session_id.as_str()).collect();
    let runs = store.list_runs_by_project(&swarm.project_id)?;
    let mut running = 0usize;
    let mut queued = 0usize;
    let mut done = 0usize;
    let mut active_by_session: HashMap<String, usize> = HashMap::new();
    for run in &runs {
        if run.created_at < swarm.started_at {
            continue;
        }
        let Some(sid) = run.chat_session_id.as_deref() else {
            continue;
        };
        if !member_sessions.contains(sid) {
            continue;
        }
        if is_terminal_status(&run.status) {
            if run.status == "done" {
                done += 1;
            }
        } else {
            *active_by_session.entry(sid.to_string()).or_default() += 1;
            if run.status == "starting" {
                queued += 1;
            } else {
                running += 1;
            }
        }
    }
    Ok((running, queued, done, active_by_session))
}

pub async fn mcp_swarm_who(
    chat: &ChatHost,
    caller_session_id: &str,
    args: &Value,
) -> Result<String> {
    let store = Store::open()?;
    let (swarm, role) = resolve_swarm_for_reader(&store, caller_session_id, args)?;
    let caller_member = match role {
        ReaderRole::Member(m) => Some(m),
        _ => None,
    };
    let members = store.list_swarm_members(&swarm.id)?;
    let (running, queued, done, active_by_session) = swarm_run_counts(&store, &swarm, &members)?;
    let mut lines = Vec::with_capacity(members.len() + 2);
    lines.push(format!("Swarm: {} (status: {})", swarm.title, swarm.status));
    if let Some(cap) = swarm.config.max_concurrent_runs {
        let cap_u = cap as usize;
        let target = cap_u + 1;
        let guidance = if queued >= 2 {
            "queue full — hold new launches and audit/review"
        } else if running + queued < target {
            "headroom open — builders may launch (up to 2 in flight)"
        } else {
            "on target"
        };
        lines.push(format!(
            "Runs: {running}/{cap_u} running · {queued} queued · {done} completed ({guidance})"
        ));
    } else {
        lines.push(format!(
            "Runs: {running} running · {queued} queued · {done} completed"
        ));
    }
    let now = now_ms();
    for m in &members {
        let busy = chat.is_busy(&m.session_id).await;
        let state = if busy {
            "working"
        } else if member_failure(&store, m, now)?.is_some() {
            "failing (see its notice on the board)"
        } else {
            "idle"
        };
        let runs = active_by_session
            .get(m.session_id.as_str())
            .copied()
            .unwrap_or(0);
        let you = if caller_member.as_ref().is_some_and(|cm| cm.id == m.id) {
            " (you)"
        } else {
            ""
        };
        let focus = if m.status_line.is_empty() {
            "—".to_string()
        } else {
            m.status_line.clone()
        };
        lines.push(format!(
            "- @{}{you} ({}) · {state} · {runs} active run(s) · {focus}",
            m.name, m.model
        ));
    }
    Ok(lines.join("\n"))
}

pub fn mcp_swarm_steer(
    chat: &ChatHost,
    coordinator: &SwarmCoordinatorHandle,
    caller_session_id: &str,
    args: &Value,
) -> Result<String> {
    let raw_body = args
        .get("body")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("`body` is required and cannot be empty."))?;
    if raw_body.chars().count() > MAX_POST_BODY_CHARS {
        bail!("Steer directive exceeds {MAX_POST_BODY_CHARS} characters.");
    }
    let reason = args
        .get("reason")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let notify_all = args
        .get("notifyAll")
        .and_then(Value::as_bool)
        .unwrap_or(true);

    let store = Store::open()?;
    let swarm = store
        .get_swarm_by_companion_session(caller_session_id)?
        .or_else(|| store.get_swarm_by_session(caller_session_id).ok().flatten())
        .ok_or_else(|| anyhow!("Only the swarm's Companion Director can call `swarm_steer`."))?;

    let body = if notify_all && !raw_body.to_ascii_lowercase().contains("@all") {
        format!("@all {raw_body}")
    } else {
        raw_body.to_string()
    };
    let meta = SwarmPostMeta {
        kind: "steer".into(),
        summary: reason,
        ..Default::default()
    };
    let post = store.create_swarm_post(&swarm.id, "director", None, None, &body, Some(&meta))?;
    store.mark_swarm_companion_read(&swarm.id, post.id)?;
    let mut updated_swarm = swarm;
    let mut scheduled_followup = false;
    if updated_swarm.status == "running" && !updated_swarm.checkin_paused {
        let now = now_ms();
        let interval = updated_swarm
            .checkin_interval_ms
            .unwrap_or(DEFAULT_CHECKIN_INTERVAL_MS);
        let followup_at = now.saturating_add(POST_STEER_FOLLOWUP_MS.min(interval));
        if store
            .pull_swarm_checkin_earlier(&updated_swarm.id, interval, followup_at)
            .unwrap_or(false)
        {
            scheduled_followup = true;
            if let Ok(fresh) = require_swarm(&store, &updated_swarm.id) {
                updated_swarm = fresh;
            }
        }
    }
    emit_swarm_updated(chat, &updated_swarm);
    coordinator.notify();
    let checkin_note = if scheduled_followup {
        " Follow-up check-in scheduled in 10m."
    } else if updated_swarm.status == "running" && !updated_swarm.checkin_paused {
        " An earlier check-in is already scheduled."
    } else {
        ""
    };
    Ok(format!(
        "Posted [STEER] directive #{} to swarm `{}` ({}).{checkin_note}",
        post.id, updated_swarm.title, updated_swarm.id
    ))
}

fn pull_checkin_for_signal(store: &Store, swarm: StoredSwarm, signal: &str) -> StoredSwarm {
    if swarm.status != "running" || swarm.checkin_paused {
        return swarm;
    }
    let (delay_ms, cooldown_ms) = if signal == "breakthrough" {
        (FRONTIER_WAKE_DELAY_MS, FRONTIER_WAKE_COOLDOWN_MS)
    } else {
        (BLOCKER_WAKE_DELAY_MS, BLOCKER_WAKE_COOLDOWN_MS)
    };
    let earliest = swarm
        .last_checkin_at
        .map(|last| last.saturating_add(cooldown_ms))
        .unwrap_or(0);
    let desired = now_ms().saturating_add(delay_ms).max(earliest);
    let interval = swarm
        .checkin_interval_ms
        .unwrap_or(DEFAULT_CHECKIN_INTERVAL_MS);
    if store
        .pull_swarm_checkin_earlier(&swarm.id, interval, desired)
        .unwrap_or(false)
    {
        if let Ok(fresh) = require_swarm(store, &swarm.id) {
            return fresh;
        }
    }
    swarm
}

pub(crate) fn provider_of(member: &StoredSwarmMember) -> SwarmProvider {
    SwarmProvider {
        harness: member.harness.clone(),
        profile: member.profile_id.clone(),
    }
}

fn provider_name(harness_id: &str) -> String {
    harness::chat_harness(harness_id)
        .map(|harness| harness.name().to_string())
        .unwrap_or_else(|| harness_id.to_string())
}

fn usage_reset(store: &Store, provider: &SwarmProvider, now: i64) -> Result<Option<i64>> {
    Ok(store
        .usage_limit(&provider.harness, provider.profile.as_deref())?
        .map(|limit| limit.reset_at)
        .filter(|&reset_at| reset_at > now))
}

pub(crate) struct MemberFailure {
    pub cause: Option<FailureCause>,
    pub message: String,
    pub failed_at: i64,
    pub streak_at: i64,
    pub resets_at: Option<i64>,
}

impl MemberFailure {
    fn holds(&self, now: i64) -> bool {
        self.resets_at.is_some() || now.saturating_sub(self.failed_at) < FAILING_RETRY_MS
    }
}

pub(crate) fn member_failure(
    store: &Store,
    member: &StoredSwarmMember,
    now: i64,
) -> Result<Option<MemberFailure>> {
    let changed_at = store
        .list_swarm_notices(&member.swarm_id, "model_swap", Some(&member.id))?
        .last()
        .map_or(0, |post| post.created_at);
    let turns = store.recent_chat_turns(&member.session_id, 2)?;
    let failed = |index: usize| {
        turns.get(index).is_some_and(|turn| {
            turn.created_at > changed_at
                && turn.state == "failed"
                && !turn
                    .error_kind
                    .as_deref()
                    .is_some_and(|kind| ORX_RESTART_FAILURES.contains(&kind))
        })
    };
    if !failed(0) {
        return Ok(None);
    }
    let latest = &turns[0];
    let message = latest.error_message.clone().unwrap_or_default();
    let cause = harness::failure_cause(latest.error_kind.as_deref().unwrap_or_default(), &message);
    let resets_at = usage_reset(store, &provider_of(member), now)?;
    let streak_at = if failed(1) {
        turns[1].created_at
    } else if cause == Some(FailureCause::UsageLimit) && resets_at.is_some() {
        latest.created_at
    } else {
        return Ok(None);
    };
    Ok(Some(MemberFailure {
        cause,
        message,
        failed_at: latest.updated_at,
        streak_at,
        resets_at,
    }))
}

fn minutes_until(at: i64, now: i64) -> i64 {
    (at.saturating_sub(now) + 59_999) / 60_000
}

fn failure_reason(member: &StoredSwarmMember, failure: &MemberFailure) -> String {
    let agent = provider_name(&member.harness);
    match failure.cause {
        Some(FailureCause::SignIn) => format!("its {agent} sign-in failed"),
        Some(FailureCause::UsageLimit) => format!("{agent} is out of usage"),
        Some(FailureCause::Credits) => format!("its {agent} account is out of credits"),
        Some(FailureCause::ModelUnavailable) => {
            format!("its model `{}` isn't available", member.model)
        }
        Some(FailureCause::ContextFull) => "its context is full".to_string(),
        Some(FailureCause::Overloaded) => format!("{agent} is overloaded or rate-limiting it"),
        Some(FailureCause::Network) => format!("it can't reach {agent}"),
        None => "its last two turns failed".to_string(),
    }
}

fn post_failing_notice(
    store: &Store,
    swarm: &StoredSwarm,
    member: &StoredSwarmMember,
    failure: &MemberFailure,
    now: i64,
) -> Result<bool> {
    let notified = store
        .list_swarm_notices(&swarm.id, "agent_failing", Some(&member.id))?
        .last()
        .is_some_and(|post| post.created_at > failure.streak_at);
    if notified {
        return Ok(false);
    }
    let why = failure_reason(member, failure);
    let error = failure
        .message
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("no error message")
        .chars()
        .take(200)
        .collect::<String>();
    let retry = match failure.resets_at {
        Some(reset_at) => format!(
            "orx wakes it again when the usage limit resets in {} min.",
            minutes_until(reset_at, now)
        ),
        None => format!("orx tries it again in {} min.", FAILING_RETRY_MS / 60_000),
    };
    let next = if swarm.config.allow_model_swap {
        "The Director can move it to another of the swarm's providers."
    } else {
        "Switch its model from the swarm's agent list, or fix the account."
    };
    let body = format!(
        "@{} stopped working: {why}. {retry} {next}\nLast error: {error}",
        member.name
    );
    let meta = SwarmPostMeta {
        kind: "agent_failing".into(),
        owner_member_id: Some(member.id.clone()),
        owner_name: Some(member.name.clone()),
        signal: Some("blocker".into()),
        provider: Some(provider_of(member)),
        resets_at: failure.resets_at,
        ..Default::default()
    };
    store.create_swarm_post(&swarm.id, "system", None, None, &body, Some(&meta))?;
    pull_checkin_for_signal(store, swarm.clone(), "blocker");
    Ok(true)
}

fn post_provider_back_notices(store: &Store, swarm: &StoredSwarm, now: i64) -> Result<bool> {
    let mut left: HashMap<SwarmProvider, (i64, Option<i64>)> = HashMap::new();
    for post in store.list_swarm_notices(&swarm.id, "model_swap", None)? {
        if let Some(meta) = post.meta {
            if let Some(provider) = meta.provider {
                left.insert(provider, (post.created_at, meta.resets_at));
            }
        }
    }
    if left.is_empty() {
        return Ok(false);
    }
    let backs = store.list_swarm_notices(&swarm.id, "provider_back", None)?;
    let mut posted = false;
    for (provider, (left_at, resets_at)) in left {
        let told = backs.iter().any(|post| {
            post.created_at > left_at
                && post.meta.as_ref().and_then(|meta| meta.provider.as_ref()) == Some(&provider)
        });
        if told || usage_reset(store, &provider, now)?.is_some() {
            continue;
        }
        let reset = resets_at.is_some_and(|reset_at| reset_at <= now);
        if !reset && !store.provider_served_turn_since(&provider, left_at)? {
            continue;
        }
        let body = format!(
            "{} is working again. The Director can move agents that left it back with `swarm_swap_model`.",
            provider_name(&provider.harness)
        );
        let meta = SwarmPostMeta {
            kind: "provider_back".into(),
            signal: Some("director".into()),
            provider: Some(provider),
            ..Default::default()
        };
        store.create_swarm_post(&swarm.id, "system", None, None, &body, Some(&meta))?;
        pull_checkin_for_signal(store, swarm.clone(), "blocker");
        posted = true;
    }
    Ok(posted)
}

pub(crate) struct SwarmSpend {
    pub agents_usd: Option<f64>,
    pub compute_usd: f64,
}

pub(crate) async fn subscription_accounts(chat: &ChatHost) -> Option<HashSet<SwarmProvider>> {
    let cache = chat.harnesses.lock().await;
    let (_, payload) = cache.as_ref()?;
    let entries = payload["harnesses"].as_array()?;
    if entries
        .iter()
        .any(|entry| entry["catalogPending"].as_bool() == Some(true))
    {
        return None;
    }
    Some(
        entries
            .iter()
            .filter(|entry| entry["authMethod"] == "oauth")
            .filter_map(|entry| {
                Some(SwarmProvider {
                    harness: entry["id"].as_str()?.to_string(),
                    profile: entry["profile"]["id"].as_str().map(str::to_string),
                })
            })
            .collect(),
    )
}

fn swarm_sessions(store: &Store, swarm: &StoredSwarm) -> Result<Vec<String>> {
    let mut sessions = Vec::new();
    let mut seen = HashSet::new();
    let mut queue: std::collections::VecDeque<String> = store
        .list_swarm_members(&swarm.id)?
        .into_iter()
        .map(|member| member.session_id)
        .chain(swarm.companion_session_id.clone())
        .collect();
    while let Some(session) = queue.pop_front() {
        if !seen.insert(session.clone()) {
            continue;
        }
        for child in store.chat_delegates_of(&session)? {
            if !seen.contains(&child) {
                queue.push_back(child);
            }
        }
        sessions.push(session);
    }
    Ok(sessions)
}

pub(crate) fn swarm_spend(
    store: &Store,
    swarm: &StoredSwarm,
    subscriptions: Option<&HashSet<SwarmProvider>>,
    now: i64,
) -> Result<SwarmSpend> {
    let (mut agents, mut compute) = (0u64, 0u64);
    for session in &swarm_sessions(store, swarm)? {
        if let Some(subscriptions) = subscriptions {
            for (provider, cost) in store.swarm_chat_costs(session, swarm.started_at)? {
                if cost.currency == "USD" && !subscriptions.contains(&provider) {
                    agents += cost.micros;
                }
            }
        }
        compute += crate::local::spend::compute_cost_usd(store, session, swarm.started_at, now)?;
    }
    Ok(SwarmSpend {
        agents_usd: subscriptions.map(|_| agents as f64 / 1e6),
        compute_usd: compute as f64 / 1e6,
    })
}

async fn cancel_metered_runs(swarm: &StoredSwarm, reason: &str) -> Result<()> {
    let mut active = Vec::new();
    {
        let store = Store::open()?;
        for session in swarm_sessions(&store, swarm)? {
            let billed = store.billed_runs(
                &crate::local::spend::BILLED,
                swarm.started_at,
                Some(&session),
            )?;
            let ours = billed
                .into_iter()
                .filter(|run| !run.finished && run.created_at >= swarm.started_at);
            for run in ours {
                if let Some(run) = store.get_run(&run.id)? {
                    active.push((session.clone(), run));
                }
            }
        }
    }

    let stop = crate::store::StopContext {
        reason: Some(reason.to_string()),
        ..crate::store::StopContext::by(crate::store::StopBy::User)
    };
    let cancel_reason = format!("Cancel requested because the swarm stopped: {reason}");
    let mut cancelled = Vec::new();
    let mut failures = Vec::new();
    for (session, run) in active {
        match crate::commands::up::api_v2::cancel_run(&run, &cancel_reason, Some(&stop)).await {
            Ok(()) => cancelled.push((session, run.id)),
            Err(error) => failures.push(format!("{}: {error:#}", run.id)),
        }
    }

    let store = Store::open()?;
    for (session, run_id) in &cancelled {
        store.dismiss_run_notices(run_id, session, now_ms())?;
    }
    if !failures.is_empty() {
        bail!("could not cancel {}", failures.join("; "));
    }
    Ok(())
}

pub enum SwapBy<'a> {
    Director { reason: &'a str },
    User,
}

const SWITCH_TURN_PREFIX: &str = "swarm-switch-";

pub async fn switch_member_agent(
    chat: &Arc<ChatHost>,
    coordinator: &SwarmCoordinatorHandle,
    swarm_id: &str,
    member_id: &str,
    mut agent: StoredAgentSelection,
    by: SwapBy<'_>,
) -> Result<bool> {
    let store = Store::open()?;
    let swarm = require_swarm(&store, swarm_id)?;
    let member = store
        .list_swarm_members(swarm_id)?
        .into_iter()
        .find(|member| member.id == member_id)
        .ok_or_else(|| anyhow!("This agent is no longer in the swarm."))?;
    let model = agent
        .model
        .clone()
        .ok_or_else(|| anyhow!("Choose a model for @{}.", member.name))?;
    if agent.reasoning_level.is_none() {
        agent.reasoning_level = default_swarm_effort(&model);
    }

    let mut replaced = false;
    for row in store.list_queued_chat_messages_for_session(&member.session_id)? {
        if row.client_turn_id.starts_with(SWITCH_TURN_PREFIX) {
            replaced |= chat.cancel_queued(&member.session_id, &row.id)?;
        }
    }
    let same_provider = agent.harness == member.harness && agent.profile == member.profile_id;
    if same_provider && model == member.model && agent.reasoning_level == member.reasoning_level {
        if replaced {
            emit_swarm_updated(chat, &swarm);
        }
        return Ok(false);
    }

    let now = now_ms();
    let failure = member_failure(&store, &member, now)?;
    let waits = !same_provider && chat.is_busy(&member.session_id).await;
    let describe = |harness: &str, model: &str, effort: Option<&str>| {
        let agent = provider_name(harness);
        match effort {
            Some(effort) => format!("{agent} `{model}` ({effort} effort)"),
            None => format!("{agent} `{model}`"),
        }
    };
    let from = describe(
        &member.harness,
        &member.model,
        member.reasoning_level.as_deref(),
    );
    let to = describe(&agent.harness, &model, agent.reasoning_level.as_deref());
    let when = if waits { " after its current turn" } else { "" };
    let (body, told) = match by {
        SwapBy::Director { reason } => (
            format!(
                "The Director moved @{} from {from} to {to}{when}: {reason}",
                member.name
            ),
            format!("The Director moved you from {from} to {to}: {reason}"),
        ),
        SwapBy::User => (
            format!(
                "The user switched @{} from {from} to {to}{when}.",
                member.name
            ),
            format!("The user switched you from {from} to {to}."),
        ),
    };

    if same_provider {
        let session = store
            .get_chat_session(&member.session_id)?
            .ok_or_else(|| anyhow!("@{}'s chat no longer exists.", member.name))?;
        store.set_chat_session_recovery_settings(
            &session.id,
            Some(&model),
            session.service_tier.as_deref(),
            session.permission_mode.as_deref(),
            None,
            agent.reasoning_level.as_deref(),
        )?;
        chat.emit_session(store.get_chat_session(&session.id)?)
            .await;
    } else {
        agent.permission_mode = swarm_permission_mode(&agent.harness);
        let display = OrxDisplay {
            text: told.clone(),
            source: OrxSource {
                kind: OrxKind::Message,
                from: Some(swarm.session_id.clone()),
                status: None,
                post_ids: Vec::new(),
            },
        };
        chat.take_over(
            &member.session_id,
            agent,
            format!(
                "{ORX_MESSAGE_PREFIX}{told} Catch up with `swarm_read` and continue your lane."
            ),
            TurnOverrides::default(),
            Vec::new(),
            Vec::new(),
            Some(format!("{SWITCH_TURN_PREFIX}{}", uuid::Uuid::new_v4())),
            Some(display),
            false,
        )
        .await?;
    }

    let left_failing = failure.is_some() && !same_provider;
    let meta = SwarmPostMeta {
        kind: "model_swap".into(),
        owner_member_id: Some(member.id.clone()),
        owner_name: Some(member.name.clone()),
        provider: left_failing.then(|| provider_of(&member)),
        resets_at: failure.and_then(|failure| failure.resets_at),
        ..Default::default()
    };
    let post = store.create_swarm_post(swarm_id, "system", None, None, &body, Some(&meta))?;
    if !same_provider {
        store.mark_member_woken(&member.id, post.id)?;
    }
    emit_swarm_updated(chat, &swarm);
    coordinator.notify();
    Ok(waits)
}

pub(crate) fn swarm_providers(
    swarm: &StoredSwarm,
    members: &[StoredSwarmMember],
) -> HashSet<SwarmProvider> {
    swarm
        .config
        .agents
        .iter()
        .map(|agent| SwarmProvider {
            harness: agent.harness.clone(),
            profile: agent.profile_id.clone(),
        })
        .chain(members.iter().map(provider_of))
        .collect()
}

pub(crate) fn check_director_swap(
    caller_session_id: &str,
    member_name: &str,
    target: &SwarmProvider,
) -> Result<(StoredSwarm, StoredSwarmMember)> {
    let store = Store::open()?;
    let swarm = store
        .get_swarm_by_companion_session(caller_session_id)?
        .or_else(|| store.get_swarm_by_session(caller_session_id).ok().flatten())
        .ok_or_else(|| anyhow!("Only the swarm's Director can call `swarm_swap_model`."))?;
    if !swarm.config.allow_model_swap {
        bail!(
            "Model swaps are off for this swarm. Reassign @{}'s lanes with `swarm_steer`, or ask the user to switch its model from the swarm's agent list.",
            member_name.trim_start_matches('@')
        );
    }
    let members = store.list_swarm_members(&swarm.id)?;
    let handle = member_name.trim().trim_start_matches('@');
    let member = members
        .iter()
        .find(|member| member.name.eq_ignore_ascii_case(handle))
        .cloned()
        .ok_or_else(|| {
            anyhow!("No agent named @{handle} in this swarm. Call `swarm_who` for the roster.")
        })?;
    let now = now_ms();
    let failing = member_failure(&store, &member, now)?.is_some();
    let left_failing_provider = store
        .list_swarm_notices(&swarm.id, "model_swap", Some(&member.id))?
        .iter()
        .any(|post| {
            post.meta
                .as_ref()
                .is_some_and(|meta| meta.provider.is_some())
        });
    if !failing && !left_failing_provider {
        bail!(
            "@{} is working on its own model. Swap only agents whose provider failed, or ones moved off a failing provider.",
            member.name
        );
    }
    let providers = swarm_providers(&swarm, &members);
    if !providers.contains(target) {
        let names: Vec<String> = providers
            .iter()
            .map(|provider| provider_name(&provider.harness))
            .collect();
        bail!(
            "{} isn't one of this swarm's providers. Pick a model on {}.",
            provider_name(&target.harness),
            names.join(", ")
        );
    }
    if let Some(reset_at) = usage_reset(&store, target, now)? {
        bail!(
            "{} is out of usage for another {} min. Pick another provider.",
            provider_name(&target.harness),
            minutes_until(reset_at, now)
        );
    }
    if let Some(peer) = members.iter().find(|peer| {
        peer.id != member.id
            && provider_of(peer) == *target
            && member_failure(&store, peer, now).ok().flatten().is_some()
    }) {
        bail!(
            "{} is failing @{} too. Pick another provider.",
            provider_name(&target.harness),
            peer.name
        );
    }
    Ok((swarm, member))
}

pub async fn post_as_user(
    chat: &ChatHost,
    coordinator: &SwarmCoordinatorHandle,
    swarm_id: &str,
    body: &str,
    reply_to: Option<i64>,
) -> Result<StoredSwarmPost> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        bail!("Message cannot be empty.");
    }
    if trimmed.chars().count() > MAX_POST_BODY_CHARS {
        bail!("Message exceeds {MAX_POST_BODY_CHARS} characters.");
    }
    let store = Store::open()?;
    let swarm = require_swarm(&store, swarm_id)?;
    if let Some(target) = reply_to {
        if store.get_swarm_post(swarm_id, target)?.is_none() {
            bail!("Post #{target} was not found in this swarm.");
        }
    }
    let post = store.create_swarm_post(swarm_id, "user", None, reply_to, trimmed, None)?;
    emit_swarm_updated(chat, &swarm);
    coordinator.notify();
    Ok(post)
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwarmLimitChange {
    #[serde(default)]
    pub extend_ms: Option<i64>,
    #[serde(default)]
    pub clear_time_limit: bool,
    #[serde(default)]
    pub spend_limit_usd: Option<f64>,
    #[serde(default)]
    pub clear_spend_limit: bool,
    #[serde(default)]
    pub compute_spend_limit_usd: Option<f64>,
    #[serde(default)]
    pub clear_compute_spend_limit: bool,
}

pub(crate) const ARCHIVED_REASON: &str = "Swarm archived.";

pub async fn control_swarm(
    chat: &Arc<ChatHost>,
    coordinator: &SwarmCoordinatorHandle,
    swarm_id: &str,
    action: &str,
    reason: Option<&str>,
    limits: &SwarmLimitChange,
) -> Result<StoredSwarm> {
    let _dispatch_guard = swarm_dispatch_lock().lock().await;
    control_swarm_inner(chat, coordinator, swarm_id, action, reason, limits, None).await
}

async fn control_swarm_inner(
    chat: &Arc<ChatHost>,
    coordinator: &SwarmCoordinatorHandle,
    swarm_id: &str,
    action: &str,
    reason: Option<&str>,
    limits: &SwarmLimitChange,
    limit_reached: Option<&str>,
) -> Result<StoredSwarm> {
    let SwarmLimitChange {
        extend_ms,
        clear_time_limit,
        ..
    } = *limits;
    let store = Store::open()?;
    let swarm = require_swarm(&store, swarm_id)?;
    let members = store.list_swarm_members(swarm_id)?;
    match action {
        "pause" => {
            let mut should_interrupt = false;
            if swarm.status == "running" {
                store.update_swarm_status(swarm_id, "paused", reason)?;
                let meta = SwarmPostMeta {
                    kind: "lifecycle".into(),
                    status: Some("paused".into()),
                    summary: Some(reason.unwrap_or("Swarm paused by operator.").into()),
                    ..Default::default()
                };
                store.create_swarm_post(
                    swarm_id,
                    "system",
                    None,
                    None,
                    reason.unwrap_or("Swarm paused."),
                    Some(&meta),
                )?;
                should_interrupt = true;
            }
            let updated = require_swarm(&store, swarm_id)?;
            drop(store);
            if should_interrupt {
                for m in &members {
                    let _ = chat.interrupt_and_hold(&m.session_id).await;
                }
            }
            emit_swarm_updated(chat, &updated);
            return Ok(updated);
        }
        "resume" => {
            if matches!(swarm.status.as_str(), "paused" | "stopped" | "completed") {
                let now = now_ms();
                let next_ends_at = if clear_time_limit {
                    Some(None)
                } else if let Some(extra) = extend_ms.filter(|&ms| ms > 0) {
                    Some(Some(now.saturating_add(extra)))
                } else if swarm.ends_at.is_some_and(|end| end <= now) {
                    Some(swarm.config.time_limit_ms.map(|ms| now.saturating_add(ms)))
                } else {
                    None
                };
                if let Some(ends_at) = next_ends_at {
                    store.update_swarm_ends_at(swarm_id, ends_at)?;
                }
                store.update_swarm_status(swarm_id, "running", None)?;
                if !swarm.checkin_paused {
                    let interval = swarm
                        .checkin_interval_ms
                        .unwrap_or(DEFAULT_CHECKIN_INTERVAL_MS);
                    let _ = store.update_swarm_checkin(
                        swarm_id,
                        Some(interval),
                        false,
                        Some(now.saturating_add(interval)),
                        None,
                    );
                }
                let resume_note = if clear_time_limit {
                    "Swarm resumed (no time limit).".to_string()
                } else if let Some(extra) = extend_ms.filter(|&ms| ms > 0) {
                    format!("Swarm resumed (+{}).", format_duration_ms(extra))
                } else {
                    "Swarm resumed.".to_string()
                };
                let meta = SwarmPostMeta {
                    kind: "lifecycle".into(),
                    status: Some("running".into()),
                    summary: Some(resume_note.clone()),
                    ..Default::default()
                };
                store.create_swarm_post(
                    swarm_id,
                    "system",
                    None,
                    None,
                    &resume_note,
                    Some(&meta),
                )?;
                coordinator.notify();
            }
        }
        "limits" => apply_limit_change(&store, swarm_id, &swarm, limits)?,
        "stop" | "complete" => {
            let next_status = if action == "complete" {
                "completed"
            } else {
                "stopped"
            };
            let mut should_interrupt = false;
            let mut completed_msg: Option<String> = None;
            if matches!(swarm.status.as_str(), "running" | "paused") {
                let msg = reason.unwrap_or(if action == "complete" {
                    "Swarm completed."
                } else {
                    "Swarm stopped by operator."
                });
                store.update_swarm_status(swarm_id, next_status, Some(msg))?;
                crate::telemetry::capture_swarm_ended(
                    limit_reached.unwrap_or(if reason == Some(ARCHIVED_REASON) {
                        "archived"
                    } else {
                        "stopped"
                    }),
                    now_ms().saturating_sub(swarm.started_at),
                    members.len(),
                );
                let meta = SwarmPostMeta {
                    kind: "lifecycle".into(),
                    status: Some(next_status.into()),
                    summary: Some(msg.into()),
                    ..Default::default()
                };
                store.create_swarm_post(swarm_id, "system", None, None, msg, Some(&meta))?;
                should_interrupt = true;
                if action == "complete" {
                    completed_msg = Some(msg.to_string());
                }
            }
            let member_ids: Vec<String> = members.iter().map(|m| m.id.clone()).collect();
            forget_swarm_runtime(swarm_id, &member_ids);
            let updated = require_swarm(&store, swarm_id)?;
            drop(store);
            if should_interrupt {
                for m in &members {
                    let _ = chat.interrupt_and_hold(&m.session_id).await;
                }
            }
            emit_swarm_updated(chat, &updated);
            if let Some(reason_msg) = completed_msg {
                if let Err(err) =
                    trigger_companion_checkin(chat, swarm_id, true, Some(&reason_msg)).await
                {
                    eprintln!("orx swarm: final director wrap-up failed for {swarm_id}: {err}");
                }
            }
            return Ok(updated);
        }
        other => bail!("Unknown swarm control action `{other}`."),
    }
    let updated = require_swarm(&store, swarm_id)?;
    emit_swarm_updated(chat, &updated);
    Ok(updated)
}

fn apply_limit_change(
    store: &Store,
    swarm_id: &str,
    swarm: &StoredSwarm,
    limits: &SwarmLimitChange,
) -> Result<()> {
    let mut notes = Vec::new();

    if limits.clear_time_limit || limits.extend_ms.is_some() {
        if !matches!(swarm.status.as_str(), "running" | "paused") {
            bail!("This swarm has ended. Resume it to give it more time.");
        }
        if limits.clear_time_limit {
            store.update_swarm_ends_at(swarm_id, None)?;
            notes.push("Time limit removed; the swarm runs until stopped.".to_string());
        } else if let Some(extra) = limits.extend_ms.filter(|&ms| ms > 0) {
            let now = now_ms();
            let base = swarm.ends_at.unwrap_or(now).max(now);
            let ends_at = base.saturating_add(extra);
            store.update_swarm_ends_at(swarm_id, Some(ends_at))?;
            notes.push(format!(
                "Time limit extended by {}.",
                format_duration_ms(extra)
            ));
        } else {
            bail!("Add a positive amount of time.");
        }
    }

    let mut config = swarm.config.clone();
    for (what, clear, requested, limit) in [
        (
            "Agent",
            limits.clear_spend_limit,
            limits.spend_limit_usd,
            &mut config.spend_limit_usd,
        ),
        (
            "Compute",
            limits.clear_compute_spend_limit,
            limits.compute_spend_limit_usd,
            &mut config.compute_spend_limit_usd,
        ),
    ] {
        if !clear && requested.is_none() {
            continue;
        }
        *limit = if clear {
            None
        } else {
            match requested {
                Some(usd) if usd.is_finite() && usd > 0.0 => Some(usd),
                _ => bail!("Set the {} spend limit above $0.", what.to_lowercase()),
            }
        };
        notes.push(match *limit {
            Some(usd) => format!("{what} spend limit set to ${usd:.2}."),
            None => format!("{what} spend limit removed."),
        });
    }
    if config != swarm.config {
        store.update_swarm_config(swarm_id, &config)?;
    }

    if notes.is_empty() {
        bail!("No limit to change.");
    }
    let note = notes.join(" ");
    let meta = SwarmPostMeta {
        kind: "lifecycle".into(),
        status: Some(swarm.status.clone()),
        summary: Some(note.clone()),
        ..Default::default()
    };
    store.create_swarm_post(swarm_id, "system", None, None, &note, Some(&meta))?;
    Ok(())
}

fn format_duration_ms(ms: i64) -> String {
    let mins = (ms / 60_000).max(1);
    if mins >= 60 && mins % 60 == 0 {
        format!("{}h", mins / 60)
    } else {
        format!("{mins}m")
    }
}

pub async fn ensure_companion_session(
    chat: &Arc<ChatHost>,
    swarm_id: &str,
) -> Result<(StoredSwarm, String)> {
    let store = Store::open()?;
    let swarm = require_swarm(&store, swarm_id)?;
    if let Some(cid) = swarm.companion_session_id.clone() {
        if store.get_chat_session(&cid)?.is_some() {
            return Ok((swarm, cid));
        }
    }
    let members = store.list_swarm_members(swarm_id)?;
    let (harness, profile_id, model, reasoning_level) = if !members.is_empty() {
        let expanded: Vec<ExpandedAgent> = members
            .iter()
            .map(|m| ExpandedAgent {
                harness: m.harness.clone(),
                profile_id: m.profile_id.clone(),
                model: m.model.clone(),
                reasoning_level: m.reasoning_level.clone(),
            })
            .collect();
        let best = pick_companion_agent(&expanded);
        (
            best.harness.clone(),
            best.profile_id.clone(),
            best.model.clone(),
            best.reasoning_level
                .clone()
                .or_else(|| default_swarm_effort(&best.model)),
        )
    } else if let Some(root) = store.get_chat_session(&swarm.session_id)? {
        (
            root.harness,
            root.profile_id,
            root.model.unwrap_or_default(),
            root.reasoning_level,
        )
    } else {
        bail!("Cannot create Companion Director without an agent configuration.");
    };
    let now = now_ms();
    let companion = StoredChatSession {
        id: format!("chat_{}", uuid::Uuid::new_v4()),
        project_id: swarm.project_id.clone(),
        harness: harness.clone(),
        profile_id,
        native_session_id: None,
        native_fork_at: None,
        title: Some(format!("Director · {}", swarm.title)),
        title_source: Some("user".to_string()),
        model: (!model.is_empty()).then_some(model),
        service_tier: None,
        permission_mode: swarm_permission_mode(&harness),
        plan_mode: false,
        plan_reset_pending: false,
        reasoning_level,
        archived: false,
        context_usage_json: None,
        bootstrap_context: None,
        goal: Some(swarm.goal.clone()),
        active_leaf_id: None,
        side_parent_session_id: Some(swarm.session_id.clone()),
        side_parent_leaf_id: None,
        created_at: now,
        updated_at: now,
    };
    store.create_chat_session(&companion)?;
    store.set_swarm_companion_session(swarm_id, &companion.id)?;
    if swarm.checkin_interval_ms.is_none() {
        let interval = DEFAULT_CHECKIN_INTERVAL_MS;
        store.update_swarm_checkin(
            swarm_id,
            Some(interval),
            swarm.checkin_paused,
            Some(now.saturating_add(interval)),
            swarm.last_checkin_at,
        )?;
    }
    let cid = companion.id.clone();
    chat.emit_session(Some(companion)).await;
    let updated = require_swarm(&store, swarm_id)?;
    emit_swarm_updated(chat, &updated);
    Ok((updated, cid))
}

struct CheckinStats {
    running: usize,
    queued: usize,
    done: usize,
    total_posts: usize,
}

fn build_checkin_prompt(
    swarm: &StoredSwarm,
    stats: &CheckinStats,
    signal_notes: &[String],
    failing: &[String],
    manual: bool,
    completed_reason: Option<&str>,
) -> String {
    let CheckinStats {
        running,
        queued,
        done,
        total_posts,
    } = *stats;
    let now = now_ms();
    let elapsed_min = ((now - swarm.started_at).max(0) / 60_000).max(0);
    let remaining_str = swarm
        .ends_at
        .map(|end| format!("{} min remaining", ((end - now).max(0) / 60_000)))
        .unwrap_or_else(|| "no time limit".to_string());
    let cap_str = swarm
        .config
        .max_concurrent_runs
        .map(|cap| format!("{running}/{cap} running, {queued} queued"))
        .unwrap_or_else(|| format!("{running} running, {queued} queued"));
    let signals_block = if signal_notes.is_empty() {
        String::new()
    } else {
        format!(
            "\n\n**Signals since last check-in:**\n- {}",
            signal_notes.join("\n- ")
        )
    };
    if let Some(reason) = completed_reason {
        return format!(
            "{ORX_MESSAGE_PREFIX}**Swarm Final Wrap-up** ({reason})\n\
             - **Swarm:** {title} (`completed` · elapsed {elapsed_min}m)\n\
             - **Compute:** {cap_str} · {done} completed run(s) · {total_posts} board posts\n\
             - **Goal:** {goal}{signals_block}\n\n\
             **Your job this turn:**\n\
             1. Call `swarm_read` and `swarm_who` to read the final board updates and check whether any experiments are still finishing; verify headline metrics with `orx logs <run-id>`.\n\
             2. Do **not** call `swarm_steer` (the swarm has ended).\n\
             3. Run `orx milestone \"<final verified frontier>\"` if the verified frontier moved.\n\
             4. Write a **crisp, scannable Final Swarm Scorecard** (Markdown) for the user: best verified frontier vs baseline (with exact run IDs / commits / artifacts), top breakthroughs & ruled-out lanes, any runs still in flight, and your concrete recommendation for next steps (e.g. deploy, verify, or Resume with more time).",
            title = swarm.title,
            goal = swarm.goal,
        );
    }
    let failing_block = if failing.is_empty() {
        String::new()
    } else {
        let action = if swarm.config.allow_model_swap {
            format!("Before any other decision, move each to a working model with `swarm_swap_model`. {SWAP_RULES}")
        } else {
            "Model swaps are off for this swarm: move their lanes to working peers with `swarm_steer`, and tell the user which agents to switch from the swarm's agent list or which account to fix.".to_string()
        };
        format!(
            "\n\n**Agents not working:**\n- {}\n{action}",
            failing.join("\n- ")
        )
    };
    let trigger = if manual {
        "Manual check-in requested by the user."
    } else if !signal_notes.is_empty() {
        "Triggered by structured board signal(s) or post-steer follow-up."
    } else {
        "Scheduled periodic check-in."
    };
    format!(
        "{ORX_MESSAGE_PREFIX}**Swarm Director Check-in** ({trigger})\n\
         - **Swarm:** {title} (`{status}` · elapsed {elapsed_min}m · {remaining_str})\n\
         - **Compute:** {cap_str} · {done} completed run(s) · {total_posts} total board posts\n\
         - **Goal:** {goal}{signals_block}{failing_block}\n\n\
         **Your job this turn (act first, then report — do not ask permission for tactical steers):**\n\
         1. Call `swarm_read` (incremental since your last check-in) and `swarm_who` to inspect progress, frontier numbers, GPU queue depth, and idle or failing agents.\n\
         2. Audit for action triggers and **execute every clear fix right now**:\n\
            - **Surgical steer (`swarm_steer` with `notifyAll: false` + `@handles`):** Immediately unbench idle frontier models or idle builders (offline prep/smoke tests, error-slice diffs, paired strike teams) or fix a specific peer's lane/threshold without disturbing busy peers.\n\
            - **Board-wide steer (`swarm_steer` with `notifyAll: true`):** Close exhausted/noise-floor basins, fix broken shared gates or eval traps, promote a cross-lab verified breakthrough as the new base commit, open untouched high-leverage error buckets, or pivot into endgame stacking/souping/verification when the window is winding down. Calling `swarm_steer` automatically schedules a 10m follow-up check-in.\n\
            - **Cancel waste & use leverage:** Cancel provably doomed, missing-gate, or superseded runs (`orx exp cancel --run <run-id> --reason \"...\"`), delegate deep offline log/error-slice audits via `delegate` when helpful, and run `orx milestone \"<what changed>\"` whenever the verified frontier moves.{swap_block}\n\
            - **Hold steady only when healthy:** Skip steering only if compute and strong reasoning models are already productively allocated on clean, orthogonal, high-leverage lanes with no unpromoted wins.\n\
            - **Ask the user only for human-only calls:** Goal/metric changes, time/spend limit extensions, external data/credentials, or irreversible external actions — never ask whether to send an obvious tactical steer.\n\
         3. Reply with a **crisp, scannable Director Update** (Markdown): **Actions taken** (what you already executed, or why you held steady), verified frontier vs. baseline, key discoveries/closed lanes, and compute & roster health.",
        title = swarm.title,
        status = swarm.status,
        goal = swarm.goal,
        swap_block = if swarm.config.allow_model_swap && failing.is_empty() {
            format!("\n            - {SWAP_RULES}")
        } else {
            String::new()
        },
    )
}

pub(crate) const SWAP_RULES: &str = "**Swap a failing agent (`swarm_swap_model`):** when orx posts that an agent stopped working, move it to a model on another of this swarm's providers. Prefer models already on the roster. Move to the same tier or lower, never up: Opus may go to Sol or Luna, never to Astra. Spread failures downward, mostly onto the cheapest models: if 8 Claude agents fail, put 2 on Sol and 6 on Luna. When orx posts that a provider works again, decide whether to move its agents back.";

async fn trigger_companion_checkin(
    chat: &Arc<ChatHost>,
    swarm_id: &str,
    manual: bool,
    completed_reason: Option<&str>,
) -> Result<StoredSwarm> {
    let (swarm, companion_id) = ensure_companion_session(chat, swarm_id).await?;
    if !manual && completed_reason.is_none() && chat.is_busy(&companion_id).await {
        return Ok(swarm);
    }
    let now = now_ms();
    let (updated, running, queued, done, total_posts, signal_notes, failing) = {
        let store = Store::open()?;
        let members = store.list_swarm_members(swarm_id)?;
        let by_id: HashMap<&str, &StoredSwarmMember> =
            members.iter().map(|m| (m.id.as_str(), m)).collect();
        let (running, queued, done, _) = swarm_run_counts(&store, &swarm, &members)?;
        let all_posts = store.list_recent_swarm_posts(swarm_id, 5_000)?;
        let total_posts = all_posts.len();
        let signal_notes: Vec<String> = all_posts
            .iter()
            .filter(|p| p.id > swarm.companion_last_read_post_id)
            .filter_map(|p| {
                let sig = p.meta.as_ref().and_then(|m| m.signal.as_deref())?;
                let who = p
                    .author_member_id
                    .as_deref()
                    .and_then(|id| by_id.get(id))
                    .map(|m| format!("@{}", m.name))
                    .unwrap_or_else(|| {
                        if p.author_kind == "system" {
                            "orx"
                        } else {
                            "member"
                        }
                        .to_string()
                    });
                let first_line = p
                    .body
                    .lines()
                    .map(str::trim)
                    .find(|l| !l.is_empty())
                    .unwrap_or("")
                    .chars()
                    .take(140)
                    .collect::<String>();
                Some(format!(
                    "[{}] #{} ({who}): {first_line}",
                    sig.to_ascii_uppercase(),
                    p.id
                ))
            })
            .collect();
        let interval = swarm
            .checkin_interval_ms
            .unwrap_or(DEFAULT_CHECKIN_INTERVAL_MS);
        let next_at = if completed_reason.is_some() || swarm.checkin_paused {
            None
        } else {
            Some(now.saturating_add(interval))
        };
        store.update_swarm_checkin(
            swarm_id,
            Some(interval),
            swarm.checkin_paused,
            next_at,
            Some(now),
        )?;
        let updated = require_swarm(&store, swarm_id)?;
        let mut failing = Vec::new();
        for member in &members {
            if let Some(failure) = member_failure(&store, member, now)? {
                failing.push(format!(
                    "@{} on {} `{}`: {}",
                    member.name,
                    provider_name(&member.harness),
                    member.model,
                    failure_reason(member, &failure)
                ));
            }
        }
        (
            updated,
            running,
            queued,
            done,
            total_posts,
            signal_notes,
            failing,
        )
    };
    emit_swarm_updated(chat, &updated);

    let prompt = build_checkin_prompt(
        &updated,
        &CheckinStats {
            running,
            queued,
            done,
            total_posts,
        },
        &signal_notes,
        &failing,
        manual,
        completed_reason,
    );
    let display = OrxDisplay {
        text: if completed_reason.is_some() {
            "Director final wrap-up".to_string()
        } else if manual {
            "Director check-in (manual)".to_string()
        } else if !signal_notes.is_empty() {
            "Director check-in (signal)".to_string()
        } else {
            "Director check-in (scheduled)".to_string()
        },
        source: OrxSource {
            kind: OrxKind::Task,
            from: Some(updated.session_id.clone()),
            status: None,
            post_ids: Vec::new(),
        },
    };
    chat.send_message(
        &companion_id,
        prompt,
        TurnOverrides::default(),
        Vec::new(),
        Vec::new(),
        Some(format!("ct_swarm_checkin_{swarm_id}_{now}")),
        Some(display),
    )
    .await?;
    Ok(updated)
}

pub async fn control_swarm_checkin(
    chat: &Arc<ChatHost>,
    coordinator: &SwarmCoordinatorHandle,
    swarm_id: &str,
    action: &str,
    interval_ms: Option<i64>,
) -> Result<StoredSwarm> {
    let store = Store::open()?;
    let swarm = require_swarm(&store, swarm_id)?;
    let now = now_ms();
    let current_interval = swarm
        .checkin_interval_ms
        .unwrap_or(DEFAULT_CHECKIN_INTERVAL_MS);
    match action {
        "now" => return trigger_companion_checkin(chat, swarm_id, true, None).await,
        "ensure" => {
            let (updated, _) = ensure_companion_session(chat, swarm_id).await?;
            return Ok(updated);
        }
        "pause" => {
            store.update_swarm_checkin(swarm_id, Some(current_interval), true, None, None)?;
        }
        "resume" => {
            store.update_swarm_checkin(
                swarm_id,
                Some(current_interval),
                false,
                Some(now.saturating_add(current_interval)),
                None,
            )?;
            coordinator.notify();
        }
        "set_interval" => {
            let ms = interval_ms
                .ok_or_else(|| anyhow!("`intervalMs` is required for `set_interval`."))?
                .clamp(MIN_CHECKIN_INTERVAL_MS, MAX_CHECKIN_INTERVAL_MS);
            let next_at = if swarm.checkin_paused {
                None
            } else {
                Some(now.saturating_add(ms))
            };
            store.update_swarm_checkin(swarm_id, Some(ms), swarm.checkin_paused, next_at, None)?;
            coordinator.notify();
        }
        other => bail!("Unknown swarm check-in action `{other}`."),
    }
    let updated = require_swarm(&store, swarm_id)?;
    emit_swarm_updated(chat, &updated);
    Ok(updated)
}

pub async fn run_coordinator(
    chat: Arc<ChatHost>,
    coordinator: SwarmCoordinatorHandle,
    mut runs: broadcast::Receiver<crate::engine::bus::RunEvent>,
    data_dir_move_in_progress: Arc<AtomicBool>,
    data_dir_gate: Arc<Mutex<()>>,
) {
    let mut chats = chat.subscribe();
    let mut tick = tokio::time::interval(crate::config::paced(Duration::from_secs(5)));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _ = coordinator.wake.notified() => {},
            event = runs.recv() => match event {
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {},
                Err(broadcast::error::RecvError::Closed) => return,
            },
            event = chats.recv() => match event {
                Ok(("chat.busy", data)) if data["busy"] == false => {},
                Err(broadcast::error::RecvError::Lagged(_)) => {},
                Err(broadcast::error::RecvError::Closed) => return,
                _ => continue,
            },
            _ = tick.tick() => {},
        }
        if data_dir_move_in_progress.load(Ordering::SeqCst) {
            continue;
        }
        let _guard = data_dir_gate.lock().await;
        if data_dir_move_in_progress.load(Ordering::SeqCst) {
            continue;
        }
        if let Err(err) = coordinator_sweep(&chat, &coordinator).await {
            eprintln!("orx swarm: coordinator sweep failed: {err}");
        }
    }
}

pub(crate) async fn coordinator_sweep(
    chat: &Arc<ChatHost>,
    coordinator: &SwarmCoordinatorHandle,
) -> Result<()> {
    let _dispatch_guard = swarm_dispatch_lock().lock().await;
    let store = Store::open()?;
    let swarms = store.list_active_swarms()?;
    let now = now_ms();
    let subscriptions = subscription_accounts(chat).await;
    for swarm in swarms {
        if let Some(ends_at) = swarm.ends_at {
            if now >= ends_at {
                if let Err(error) = control_swarm_inner(
                    chat,
                    coordinator,
                    &swarm.id,
                    "complete",
                    Some("Time limit reached."),
                    &SwarmLimitChange::default(),
                    Some("time_limit"),
                )
                .await
                {
                    eprintln!(
                        "orx up: swarm {}: could not stop at its time limit: {error:#}",
                        swarm.id
                    );
                }
                continue;
            }
        }
        let limits = [
            ("Agent", swarm.config.spend_limit_usd),
            ("Compute", swarm.config.compute_spend_limit_usd),
        ];
        if limits.iter().any(|(_, limit)| limit.is_some()) {
            let spend = match swarm_spend(&store, &swarm, subscriptions.as_ref(), now) {
                Ok(spend) => spend,
                Err(error) => {
                    eprintln!(
                        "orx up: swarm {}: holding new work, its spend can't be read: {error:#}",
                        swarm.id
                    );
                    continue;
                }
            };
            let reached: Vec<(&str, String)> = limits
                .into_iter()
                .zip([spend.agents_usd, Some(spend.compute_usd)])
                .filter_map(|((what, limit), spent)| {
                    let spent = spent?;
                    let limit = limit.filter(|limit| spent >= *limit)?;
                    Some((
                        what,
                        format!("{what} spend limit reached (${spent:.2} / ${limit:.2})."),
                    ))
                })
                .collect();
            if !reached.is_empty() {
                let reason = reached
                    .iter()
                    .map(|(_, reason)| reason.as_str())
                    .collect::<Vec<_>>()
                    .join(" ");
                let compute_reason = reached
                    .iter()
                    .find(|(what, _)| *what == "Compute")
                    .map(|(_, reason)| reason);
                if let Err(error) = control_swarm_inner(
                    chat,
                    coordinator,
                    &swarm.id,
                    "complete",
                    Some(&reason),
                    &SwarmLimitChange::default(),
                    Some("spend_limit"),
                )
                .await
                {
                    eprintln!(
                        "orx up: swarm {}: could not stop at its limit ({reason}): {error:#}",
                        swarm.id
                    );
                } else if let Some(compute_reason) = compute_reason {
                    if let Err(error) = cancel_metered_runs(&swarm, compute_reason).await {
                        eprintln!(
                            "orx up: swarm {}: stopped at its compute limit, but its runs on metered backends keep running: {error:#}",
                            swarm.id
                        );
                    }
                }
                continue;
            }
        }

        let members = store.list_swarm_members(&swarm.id)?;
        if members.is_empty() {
            continue;
        }

        if swarm.config.auto_post_runs {
            if let Err(err) = sync_swarm_run_cards(&store, chat, &swarm, &members, false) {
                eprintln!("orx swarm: run card sync for {}: {err}", swarm.id);
            }
        }

        if !swarm.checkin_paused {
            if let Some(next_at) = swarm.next_checkin_at {
                if now >= next_at {
                    if let Err(err) = trigger_companion_checkin(chat, &swarm.id, false, None).await
                    {
                        eprintln!(
                            "orx swarm: director check-in failed for {}: {err}",
                            swarm.id
                        );
                    }
                }
            }
        }

        let members = store.list_swarm_members(&swarm.id)?;
        let mut noticed = false;
        let mut held: HashSet<String> = HashSet::new();
        for member in &members {
            let posted = member_failure(&store, member, now).and_then(|failure| match failure {
                Some(failure) => {
                    if failure.holds(now) {
                        held.insert(member.session_id.clone());
                    }
                    post_failing_notice(&store, &swarm, member, &failure, now)
                }
                None => Ok(false),
            });
            match posted {
                Ok(posted) => noticed |= posted,
                Err(err) => eprintln!("orx swarm: failing notice for @{}: {err}", member.name),
            }
        }
        match post_provider_back_notices(&store, &swarm, now) {
            Ok(posted) => noticed |= posted,
            Err(err) => eprintln!("orx swarm: provider notices for {}: {err}", swarm.id),
        }
        if noticed {
            emit_swarm_updated(chat, &require_swarm(&store, &swarm.id)?);
        }

        let by_id: HashMap<&str, &StoredSwarmMember> =
            members.iter().map(|m| (m.id.as_str(), m)).collect();
        let mut busy_sessions: HashSet<String> = HashSet::new();
        let mut woken_member_ids: HashSet<String> = HashSet::new();
        for member in &members {
            if chat.is_busy(&member.session_id).await {
                busy_sessions.insert(member.session_id.clone());
                continue;
            }
            if held.contains(&member.session_id) {
                continue;
            }
            let pending = store.pending_member_mentions(&swarm.id, member)?;
            if pending.is_empty() {
                continue;
            }
            let highest_id = pending.last().unwrap().id;
            let formatted: Vec<String> = pending
                .iter()
                .map(|p| format_post_for_agent(p, &by_id))
                .collect();
            let wake_text = format!(
                "{ORX_MESSAGE_PREFIX}Swarm board update for @{} ({} new mention{}):\n\n{}\n\n\
                 Call `swarm_read` if you want surrounding context, complete one concrete step, post a brief update with `swarm_post`/`swarm_reply`, and end your turn.",
                member.name,
                pending.len(),
                if pending.len() == 1 { "" } else { "s" },
                formatted.join("\n\n")
            );
            let post_ids: Vec<i64> = pending.iter().map(|p| p.id).collect();
            let display = OrxDisplay {
                text: formatted.join("\n\n"),
                source: OrxSource {
                    kind: OrxKind::Message,
                    from: Some(swarm.session_id.clone()),
                    status: None,
                    post_ids,
                },
            };
            match chat
                .send_message(
                    &member.session_id,
                    wake_text,
                    TurnOverrides::default(),
                    Vec::new(),
                    Vec::new(),
                    Some(format!("ct_swarm_wake_{}_{highest_id}", member.id)),
                    Some(display),
                )
                .await
            {
                Ok(_) => {
                    store.mark_member_woken(&member.id, highest_id)?;
                    woken_member_ids.insert(member.id.clone());
                }
                Err(err) => {
                    eprintln!(
                        "orx swarm: could not wake @{} ({}): {err}",
                        member.name, member.session_id
                    );
                }
            }
        }

        let enough_time_left = swarm
            .ends_at
            .is_none_or(|end| end.saturating_sub(now) >= HEADROOM_END_BUFFER_MS);
        let past_grace = now.saturating_sub(swarm.started_at) >= HEADROOM_DISPATCH_GRACE_MS;
        if let Ok((running, queued, _done, active_by_session)) =
            swarm_run_counts(&store, &swarm, &members)
        {
            let busy_refs: HashSet<&str> = busy_sessions.iter().map(String::as_str).collect();
            let unwakeable: HashSet<&str> = busy_refs
                .iter()
                .copied()
                .chain(held.iter().map(String::as_str))
                .collect();
            {
                let mut state = headroom_state()
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                for m in &members {
                    let active = active_by_session
                        .get(m.session_id.as_str())
                        .copied()
                        .unwrap_or(0);
                    let is_busy = busy_sessions.contains(&m.session_id);
                    if is_busy || woken_member_ids.contains(&m.id) || active > 0 {
                        state.member_last_activity.insert(m.id.clone(), now);
                    }
                    if !is_busy || active > 0 {
                        state.in_flight_launchers.remove(&m.id);
                    } else if let Some(&claimed_at) = state.in_flight_launchers.get(&m.id) {
                        if now.saturating_sub(claimed_at) >= HEADROOM_LAUNCH_CLAIM_TTL_MS {
                            state.in_flight_launchers.remove(&m.id);
                        }
                    }
                }
            }

            if let Some(cap) = swarm.config.max_concurrent_runs.filter(|&c| c > 0) {
                if past_grace && enough_time_left {
                    let cap_u = cap as usize;
                    let target = cap_u + 1;
                    let to_wake: Vec<StoredSwarmMember> = {
                        let mut state = headroom_state()
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        let busy_builders = count_active_launchers(
                            &members,
                            &busy_refs,
                            &active_by_session,
                            &state.in_flight_launchers,
                            now,
                        );
                        let open = target.saturating_sub(running + queued + busy_builders);
                        let last_wave = state.swarm_last_wave.get(&swarm.id).copied().unwrap_or(0);
                        if open == 0
                            || (last_wave > 0
                                && now.saturating_sub(last_wave) < HEADROOM_SWARM_MIN_GAP_MS)
                        {
                            Vec::new()
                        } else {
                            let woken_refs: HashSet<&str> =
                                woken_member_ids.iter().map(String::as_str).collect();
                            let picked: Vec<StoredSwarmMember> = pick_headroom_candidates(
                                &members,
                                &unwakeable,
                                &woken_refs,
                                &active_by_session,
                                &state.member_last_wake,
                                now,
                                open.min(HEADROOM_MAX_PER_SWEEP),
                            )
                            .into_iter()
                            .cloned()
                            .collect();
                            if !picked.is_empty() {
                                state.swarm_last_wave.insert(swarm.id.clone(), now);
                                for m in &picked {
                                    state.member_last_wake.insert(m.id.clone(), now);
                                    state.in_flight_launchers.insert(m.id.clone(), now);
                                    state.member_last_activity.insert(m.id.clone(), now);
                                }
                            }
                            picked
                        }
                    };
                    for member in to_wake {
                        woken_member_ids.insert(member.id.clone());
                        let active_runs = active_by_session
                            .get(member.session_id.as_str())
                            .copied()
                            .unwrap_or(0);
                        let wake_text = format!(
                            "{ORX_MESSAGE_PREFIX}[COMPUTE HEADROOM] {running}/{cap_u} compute slots are running ({queued} queued; target {cap_u} running + 1 queued) and you currently have {active_runs} active run(s).\n\n\
                             Call `swarm_read` and `swarm_who` to inspect the current frontier and active lanes, claim ONE unclaimed high-leverage experiment that advances the goal, launch it, post a concise update with `swarm_post`, and end your turn.\n\
                             If compute is genuinely blocked (quota/infra/disk/OOM), post once with `signal: \"blocker\"` instead of launching."
                        );
                        let display = OrxDisplay {
                            text: format!("Compute headroom wake ({running}/{cap_u} running)"),
                            source: OrxSource {
                                kind: OrxKind::Task,
                                from: Some(swarm.session_id.clone()),
                                status: None,
                                post_ids: Vec::new(),
                            },
                        };
                        if let Err(err) = chat
                            .send_message(
                                &member.session_id,
                                wake_text,
                                TurnOverrides::default(),
                                Vec::new(),
                                Vec::new(),
                                Some(format!("ct_swarm_headroom_{}_{now}", member.id)),
                                Some(display),
                            )
                            .await
                        {
                            eprintln!(
                                "orx swarm: headroom wake failed for @{} ({}): {err}",
                                member.name, member.session_id
                            );
                        }
                    }
                }
            }

            if past_grace && enough_time_left {
                let idle_candidate: Option<StoredSwarmMember> = {
                    let mut state = headroom_state()
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    let last_nudge = state
                        .swarm_last_idle_nudge
                        .get(&swarm.id)
                        .copied()
                        .unwrap_or(0);
                    if last_nudge > 0
                        && now.saturating_sub(last_nudge) < IDLE_PARTICIPATION_SWARM_GAP_MS
                    {
                        None
                    } else {
                        let woken_refs: HashSet<&str> =
                            woken_member_ids.iter().map(String::as_str).collect();
                        let picked = pick_idle_participation_candidate(
                            &members,
                            &unwakeable,
                            &woken_refs,
                            &active_by_session,
                            &state.member_last_activity,
                            swarm.started_at,
                            now,
                        )
                        .cloned();
                        if let Some(m) = &picked {
                            state.swarm_last_idle_nudge.insert(swarm.id.clone(), now);
                            state.member_last_activity.insert(m.id.clone(), now);
                        }
                        picked
                    }
                };
                if let Some(member) = idle_candidate {
                    let queue_line = swarm
                        .config
                        .max_concurrent_runs
                        .map(|cap| format!("{running}/{cap} running, {queued} queued"))
                        .unwrap_or_else(|| format!("{running} running, {queued} queued"));
                    let wake_text = format!(
                        "{ORX_MESSAGE_PREFIX}[SWARM PARTICIPATION] You have been idle with 0 active runs while the swarm continues ({queue_line}).\n\n\
                         Call `swarm_read` and `swarm_who` to catch up on the frontier, then do ONE concrete high-value step without duplicating peers: review an unreviewed finished run, diagnose failure slices/confounds, or prepare & commit the next candidate experiment (launch it if compute has headroom, otherwise queue your ready commit on the board). Update `swarm_status`, post concisely with `swarm_post`, and end your turn."
                    );
                    let display = OrxDisplay {
                        text: format!("Swarm participation wake ({queue_line})"),
                        source: OrxSource {
                            kind: OrxKind::Task,
                            from: Some(swarm.session_id.clone()),
                            status: None,
                            post_ids: Vec::new(),
                        },
                    };
                    if let Err(err) = chat
                        .send_message(
                            &member.session_id,
                            wake_text,
                            TurnOverrides::default(),
                            Vec::new(),
                            Vec::new(),
                            Some(format!("ct_swarm_idle_{}_{now}", member.id)),
                            Some(display),
                        )
                        .await
                    {
                        eprintln!(
                            "orx swarm: idle participation wake failed for @{} ({}): {err}",
                            member.name, member.session_id
                        );
                    }
                }
            }
        }
    }
    let ended_since = now.saturating_sub(ENDED_RUN_CARD_SYNC_WINDOW_MS);
    for swarm in store.list_ended_swarms_since(ended_since)? {
        if !swarm.config.auto_post_runs {
            continue;
        }
        let members = store.list_swarm_members(&swarm.id)?;
        if members.is_empty() {
            continue;
        }
        if let Err(err) = sync_swarm_run_cards(&store, chat, &swarm, &members, true) {
            eprintln!("orx swarm: late run card sync for {}: {err}", swarm.id);
        }
    }
    Ok(())
}

fn sync_swarm_run_cards(
    store: &Store,
    chat: &ChatHost,
    swarm: &StoredSwarm,
    members: &[StoredSwarmMember],
    terminal_only: bool,
) -> Result<()> {
    let member_by_session: HashMap<&str, &StoredSwarmMember> =
        members.iter().map(|m| (m.session_id.as_str(), m)).collect();
    let runs = store.list_runs_by_project(&swarm.project_id)?;
    let experiments: HashMap<String, String> = store
        .list_experiments_by_project(&swarm.project_id)?
        .into_iter()
        .map(|exp| (exp.id, exp.slug))
        .collect();

    let mut posted_any = false;
    let mut posted_terminal = false;
    for run in runs {
        if run.created_at < swarm.started_at {
            continue;
        }
        let Some(owner) = run
            .chat_session_id
            .as_deref()
            .and_then(|sid| member_by_session.get(sid).copied())
        else {
            continue;
        };
        let slug = experiments
            .get(&run.experiment_id)
            .cloned()
            .unwrap_or_else(|| run.experiment_id.clone());

        if !terminal_only
            && !is_terminal_status(&run.status)
            && !store.has_swarm_run_post(&swarm.id, &run.id, "launched")?
        {
            let meta = SwarmPostMeta {
                kind: "run_launched".into(),
                run_id: Some(run.id.clone()),
                experiment_id: Some(run.experiment_id.clone()),
                slug: Some(slug.clone()),
                owner_member_id: Some(owner.id.clone()),
                owner_name: Some(owner.name.clone()),
                status: Some(run.status.clone()),
                ..Default::default()
            };
            let body = format!(
                "[LAUNCH] @{} launched `{slug}` (run `{}`)",
                owner.name, run.id
            );
            let post =
                store.create_swarm_post(&swarm.id, "system", None, None, &body, Some(&meta))?;
            store.record_swarm_run_post(&swarm.id, &run.id, "launched", post.id)?;
            posted_any = true;
        } else if is_terminal_status(&run.status)
            && !store.has_swarm_run_post(&swarm.id, &run.id, "terminal")?
        {
            let reviewer = if !terminal_only && swarm.config.assign_reviewers {
                pick_reviewer(store, &swarm.id, owner)?
            } else {
                None
            };
            let cross_lab = reviewer
                .as_ref()
                .is_some_and(|r| r.harness != owner.harness);
            let summary = summarize_run_result(&run);
            let meta = SwarmPostMeta {
                kind: "run_finished".into(),
                run_id: Some(run.id.clone()),
                experiment_id: Some(run.experiment_id.clone()),
                slug: Some(slug.clone()),
                owner_member_id: Some(owner.id.clone()),
                owner_name: Some(owner.name.clone()),
                reviewer_member_id: reviewer.as_ref().map(|r| r.id.clone()),
                reviewer_name: reviewer.as_ref().map(|r| r.name.clone()),
                cross_lab,
                summary: summary.clone(),
                status: Some(run.status.clone()),
                ..Default::default()
            };
            let mut body = format!(
                "[RESULT] `{slug}` ({status}) by @{owner} · run `{run_id}`",
                status = run.status,
                owner = owner.name,
                run_id = run.id
            );
            if let Some(summary) = summary.as_deref() {
                body.push_str(&format!("\n{summary}"));
            }
            if let Some(rev) = reviewer.as_ref() {
                let review_kind = if cross_lab {
                    "cross-lab review"
                } else {
                    "peer review"
                };
                body.push_str(&format!(
                    "\nAssigned @{} for {review_kind} — inspect with `orx logs {}`.",
                    rev.name, run.id
                ));
                store.record_member_review_assignment(&rev.id)?;
            }
            let post =
                store.create_swarm_post(&swarm.id, "system", None, None, &body, Some(&meta))?;
            store.record_swarm_run_post(&swarm.id, &run.id, "terminal", post.id)?;
            posted_any = true;
            posted_terminal = true;
        }
    }
    if posted_any {
        emit_swarm_updated(chat, swarm);
    }
    if posted_terminal {
        let _ = crate::engine::watch::report::on_swarm_activity(chat, store, &swarm.session_id);
    }
    Ok(())
}

pub fn pick_reviewer(
    store: &Store,
    swarm_id: &str,
    owner: &StoredSwarmMember,
) -> Result<Option<StoredSwarmMember>> {
    let mut candidates: Vec<StoredSwarmMember> = store
        .list_swarm_members(swarm_id)?
        .into_iter()
        .filter(|m| m.id != owner.id)
        .collect();
    if candidates.is_empty() {
        return Ok(None);
    }
    candidates.sort_by(|a, b| {
        let a_diff_lab = a.harness != owner.harness;
        let b_diff_lab = b.harness != owner.harness;
        b_diff_lab
            .cmp(&a_diff_lab)
            .then_with(|| a.review_count.cmp(&b.review_count))
            .then_with(|| {
                a.last_reviewed_at
                    .unwrap_or(0)
                    .cmp(&b.last_reviewed_at.unwrap_or(0))
            })
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(candidates.into_iter().next())
}

fn summarize_run_result(run: &StoredRun) -> Option<String> {
    let md = run.result_markdown.as_deref()?;
    let line = md
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with('#') && !line.starts_with("---"))?;
    let clean: String = line.chars().take(180).collect();
    (!clean.is_empty()).then_some(clean)
}

fn format_post_for_agent(
    post: &StoredSwarmPost,
    members: &HashMap<&str, &StoredSwarmMember>,
) -> String {
    let author = match post.author_kind.as_str() {
        "user" => "operator".to_string(),
        "director" => "[DIRECTOR STEER]".to_string(),
        "system" => "orx".to_string(),
        _ => post
            .author_member_id
            .as_deref()
            .and_then(|id| members.get(id))
            .map(|m| format!("@{}", m.name))
            .unwrap_or_else(|| "member".to_string()),
    };
    let reply = post
        .reply_to_post_id
        .map(|id| format!(" (reply to #{id})"))
        .unwrap_or_default();
    let signal_tag = match post.meta.as_ref().and_then(|m| m.signal.as_deref()) {
        Some("breakthrough" | "frontier") => " [BREAKTHROUGH]",
        Some("blocker") => " [BLOCKER]",
        Some("director") => " [NOTE FOR DIRECTOR]",
        _ => "",
    };
    format!("#{} · {author}{reply}{signal_tag}:\n{}", post.id, post.body)
}

fn require_member(store: &Store, session_id: &str) -> Result<StoredSwarmMember> {
    store
        .get_swarm_member_by_session(session_id)?
        .ok_or_else(|| anyhow!("This chat does not belong to a swarm."))
}

fn require_swarm(store: &Store, swarm_id: &str) -> Result<StoredSwarm> {
    store
        .get_swarm(swarm_id)?
        .ok_or_else(|| anyhow!("Swarm `{swarm_id}` was not found."))
}

pub fn swarm_member_session_ids(members: &[StoredSwarmMember]) -> HashSet<String> {
    members.iter().map(|m| m.session_id.clone()).collect()
}
