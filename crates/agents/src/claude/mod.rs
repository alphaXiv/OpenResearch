mod account;
mod cards;
mod config;
mod events;
pub mod host;
mod one_shot;
mod state;
mod subagents;
mod turn;
mod usage;

use std::path::{Component, Path, PathBuf};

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
use crate::kit::Turn;
use crate::native_store::{self, NativeStore};
pub(crate) use account::apply_local_identity;
pub use account::{
    auth_barrier_sequence, auth_recovery_note, current_auth_state, detect_profile, login_eligible,
    login_eligible_state, overlay_auth, parse_auth_status, AuthProbe,
};
pub use account::{claude_default_model, read_plan};
use cards::question_answer_input;
pub use cards::{
    question_prompt, should_synthesize_plan, synthesize_resume, SKIPPED_QUESTION_MESSAGE,
};
pub(crate) use config::claude_candidates;
pub(super) use config::CLAUDE_CREDENTIAL_VARS;
pub use config::{
    check_full_access, claude_permission_mode, full_access, uses_permission_bridge,
    write_mcp_config, FullAccess, RootBypassUnconfirmed,
};
pub use config::{find_claude, profile_args, CLAUDE_ENTRYPOINT};
use one_shot::{claude_one_shot, claude_one_shot_reply};
use std::sync::Arc;
use system::error::{anyhow, Result};
use turn::run_turn;

const CLAUDE_EFFORT_LEVELS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

const CLAUDE_ULTRACODE: &str = "ultracode";

pub struct ClaudeCode;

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
        account::detect_at(HarnessInfo::new(self.id(), self.name()), input.snapshot).await
    }

    async fn run_turn(&self, input: TurnInput, sink: &mut dyn TurnSink) -> TurnResult {
        let steering = sink.take_steering();
        let mut ctx = Turn {
            input,
            sink,
            steering,
            harness: (),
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
        turn::compact(input, events).await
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
