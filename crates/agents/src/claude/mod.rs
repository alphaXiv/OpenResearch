mod account;
mod cards;
mod config;
mod events;
pub mod host;
mod one_shot;
mod subagents;
mod turn;
mod usage;

use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;

use super::detect::{HarnessAuthState, HarnessInfo};
use super::options::{HarnessOptions, OptionChoice, PermissionMode, PlanActivation};
use super::Adoption;
use super::{
    CompactOutcome, Harness, OneShot, OneShotReply, ResumeAction, TurnFailure, TurnOutcome,
    TurnResult,
};
use crate::api::{
    Agent, AgentCaps, AgentSpec, BackgroundTasks, CompactInput, DetectInput, EndReason, HeldReply,
    HostEvents, InterruptOutcome, PermissionDecision, PromptAnswer, SessionEvents, SessionRef,
    TurnInput, TurnSink, WirePrompt,
};
pub use crate::claude::host::{host, AuthSnapshot};
use crate::claude::host::{SpawnConfig, SpawnSpec};
use crate::native_store::{self, NativeStore};
use account::{apply_claude_models, populate_account};
pub use account::{claude_default_model, read_plan};
use cards::question_answer_input;
pub use cards::{
    question_prompt, should_synthesize_plan, synthesize_resume, SKIPPED_QUESTION_MESSAGE,
};
pub(crate) use config::{apply_local_identity, claude_candidates};
pub use config::{
    auth_barrier_sequence, auth_recovery_note, current_auth_state, detect_profile, find_claude,
    login_eligible, login_eligible_state, overlay_auth, parse_auth_status, profile_args, AuthProbe,
};
use config::{
    auth_failure_note, claude_spec_probes, find_claude_working, gate_oauth_version,
    next_auth_sequence, MIN_CLAUDE_VERSION,
};
use one_shot::{claude_one_shot, claude_one_shot_reply};
use std::sync::Arc;
use system::error::{anyhow, Result};
use turn::{chat_settings, claude_effort, run_turn, Turn};
pub use turn::{
    check_full_access, claude_permission_mode, full_access, uses_permission_bridge,
    write_mcp_config, FullAccess, RootBypassUnconfirmed,
};

const CLAUDE_EFFORT_LEVELS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

const CLAUDE_ULTRACODE: &str = "ultracode";

pub struct ClaudeCode;

pub const CLAUDE_ENTRYPOINT: &str = "openresearch";

pub(super) const CLAUDE_CREDENTIAL_VARS: [&str; 2] = ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"];

impl ClaudeCode {
    async fn detect_at(&self, snapshot: bool) -> Option<HarnessInfo> {
        let mut info = HarnessInfo::new(self.id(), self.name());
        let mut spec_probes = None;
        if snapshot {
            super::detect::record_selected(
                &mut info,
                true,
                "claude-code",
                find_claude,
                find_claude_working(),
            )
            .await;
        } else {
            let sequence = next_auth_sequence();
            let (selected, probes) = super::detect::select_and_speculate(
                "claude-code",
                claude_candidates(),
                Some(MIN_CLAUDE_VERSION),
                |bin| claude_spec_probes(bin, sequence),
            )
            .await;
            if let Some((bin, probe)) = selected {
                info.record_bin(&bin, probe);
            }
            spec_probes = probes;
        }
        let (spec_auth, ultracode, spec_models) = spec_probes
            .map(|(auth, ultracode, models)| (Some(auth), ultracode, models))
            .unwrap_or((None, false, None));
        if info.installed && !info.install_broken {
            let bin = info.bin_path.as_deref().map(Path::new);
            let probe = match (bin, snapshot) {
                (Some(_), false) => gate_oauth_version(
                    spec_auth.unwrap_or_else(|| AuthProbe::unknown(next_auth_sequence())),
                    info.version.as_deref(),
                ),
                (Some(_), true) => AuthProbe::unknown(0),
                (None, _) => AuthProbe::unknown(0),
            };
            info.auth_state = probe.state;
            info.auth_method = probe.method;
            info.auth_provider = probe.provider.clone();
            info.auth_observation = (!snapshot).then_some(probe.clone());
            info.login_eligible = login_eligible(&probe);
            info.auth_check_failed = probe.failed_check;
            info.needs_config_repair = probe.credential_conflict;
            if info.auth_state == HarnessAuthState::Ready {
                info.authenticated = true;
                if probe.method == Some("oauth") {
                    populate_account(
                        &mut info,
                        &probe,
                        native_store::claude_config_file(),
                        (!cfg!(target_os = "macos")).then(|| {
                            native_store::claude_home(NativeStore::Legacy).join(".credentials.json")
                        }),
                    );
                }
            } else if info.auth_state == HarnessAuthState::Unknown && !probe.token {
                apply_local_identity(&mut info, native_store::claude_config_file(), None);
            }
        }

        info.agent_ready = info.ready();
        if info.agent_ready {
            info.supports_steering = true;
            let home = crate::native_store::claude_home(crate::native_store::NativeStore::Legacy);
            apply_claude_models(&mut info, &home, spec_models.as_ref(), ultracode, snapshot);
        } else if info.install_broken {
            info.agent_note = Some(info.broken_note("Reinstall it"));
        } else if info.installed {
            info.agent_note = Some(auth_failure_note(
                info.auth_state,
                info.auth_method,
                info.auth_provider.as_deref(),
                info.needs_config_repair,
                false,
            ));
        } else {
            info.agent_note =
                Some("Install Claude Code, then sign in with `claude auth login`.".to_string());
        }
        Some(info)
    }
}

const CLAUDE_COMPACT_TIMEOUT: Duration = Duration::from_secs(180);

static SPEC: AgentSpec = AgentSpec {
    id: std::borrow::Cow::Borrowed("claude-code"),
    name: std::borrow::Cow::Borrowed("Claude Code"),
    caps: AgentCaps {
        steering: true,
        resume: true,
        compaction: true,
        one_shot_without_tools: true,
        forks_at_message: true,
        fresh_branches: false,
        requires_model: false,
    },
};

#[async_trait]
impl Agent for ClaudeCode {
    fn spec(&self) -> &AgentSpec {
        &SPEC
    }

    async fn detect(&self, input: &DetectInput) -> Option<HarnessInfo> {
        self.detect_at(input.snapshot).await
    }

    async fn run_turn(&self, input: TurnInput, sink: &mut dyn TurnSink) -> TurnResult {
        let steering = sink.take_steering();
        let mut ctx = Turn {
            input,
            sink,
            steering,
        };
        run_turn(&mut ctx)
            .await
            .map(|()| TurnOutcome::Completed)
            .map_err(|error| TurnFailure::adapter(error, ctx.delivery_state()))
    }

    async fn answer(
        &self,
        session: &SessionRef,
        prompt: &WirePrompt,
        answer: &PromptAnswer,
    ) -> Result<ResumeAction> {
        let events = &session.events;
        if let Some(native_id) = &prompt.native_id {
            if !events.is_busy().await {
                events.resolve_zombie_prompt(&answer.prompt_id);
                return Err(anyhow!("this approval is no longer pending"));
            }
            let note = answer.note.as_deref().filter(|s| !s.trim().is_empty());
            return match (prompt.kind.as_str(), answer.approve) {
                ("permission", true) => {
                    events.settle_permission(
                        native_id,
                        PermissionDecision::Allow {
                            updated_input: prompt.tool_input.clone(),
                        },
                    )?;
                    Ok(ResumeAction::Handled { plan_mode: None })
                }
                ("permission", false) => {
                    let message = match note {
                        Some(note) => format!(
                            "The user denied this action: {note}. Do not retry it; adjust course."
                        ),
                        None => "The user denied this action. Do not retry it; adjust course."
                            .to_string(),
                    };
                    events.settle_permission(native_id, PermissionDecision::Deny { message })?;
                    Ok(ResumeAction::Handled { plan_mode: None })
                }
                ("plan", false) => {
                    let (message, _) = synthesize_resume("plan", answer);
                    events.settle_permission(native_id, PermissionDecision::Deny { message })?;
                    Ok(ResumeAction::Handled { plan_mode: None })
                }
                ("plan", true) => {
                    let (text, mode) = synthesize_resume("plan", answer);
                    check_full_access(mode)?;
                    Ok(ResumeAction::SendMessage {
                        text,
                        mode,
                        plan_mode: None,
                    })
                }
                ("question", _) => {
                    let input = question_answer_input(prompt, answer)?;
                    events.settle_permission(
                        native_id,
                        PermissionDecision::Allow {
                            updated_input: Some(input),
                        },
                    )?;
                    Ok(ResumeAction::Handled { plan_mode: None })
                }
                _ => Err(anyhow!("unsupported prompt kind for a bridge card")),
            };
        }

        if prompt.kind == "permission" && !answer.approve {
            return Ok(ResumeAction::Nothing);
        }
        if prompt.kind == "plan"
            && !answer.approve
            && answer.note.as_deref().is_none_or(|s| s.trim().is_empty())
        {
            return Ok(ResumeAction::Nothing);
        }
        let (text, mode) = synthesize_resume(&prompt.kind, answer);
        check_full_access(match mode {
            Some(mode) => Some(mode),
            None => events.permission_mode()?,
        })?;
        if text.trim().is_empty() {
            return Err(anyhow!("no answer provided"));
        }
        Ok(ResumeAction::SendMessage {
            text,
            mode,
            plan_mode: None,
        })
    }

    async fn interrupt(
        &self,
        session_id: &str,
        _native_session_id: Option<&str>,
        _steers: &[String],
    ) -> InterruptOutcome {
        host().interrupt_session(session_id).await;
        InterruptOutcome::default()
    }

    async fn adopt(&self, adoption: Adoption, events: Arc<dyn SessionEvents>) -> Result<()> {
        host().adopt(adoption, events).await
    }

    async fn compact(
        &self,
        input: CompactInput,
        events: Arc<dyn SessionEvents>,
    ) -> Result<CompactOutcome> {
        let Some(native_id) = input.native_session_id.clone() else {
            return Ok(CompactOutcome::Fallback);
        };
        let lookup_id = native_id.clone();
        let native_session =
            tokio::task::spawn_blocking(move || native_store::claude_session(&lookup_id))
                .await
                .map_err(|error| anyhow!("Claude session lookup failed: {error}"))??
                .ok_or_else(|| {
                    anyhow!("Claude Code's saved conversation is unavailable for compaction")
                })?;
        if input.profile.is_some() && native_session.store == NativeStore::Legacy {
            return Ok(CompactOutcome::Fallback);
        }
        let (skills, (repo, playbook)) = session_files(events.as_ref()).await?;
        let spec = SpawnSpec {
            session_id: input.session_id.clone(),
            repo,
            playbook,
            resume: Some(native_id),
            fork_at: None,
            config: SpawnConfig {
                permission_mode: input.permission_mode,
                effort: claude_effort(input.reasoning_level.as_deref()).map(str::to_string),
                model: input.model.clone(),
                native_store: native_session.store,
                profile: input.profile.clone(),
                alphaxiv_signed_in: ::account::alphaxiv::signed_in(),
                bridge_active: uses_permission_bridge(input.permission_mode)
                    && events.up_port().is_some(),
                bin: find_claude(),
            },
            skills,
            tools: input.tools,
            events,
        };
        host().compact_session(spec, CLAUDE_COMPACT_TIMEOUT).await?;
        Ok(CompactOutcome::Native)
    }

    async fn one_shot(&self, request: OneShot<'_>, tools: bool) -> Result<OneShotReply> {
        let bin = find_claude().ok_or_else(|| anyhow!("{} is not installed", SPEC.name))?;
        if tools {
            let text = claude_one_shot(&bin, request).await?;
            Ok(OneShotReply { text, usage: None })
        } else {
            claude_one_shot_reply(&bin, request).await
        }
    }

    async fn end_session(&self, session_id: &str, why: EndReason) {
        match why {
            EndReason::Deleted => host().forget_session(session_id).await,
            EndReason::Ended | EndReason::Moved => host().kill_session(session_id).await,
        }
    }

    async fn shutdown(&self) {
        host().shutdown().await;
    }

    fn start(&self, events: Arc<dyn HostEvents>) {
        let claude = host().clone();
        claude.start_reaper();
        tokio::spawn(async move {
            let mut delay = std::time::Duration::from_secs(5);
            let mut observed_generation = claude.auth_snapshot().generation;
            loop {
                tokio::time::sleep(delay).await;
                let before = claude.auth_snapshot();
                if before.generation != observed_generation {
                    observed_generation = before.generation;
                    if claude.claim_auth_announcement(before.generation) {
                        events.auth_changed(&SPEC.id, before.state);
                    }
                }
                if events.catalog_filling()
                    || before.runtime_rejected
                    || matches!(
                        before.state,
                        HarnessAuthState::Ready | HarnessAuthState::Unsupported
                    ) && !before.auth_check_failed
                {
                    delay = std::time::Duration::from_secs(5);
                    continue;
                }
                let probe = current_auth_state().await;
                let changed = claude.observe_auth_probe(&probe);
                let after = claude.auth_snapshot();
                if after.generation != observed_generation {
                    observed_generation = after.generation;
                    if claude.claim_auth_announcement(after.generation) {
                        events.auth_changed(&SPEC.id, after.state);
                    }
                } else if changed {
                    events.catalog_changed();
                }
                delay = if after.auth_check_failed {
                    (delay * 2).min(std::time::Duration::from_secs(60))
                } else {
                    std::time::Duration::from_secs(5)
                };
            }
        });
    }

    fn check_mode(&self, mode: PermissionMode) -> Result<()> {
        check_full_access(Some(mode))
    }

    async fn stop_idle(&self, session_id: &str) -> Result<()> {
        host().stop_idle(session_id).await
    }

    async fn held_reply(&self, session_id: &str) -> Option<Arc<dyn HeldReply>> {
        let live = host().live(session_id).await?;
        Some(live)
    }

    async fn background_tasks(&self) -> Vec<BackgroundTasks> {
        host().background_tasks().await
    }

    async fn stop_background(&self, session_id: &str, task_id: &str) -> Result<bool> {
        host().stop_task(session_id, task_id).await
    }

    async fn interrupt_background(&self, session_id: &str) -> bool {
        host().interrupt_background(session_id).await
    }
}

#[async_trait]
impl Harness for ClaudeCode {
    fn id(&self) -> &'static str {
        &SPEC.id
    }

    fn name(&self) -> &'static str {
        &SPEC.name
    }

    fn supports_chat(&self) -> bool {
        true
    }

    fn agent(&self) -> Option<&dyn Agent> {
        Some(self)
    }

    fn supports_compaction(&self) -> bool {
        SPEC.caps.compaction
    }

    fn supports_resume(&self) -> bool {
        SPEC.caps.resume
    }

    fn supports_steering(&self) -> bool {
        SPEC.caps.steering
    }

    async fn run_one_shot(&self, request: OneShot<'_>) -> Result<String> {
        Ok(Agent::one_shot(self, request, true).await?.text)
    }

    fn one_shot_honours_model(&self) -> bool {
        false
    }

    fn runs_without_tools(&self) -> bool {
        SPEC.caps.one_shot_without_tools
    }

    async fn one_shot_without_tools(&self, request: OneShot<'_>) -> Result<OneShotReply> {
        Agent::one_shot(self, request, false).await
    }

    fn options(&self) -> HarnessOptions {
        HarnessOptions::none()
            .with_permission_choices(
                vec![
                    OptionChoice::described("manual", "Manual", "Always ask before making changes"),
                    OptionChoice::described(
                        "acceptEdits",
                        "Accept edits",
                        "Automatically accept all file edits",
                    ),
                    OptionChoice::described("plan", "Plan", "Create a plan before making changes"),
                    OptionChoice::described("auto", "Auto", "Claude handles permission decisions"),
                    OptionChoice::described(
                        "bypassPermissions",
                        "Bypass permissions",
                        "Accepts all permissions",
                    ),
                ],
                "auto",
                PlanActivation::Permission,
            )
            .with_reasoning_levels(&CLAUDE_EFFORT_LEVELS)
    }

    fn config_home(&self) -> Option<PathBuf> {
        Some(native_store::claude_home(NativeStore::Legacy))
    }

    fn native_skill_roots(&self) -> Vec<PathBuf> {
        self.config_home()
            .map(|home| vec![home.join("skills")])
            .unwrap_or_default()
    }

    fn skill_shim(&self) -> Option<&'static str> {
        Some(super::CLAUDE_SKILL)
    }

    fn session_skills_dir(&self) -> Option<&'static str> {
        Some(".claude/skills")
    }

    fn plugin_skills_dirs(&self) -> Vec<(String, PathBuf)> {
        self.config_home()
            .map(|home| installed_plugin_skills_dirs(&home))
            .unwrap_or_default()
    }
}

async fn session_files(events: &dyn SessionEvents) -> Result<(Option<u64>, (PathBuf, PathBuf))> {
    let skills = tokio::task::spawn_blocking(|| crate::hooks::hooks().skills_fingerprint(&SPEC.id))
        .await
        .map_err(|error| anyhow!("playbook task failed: {error}"))?;
    let files = events
        .playbook_file(ClaudeCode.session_skills_dir())
        .await?;
    Ok((skills, files))
}

fn installed_plugin_skills_dirs(config_home: &Path) -> Vec<(String, PathBuf)> {
    let manifest = config_home.join("plugins").join("installed_plugins.json");
    let Ok(text) = std::fs::read_to_string(&manifest) else {
        return Vec::new();
    };
    let Ok(json) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };
    let Some(plugins) = json.get("plugins").and_then(|v| v.as_object()) else {
        return Vec::new();
    };
    let mut out: Vec<(String, PathBuf)> = Vec::new();
    for (key, installs) in plugins {
        let label = key.rsplit_once('@').map_or(key.as_str(), |(name, _)| name);
        let Some(installs) = installs.as_array() else {
            continue;
        };
        for install in installs {
            let Some(path) = install.get("installPath").and_then(|v| v.as_str()) else {
                continue;
            };
            let root = PathBuf::from(path);
            if !root.is_absolute() {
                continue;
            }
            for dir in plugin_skill_roots(&root) {
                if !out.iter().any(|(_, existing)| *existing == dir) {
                    out.push((label.to_string(), dir));
                }
            }
        }
    }
    out.sort();
    out
}

fn plugin_skill_roots(root: &Path) -> Vec<PathBuf> {
    let Ok(real_root) = root.canonicalize() else {
        return Vec::new();
    };
    let manifest = root.join(".claude-plugin/plugin.json");
    let declared = if manifest.exists() {
        let paths = std::fs::read_to_string(&manifest)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .and_then(|manifest| manifest_skill_paths(&manifest));
        let Some(paths) = paths else {
            return Vec::new();
        };
        paths
    } else {
        Vec::new()
    };
    if declared.is_empty() && !root.join("skills").is_dir() && root.join("SKILL.md").is_file() {
        return vec![root.to_path_buf()];
    }
    let mut dirs = Vec::new();
    let skills = root.join("skills");
    if skills.is_dir() {
        dirs.push(skills);
    }
    for dir in declared.into_iter().map(|path| root.join(path)) {
        let inside = dir
            .canonicalize()
            .is_ok_and(|real| real.starts_with(&real_root));
        if inside && dir.is_dir() && !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    dirs
}

fn manifest_skill_paths(manifest: &Value) -> Option<Vec<PathBuf>> {
    let paths = match manifest.get("skills") {
        None => return Some(Vec::new()),
        Some(Value::String(path)) => vec![path.as_str()],
        Some(Value::Array(paths)) => paths.iter().map(Value::as_str).collect::<Option<_>>()?,
        Some(_) => return None,
    };
    paths
        .into_iter()
        .map(|path| {
            let mut normal = PathBuf::new();
            let inside = Path::new(path).components().all(|part| match part {
                Component::CurDir => true,
                Component::Normal(part) => {
                    normal.push(part);
                    true
                }
                Component::ParentDir => normal.pop(),
                _ => false,
            });
            ((path == "." || path.starts_with("./")) && inside).then_some(normal)
        })
        .collect()
}
