//! Google Antigravity harness.
//!
//! Chat: one resident `agy acp` child per chat, driven over the Agent Client
//! Protocol like any ACP agent ([`super::acp`]). Its native session is agy's
//! conversation, so chats begun in print mode resume where they left off. Bypass
//! starts agy with `--dangerously-skip-permissions`; otherwise its permission
//! requests wait on the live connection. Plan mode is agy's own `plan` mode.
//!
//! agy's workspace hooks ([`write_hooks`], handled by `orx antigravity-gate`)
//! stamp shell commands with the invoking model, record each invocation, and
//! hold a turn open while commands it moved to the background still run: agy
//! finishes those in turns of its own that never reach an ACP client.
//!
//! A turn that agy ends on its own error reads the cause from agy's log, since
//! the prompt response reports it as a normal end of turn.
//!
//! The playbook is pointed at on the first turn (the file is already in the
//! worktree via [`ensure_playbook`]); session skills land in `.agents/skills`.
//!
//! Detection: `agy` on PATH or in `~/.local/bin`, `~/.gemini/bin`, or `~/.gemini/antigravity-cli/bin`;
//! `agy models` for catalog and authentication verification.

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{json, Value};

use super::detect::{resolve_symlinks, HarnessAuthState, HarnessInfo, ModelInfo};
use super::options::{
    HarnessOptions, OptionChoice, PermissionMode, PlanActivation, REASONING_DEFAULT_ID,
};
use super::{
    CompactCtx, CompactOutcome, Harness, ResumeAction, TurnFailure, TurnOutcome, TurnResult,
};
use crate::error::{anyhow, Context, Result};
use crate::local::acp::{host::Event, Definition};
use crate::local::chat::{prepare_env, PromptAnswer, ResumeCtx, TurnCtx, WirePart, WirePrompt};
use crate::local::opencode::ensure_playbook;
use crate::local::shell_env::installs;

/// What agy prints as the answer when it gives up on a turn.
const ERROR_MARKER: &str = "Agent execution terminated due to error.";
/// What agy prints into the answer when it retries a model call.
const RETRY_NOTICE: &str = "Model produced invalid output.";
/// How agy's note on a call a `PreToolUse` hook rewrote begins.
const HOOK_NOTICE: &str = "A pre-tool hook changed the arguments of this tool call before it ran.";
/// The Stop hook's own bound; it returns well before this.
const STOP_HOOK_TIMEOUT_SECS: u64 = 3600;

const AGY_REINSTALL: &str =
    "Reinstall Antigravity CLI via curl -fsSL https://antigravity.google/cli/install.sh | bash";
const MODELS_TIMEOUT: Duration = Duration::from_secs(15);
const COMPACT_TIMEOUT: Duration = Duration::from_secs(5 * 60);

pub struct Antigravity;

impl Antigravity {
    /// `snapshot` reports discovery only: `agy`'s auth *is* the model list,
    /// so a child-free pass marks the install pending and leaves readiness to
    /// the background full pass.
    async fn detect_at(&self, snapshot: bool) -> Option<HarnessInfo> {
        let mut info = HarnessInfo::new(self.id(), self.name());
        super::detect::record_selected(
            &mut info,
            snapshot,
            "antigravity",
            find_agy,
            find_agy_working(),
        )
        .await;
        // Nothing else about an installed agy is cheap to verify — `detect_one`
        // marks the snapshot answer pending. A missing install still falls
        // through to pick up its note.
        if snapshot && info.installed {
            return Some(info);
        }
        if info.installed && !info.install_broken {
            if let Some(bin) = info.bin_path.as_deref().map(Path::new) {
                match super::detect::timed_probe("antigravity", "models", agy_model_list(bin)).await
                {
                    Ok(models) => {
                        info.authenticated = true;
                        info.auth_state = HarnessAuthState::Ready;
                        info.auth_method = Some("oauth");
                        info.configured_model = crate::config::home_dir()
                            .and_then(|home| {
                                super::detect::read_json(
                                    home.join(".gemini/antigravity-cli/settings.json"),
                                )
                            })
                            .and_then(|settings| settings["model"].as_str().map(str::to_owned));
                        info = info.with_models(models);
                    }
                    Err(error) => {
                        let message = error.to_string();
                        info.auth_state = if message.to_lowercase().contains("sign in") {
                            HarnessAuthState::NeedsLogin
                        } else {
                            HarnessAuthState::Unknown
                        };
                        info.agent_note = Some(message);
                    }
                }
            }
        }
        info.agent_ready = info.ready();
        if info.agent_ready {
            info.supports_steering = true;
            return Some(info);
        } else if info.install_broken {
            info.agent_note = Some(info.broken_note(AGY_REINSTALL));
        } else if info.installed && info.agent_note.is_none() {
            info.agent_note = Some(
                "Sign in by running `agy` in your terminal, then re-check this agent.".to_string(),
            );
        } else if !info.installed {
            info.agent_note = Some(
                "Install Antigravity CLI with `curl -fsSL https://antigravity.google/cli/install.sh | bash`, then sign in with `agy`."
                    .to_string(),
            );
        }
        Some(info)
    }
}

#[async_trait]
impl Harness for Antigravity {
    fn id(&self) -> &'static str {
        "antigravity"
    }

    fn name(&self) -> &'static str {
        "Google Antigravity"
    }

    fn supports_chat(&self) -> bool {
        true
    }

    fn supports_steering(&self) -> bool {
        true
    }

    fn supports_compaction(&self) -> bool {
        true
    }

    async fn detect(&self) -> Option<HarnessInfo> {
        self.detect_at(false).await
    }

    async fn detect_snapshot(&self) -> Option<HarnessInfo> {
        self.detect_at(true).await
    }

    fn supports_resume(&self) -> bool {
        true
    }

    async fn adopt(
        &self,
        chat: &std::sync::Arc<crate::local::chat::ChatHost>,
        adoption: super::Adoption,
    ) -> Result<()> {
        chat.acp.adopt(adoption).await
    }

    async fn run_turn(&self, ctx: &mut TurnCtx) -> TurnResult {
        let mut prompted = false;
        match run_turn(ctx, &mut prompted).await {
            Ok(()) => Ok(TurnOutcome::Completed),
            Err(error) => {
                ctx.host.acp.stop(&ctx.session_id).await;
                // Once prompt_session starts, it settles sent/unsent steers itself; before that,
                // any queued steer was never sent and can safely return to the queue.
                if !prompted && !crate::keep::handing_off() {
                    ctx.host.release_steers(&ctx.session_id);
                }
                Err(TurnFailure::adapter(error, ctx.delivery_state()))
            }
        }
    }

    async fn compact(&self, ctx: &CompactCtx) -> Result<CompactOutcome> {
        let native_id = ctx
            .native_session_id
            .clone()
            .ok_or_else(|| anyhow!("This Antigravity chat has no saved conversation to compact"))?;
        let result = compact(ctx, &native_id).await;
        if result.is_err() {
            ctx.host.acp.stop(&ctx.session_id).await;
        }
        result.map(|()| CompactOutcome::Native)
    }

    fn options(&self) -> HarnessOptions {
        HarnessOptions::none().with_permission_choices(
            vec![
                OptionChoice::described(
                    "default",
                    "Ask for approval",
                    "Ask before changes; allow read-only planning",
                ),
                OptionChoice::described(
                    "bypass",
                    "Bypass permissions",
                    "Allow commands and skip tool confirmation prompts",
                ),
            ],
            "bypass",
            PlanActivation::Command,
        )
    }

    async fn resume_from_prompt(
        &self,
        ctx: &ResumeCtx,
        prompt: &WirePrompt,
        answer: &PromptAnswer,
    ) -> Result<ResumeAction> {
        if prompt.kind == "permission" {
            let id = prompt
                .native_id
                .as_deref()
                .ok_or_else(|| anyhow!("This approval is no longer pending"))?;
            let selected = match answer.answers.as_slice() {
                [selected] => selected.clone(),
                _ => permission_choice(prompt, answer.approve)
                    .ok_or_else(|| anyhow!("Select an agent permission option"))?,
            };
            ctx.host.acp.answer(&ctx.session_id, id, &selected).await?;
            return Ok(ResumeAction::Handled { plan_mode: None });
        }
        if prompt.kind != "plan" {
            return Ok(ResumeAction::Nothing);
        }
        if !answer.approve && answer.note.as_deref().is_none_or(|s| s.trim().is_empty()) {
            return Ok(ResumeAction::Nothing);
        }
        Ok(ResumeAction::SendMessage {
            text: super::synthesize_resume("plan", answer).0,
            mode: None,
            plan_mode: Some(!answer.approve),
        })
    }

    fn config_home(&self) -> Option<PathBuf> {
        Some(
            crate::config::home_dir()?
                .join(".gemini")
                .join("antigravity-cli"),
        )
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
        Some(super::acp::SESSION_SKILLS_DIR)
    }
}

/// The agent's option for an approve or deny answer that names none, as older
/// clients send.
fn permission_choice(prompt: &WirePrompt, approve: bool) -> Option<String> {
    let kind = if approve { "allow_once" } else { "reject_once" };
    prompt
        .native_choices
        .iter()
        .find(|choice| choice.kind == kind)
        .map(|choice| choice.id.clone())
}

/// Every `agy` install, in preference order: Antigravity's own locations are
/// `~/.gemini/bin`, `~/.gemini/antigravity-cli/bin` and the local data dir.
pub(crate) fn agy_candidates() -> Vec<PathBuf> {
    let gemini = crate::config::home_dir().map(|home| home.join(".gemini"));
    let own = gemini
        .iter()
        .flat_map(|gemini| {
            [
                gemini.join("bin"),
                gemini.join("antigravity-cli").join("bin"),
            ]
        })
        .chain(crate::config::data_local_dir().map(|dir| dir.join("agy").join("bin")))
        .collect::<Vec<_>>();
    installs("agy", own)
        .into_iter()
        .map(resolve_symlinks)
        .collect()
}

/// The executable detection selected, else the first candidate — sync callers
/// cannot probe, and must not spawn a launcher detection already skipped.
pub(crate) fn find_agy() -> Option<PathBuf> {
    super::detect::selected_bin("antigravity", agy_candidates())
}

/// The first candidate that actually runs, with its version probe.
pub(super) async fn find_agy_working() -> Option<(PathBuf, super::detect::BinProbe)> {
    super::detect::select_working("antigravity", agy_candidates(), None).await
}

async fn agy_model_list(bin: &Path) -> Result<Vec<ModelInfo>> {
    let mut cmd = crate::process::tokio_command(bin);
    cmd.arg("models")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    prepare_env(&mut cmd);
    cmd.env("NO_COLOR", "1");
    let out = super::detect::detect_spawn_output_timed(cmd, MODELS_TIMEOUT)
        .await
        .ok_or_else(|| {
            anyhow!("Antigravity model discovery timed out. Re-check when connected.")
        })??;
    if !out.status.success() {
        let error = String::from_utf8_lossy(&out.stderr);
        return Err(anyhow!(
            "Antigravity model discovery failed: {}",
            error.trim()
        ));
    }
    let models = parse_agy_model_list(&String::from_utf8_lossy(&out.stdout));
    if models.is_empty() {
        return Err(anyhow!(
            "Antigravity returned no available models. Re-check your account."
        ));
    }
    Ok(models)
}

/// Parse the whitespace-separated model catalog, ignoring
/// informational banner lines such as `Fetching available models...`.
fn parse_agy_model_list(text: &str) -> Vec<ModelInfo> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.starts_with("Fetching")
                || line.starts_with("Available")
                || line.starts_with("Listing")
            {
                return None;
            }
            let (id, label) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
            let label = label.trim();
            if id.is_empty()
                || id == REASONING_DEFAULT_ID
                || !id.chars().all(|c| {
                    c.is_ascii_alphanumeric()
                        || matches!(c, '-' | '_' | '.' | '[' | ']' | '=' | ',')
                })
            {
                return None;
            }
            Some(ModelInfo::new(id).with_label((!label.is_empty()).then_some(label), None))
        })
        .collect()
}

/// agy's log for the chat's resident process.
pub(crate) fn log_path(session_id: &str) -> PathBuf {
    crate::store::data_dir().join(format!("agent-antigravity-{session_id}.log"))
}

/// Where agy's `Stop` hook leaves the error a turn ended on, which the prompt
/// response itself never carries.
pub(crate) fn stop_error_path(session_id: &str) -> PathBuf {
    crate::store::data_dir().join(format!("agent-antigravity-{session_id}.error.json"))
}

/// Present while the chat's agy asks before running tools, which its subagents cannot do over ACP.
pub(crate) fn approvals_path(session_id: &str) -> PathBuf {
    crate::store::data_dir().join(format!("agent-antigravity-{session_id}.approvals"))
}

/// The error the `Stop` hook saved for this conversation's turn.
fn read_stop_error(session_id: &str, conversation: &str) -> Option<String> {
    let path = stop_error_path(session_id);
    let saved: Value = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
    (saved["conversationId"] == conversation)
        .then(|| saved["error"].as_str().map(str::to_owned))
        .flatten()
}

/// The resident `agy acp` launch for a chat. A change restarts the process with
/// its conversation resumed.
fn launch(bin: &Path, session_id: &str, skip_permissions: bool) -> Definition {
    let mut arguments = vec![
        "acp".to_string(),
        "--log-file".to_string(),
        log_path(session_id).to_string_lossy().into_owned(),
    ];
    if skip_permissions {
        arguments.push("--dangerously-skip-permissions".into());
    }
    Definition {
        id: "antigravity".into(),
        name: Antigravity.name().into(),
        executable: bin.to_string_lossy().into_owned(),
        arguments,
        unknown: Default::default(),
    }
}

/// The chat's resident agy launch and its worktree, with the playbook, skills and
/// agy's hooks in place. Turns and compaction share it: a launch that differs
/// restarts agy, and with it the work agy runs in the background.
async fn prepare(
    project: &crate::local::model::LocalProject,
    session_id: &str,
    permission_mode: Option<PermissionMode>,
    plan_mode: bool,
) -> Result<(Definition, PathBuf)> {
    let bin = find_agy().ok_or_else(|| {
        anyhow!("agy not found on PATH — install Antigravity CLI and sign in first")
    })?;
    let skip_permissions =
        permission_mode.unwrap_or(PermissionMode::Bypass) == PermissionMode::Bypass && !plan_mode;
    // Side chats can share the worktree, so its hook file cannot hold a chat's mode.
    let approvals = approvals_path(session_id);
    let recorded = if skip_permissions {
        match std::fs::remove_file(&approvals) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    } else {
        std::fs::write(&approvals, "")
    };
    recorded.with_context(|| {
        format!(
            "could not record this chat's approval mode at {}",
            approvals.display()
        )
    })?;
    let definition = launch(&bin, session_id, skip_permissions);
    let project = project.clone();
    let session_id = session_id.to_owned();
    let (repo, _playbook) = tokio::task::spawn_blocking(move || {
        ensure_playbook(&project, &session_id, Some(super::acp::SESSION_SKILLS_DIR))
    })
    .await
    .map_err(|e| anyhow!("playbook task failed: {e}"))??;
    write_hooks(&repo)?;
    Ok((definition, repo))
}

async fn run_turn(ctx: &mut TurnCtx, prompted: &mut bool) -> Result<()> {
    let log = log_path(&ctx.session_id);
    if ctx.host.acp.connected(&ctx.session_id).await.is_err() {
        // No process writes it: each one starts its own.
        let _ = std::fs::remove_file(&log);
    }
    let logged = std::fs::metadata(&log).map_or(0, |metadata| metadata.len());
    // Offline, agy blames a consequence (an empty catalog has no such model).
    turn(ctx, &log, logged, prompted).await.map_err(|error| {
        match logged_network_failure(&log, logged) {
            Some(cause) => anyhow!("{error}. Antigravity logged: {cause}"),
            None => error,
        }
    })
}

async fn turn(ctx: &mut TurnCtx, log: &Path, logged: u64, prompted: &mut bool) -> Result<()> {
    let resuming = ctx.resume.is_some();
    let session = if resuming {
        super::acp::resumed_session(ctx).await?
    } else {
        let (definition, repo) = prepare(
            &ctx.project,
            &ctx.session_id,
            ctx.permission_mode,
            ctx.plan_mode,
        )
        .await?;
        super::acp::open_session(ctx, &definition, &repo, false).await?
    };
    let native_id = session.native_id.clone();
    if let Some(model) = ctx
        .model
        .as_deref()
        .filter(|model| !resuming && !model.is_empty() && *model != REASONING_DEFAULT_ID)
    {
        session
            .client
            .request(
                "session/set_model",
                json!({"sessionId": native_id, "modelId": model}),
            )
            .await
            .map_err(|error| anyhow!("Antigravity could not select model {model}: {error}"))?;
    }
    if !resuming {
        session
        .client
        .request(
            "session/set_mode",
            json!({"sessionId": native_id, "modeId": if ctx.plan_mode { "plan" } else { "default" }}),
        )
        .await?;
        let _ = std::fs::remove_file(stop_error_path(&ctx.session_id));
    }
    let started = if resuming {
        ctx.assistant.created_at
    } else {
        crate::store::now_ms()
    };
    *prompted = true;
    let results = super::acp::prompt_session(ctx, &session).await?;
    let mut model = None;
    for (index, result) in results.iter().enumerate() {
        if let Some(usage) = turn_usage(result) {
            let model = model.get_or_insert_with(|| turn_model(&ctx.session_id, started));
            let sample = if index == 0 {
                format!("antigravity-acp-{}", ctx.attempt_count_for_usage())
            } else {
                format!(
                    "antigravity-acp-{}-steer-{index}",
                    ctx.attempt_count_for_usage()
                )
            };
            ctx.record_native_usage(&sample, model.as_deref(), None, usage, None);
        }
    }
    if take_notices(ctx) {
        let cause = read_stop_error(&ctx.session_id, &native_id)
            .or_else(|| logged_network_failure(log, logged));
        let message = match cause {
            Some(cause) => format!("Antigravity stopped with an error: {cause}"),
            None => format!("Antigravity stopped with an error; see {}", log.display()),
        };
        ctx.mark_terminal_failure("antigravity_terminal", message);
        return Ok(());
    }
    if ctx.plan_mode {
        if let Some(card) = plan_card(&ctx.assistant.parts, &ctx.assistant.id) {
            ctx.upsert_part(card);
        }
    }
    Ok(())
}

/// Removes the lines agy prints as notices from the answer; true when its give-up line ended the turn.
fn take_notices(ctx: &mut TurnCtx) -> bool {
    let last_text = ctx
        .assistant
        .parts
        .iter()
        .rposition(|part| part.kind == "text");
    let is_notice = |line: &str, notice: &str| {
        let line = line.trim();
        line.strip_prefix('⚠').map_or(line, str::trim_start) == notice
    };

    let mut gave_up = false;
    let mut edits = Vec::new();
    for (index, part) in ctx.assistant.parts.iter().enumerate() {
        let Some(text) = part.text.as_deref().filter(|_| part.kind == "text") else {
            continue;
        };
        let kept = text
            .lines()
            .filter(|line| {
                ![ERROR_MARKER, RETRY_NOTICE]
                    .iter()
                    .any(|notice| is_notice(line, notice))
            })
            .collect::<Vec<_>>()
            .join("\n");
        if kept.trim() != text.trim() {
            gave_up |=
                Some(index) == last_text && text.lines().any(|line| is_notice(line, ERROR_MARKER));
            edits.push((part.id.clone(), kept.trim().to_string()));
        }
    }
    for (id, kept) in edits {
        if kept.is_empty() {
            ctx.assistant.parts.retain(|part| part.id != id);
        } else {
            ctx.upsert_part(WirePart::text(&id, kept));
        }
    }
    gave_up
}

/// A tool result without the note agy puts first once a `PreToolUse` hook rewrote the call's
/// arguments, as the invocation stamp does to every command.
pub(crate) fn without_hook_notice(output: &str) -> String {
    let mut kept = String::with_capacity(output.len());
    let mut after_notice = false;
    for line in output.split_inclusive('\n') {
        let notice = line.trim_start().starts_with(HOOK_NOTICE);
        let dropped = notice || (after_notice && line.trim().is_empty());
        if !dropped {
            kept.push_str(line);
        }
        after_notice = notice;
    }
    kept
}

/// The first network failure agy logged after `offset`. agy fails before its
/// hooks run when it cannot reach Google, and first reports that as a missing
/// sign-in or an unknown model; its other errors include startup noise.
fn logged_network_failure(log: &Path, offset: u64) -> Option<String> {
    use std::io::{Read as _, Seek as _};
    let mut file = std::fs::File::open(log).ok()?;
    // A restarted agy writes the log afresh.
    let offset = if file.metadata().ok()?.len() < offset {
        0
    } else {
        offset
    };
    file.seek(std::io::SeekFrom::Start(offset)).ok()?;
    let mut bytes = Vec::new();
    file.take(4 * 1024 * 1024).read_to_end(&mut bytes).ok()?;
    String::from_utf8_lossy(&bytes)
        .lines()
        .filter_map(logged_error)
        .find(|message| {
            NETWORK_FAILURES
                .iter()
                .any(|failure| message.contains(failure))
        })
        .map(|message| {
            let mut message = message.trim().to_string();
            if message.len() > 600 {
                let end = (0..=600)
                    .rev()
                    .find(|end| message.is_char_boundary(*end))
                    .unwrap_or(0);
                message.truncate(end);
                message.push('…');
            }
            message
        })
}

/// Go's wording for a connection that never reached Google.
const NETWORK_FAILURES: &[&str] = &[
    "dial tcp",
    "connection refused",
    "no such host",
    "network is unreachable",
    "i/o timeout",
    "TLS handshake timeout",
];

/// The message of a glog error line (`E1109 14:48:42.864 314 file.go:273] message`).
fn logged_error(line: &str) -> Option<&str> {
    let rest = line.strip_prefix('E').or_else(|| line.strip_prefix('F'))?;
    if !rest.get(..4)?.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let (_, message) = rest.split_once("] ")?;
    (!message.trim().is_empty()).then_some(message)
}

/// The native model that ran the turn, from what agy's `PostInvocation` hook
/// recorded for the chat while it ran (the hook finishes before agy answers the
/// prompt). Several models leave the turn's single total unattributed.
fn turn_model(session_id: &str, started: i64) -> Option<String> {
    let models = crate::store::Store::open()
        .and_then(|store| store.chat_invocation_models("antigravity", session_id, started))
        .inspect_err(|error| {
            eprintln!("orx up: could not read Antigravity's invocation models: {error}")
        })
        .ok()?;
    match models.as_slice() {
        [model] => {
            Some(crate::local::model_routes::without_variant("antigravity", model).to_string())
        }
        _ => None,
    }
}

/// The turn's counters from the prompt response; agy reports each prompt alone.
fn turn_usage(result: &Value) -> Option<crate::store::TokenUsage> {
    let usage = &result["usage"];
    let cache_read = usage["cachedReadTokens"].as_u64();
    let cache_write = usage["cachedWriteTokens"].as_u64();
    let tokens = crate::store::TokenUsage {
        input_tokens: Some(
            usage["inputTokens"]
                .as_u64()?
                .checked_add(cache_read.unwrap_or(0))?
                .checked_add(cache_write.unwrap_or(0))?,
        ),
        output_tokens: Some(usage["outputTokens"].as_u64()?),
        cache_read_tokens: cache_read,
        cache_write_tokens: cache_write,
        reasoning_tokens: usage["thoughtTokens"].as_u64(),
    };
    (tokens.total()? == usage["totalTokens"].as_u64()? && tokens.validate().is_ok())
        .then_some(tokens)
}

/// agy's `/compact`, sent to the chat's resident process, which holds the
/// conversation.
async fn compact(ctx: &CompactCtx, native_id: &str) -> Result<()> {
    let (definition, repo) = prepare(
        &ctx.project,
        &ctx.session_id,
        ctx.permission_mode,
        ctx.plan_mode,
    )
    .await?;
    let host = ctx.host.acp.clone();
    let mut client = host.get(&ctx.session_id, &definition, &repo).await?;
    if client.native_id().is_some_and(|id| id != native_id) {
        host.stop(&ctx.session_id).await;
        client = host.get(&ctx.session_id, &definition, &repo).await?;
    }
    if client.native_id().is_none() {
        client
            .restore(
                native_id,
                &repo,
                super::acp::orx_mcp_servers(&ctx.session_id, ctx.host.up_port())?,
            )
            .await
            .map_err(|error| {
                anyhow!("Antigravity could not reopen this conversation to compact it: {error}")
            })?;
    }
    struct Idle<'a>(&'a crate::local::acp::host::Client);
    impl Drop for Idle<'_> {
        fn drop(&mut self) {
            self.0.end_turn();
        }
    }
    let log = log_path(&ctx.session_id);
    let logged = std::fs::metadata(&log).map_or(0, |metadata| metadata.len());
    let _ = std::fs::remove_file(stop_error_path(&ctx.session_id));
    let mut events = client.begin_turn();
    let _idle = Idle(&client);
    let result = tokio::time::timeout(
        COMPACT_TIMEOUT,
        client.request(
            "session/prompt",
            json!({"sessionId": native_id, "prompt": [{"type": "text", "text": "/compact"}]}),
        ),
    )
    .await
    .map_err(|_| {
        anyhow!(
            "Antigravity did not finish compacting within {}s",
            COMPACT_TIMEOUT.as_secs()
        )
    })??;
    let mut answer = String::new();
    while let Ok(event) = events.try_recv() {
        if let Event::Update(update) = event {
            if update["sessionUpdate"] == "agent_message_chunk" {
                answer.push_str(update["content"]["text"].as_str().unwrap_or_default());
            }
        }
    }
    compaction_outcome(&result, &answer, || {
        read_stop_error(&ctx.session_id, native_id)
            .or_else(|| logged_network_failure(&log, logged))
            .unwrap_or_else(|| format!("see {}", log.display()))
    })
}

fn compaction_outcome(result: &Value, answer: &str, cause: impl FnOnce() -> String) -> Result<()> {
    match result["stopReason"].as_str() {
        Some("end_turn") if !answer.contains(ERROR_MARKER) => Ok(()),
        Some("end_turn") => Err(anyhow!(
            "Antigravity could not compact this conversation: {}",
            cause()
        )),
        Some(reason) => Err(anyhow!("Antigravity stopped compacting: {reason}")),
        None => Err(anyhow!(
            "Antigravity answered the compaction without a stop reason"
        )),
    }
}

/// agy's workspace hooks for this chat, merged into the worktree's untracked
/// `.agents/hooks.json` (a tracked one is the project's and stays untouched).
fn write_hooks(repo: &Path) -> Result<()> {
    std::fs::create_dir_all(repo)?;
    let tracked = crate::local::git::git_command()
        .args(["ls-files", "--error-unmatch", ".agents/hooks.json"])
        .current_dir(repo)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if tracked.success() {
        return Err(anyhow!("This project tracks .agents/hooks.json. Antigravity needs OpenResearch's hooks in an untracked hook file and will not modify the tracked file."));
    }
    let path = repo.join(".agents/hooks.json");
    let mut hooks = match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str::<Value>(&text)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => json!({}),
        Err(error) => return Err(error.into()),
    };
    let object = hooks
        .as_object_mut()
        .ok_or_else(|| anyhow!("Antigravity hooks must be an object"))?;
    let exe = crate::paths::spawnable_exe()?;
    #[cfg(not(windows))]
    let command = format!(
        "{} antigravity-gate",
        crate::jobs::ssh::sh_quote(&exe.to_string_lossy())
    );
    #[cfg(windows)]
    let command = {
        anyhow::ensure!(
            exe.file_name()
                .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case("orx.exe")),
            "Antigravity's OpenResearch hooks require the executable name orx.exe"
        );
        // prepare_env puts this executable's directory first on PATH.
        "orx antigravity-gate".to_string()
    };
    // Print-mode chats relayed approvals through this hook; ACP holds them on the connection.
    object.remove("openresearch-approval");
    object.insert(
        "openresearch-invocation".into(),
        json!({
            // The stamp is a POSIX shell export.
            "enabled": !cfg!(windows),
            "PreToolUse": [{"matcher": "run_command", "hooks": [{"type": "command", "command": command, "timeout": 60}]}]
        }),
    );
    // agy asks about a subagent's tools only in its own terminal, never over ACP.
    object.insert(
        "openresearch-subagents".into(),
        json!({
            "enabled": true,
            "PreToolUse": [{"matcher": "invoke_subagent", "hooks": [{"type": "command", "command": command, "timeout": 60}]}]
        }),
    );
    object.insert(
        "openresearch-accounting".into(),
        json!({"enabled": true, "PostInvocation": [{"type": "command", "command": command}]}),
    );
    object.insert(
        "openresearch-background".into(),
        json!({
            "enabled": true,
            "Stop": [{"type": "command", "command": command, "timeout": STOP_HOOK_TIMEOUT_SECS}]
        }),
    );
    std::fs::create_dir_all(path.parent().unwrap())?;
    std::fs::write(path, serde_json::to_vec_pretty(&hooks)?)?;
    Ok(())
}

/// agy's tool call as the tool other agents name: its own tools as Claude Code's, and the tools of
/// orx's MCP servers, which agy calls `mcp_<server>_<tool>`, in Claude Code's `mcp__<server>__<tool>`.
pub(crate) fn normalize_tool<'a>(
    name: &'a str,
    params: Option<&Value>,
) -> (Cow<'a, str>, Option<Value>) {
    for server in ["orx", "alphaxiv"] {
        if let Some(tool) = name
            .strip_prefix("mcp_")
            .and_then(|name| name.strip_prefix(server))
            .and_then(|name| name.strip_prefix('_'))
        {
            return (format!("mcp__{server}__{tool}").into(), params.cloned());
        }
    }
    let (tool, aliases): (&str, &[(&str, &str)]) = match name {
        "invoke_subagent" => ("task", &[("Role", "description")]),
        "run_command" => ("Bash", &[("CommandLine", "command"), ("Cwd", "cwd")]),
        "view_file" => ("Read", &[("AbsolutePath", "file_path")]),
        "read_file" => ("Read", &[("Path", "file_path")]),
        "write_file" => ("Write", &[("Path", "file_path"), ("Content", "content")]),
        "edit_file" => (
            "Edit",
            &[
                ("Path", "file_path"),
                ("Target", "old_string"),
                ("Replacement", "new_string"),
            ],
        ),
        "write_to_file" => (
            "Write",
            &[("TargetFile", "file_path"), ("CodeContent", "content")],
        ),
        "replace_file_content" | "multi_replace_file_content" => {
            ("Edit", &[("TargetFile", "file_path")])
        }
        "list_dir" => ("Glob", &[("DirectoryPath", "path")]),
        "grep_search" | "code_search" => ("Grep", &[("Query", "pattern"), ("SearchPath", "path")]),
        "find_by_name" => (
            "Glob",
            &[("Pattern", "pattern"), ("SearchDirectory", "path")],
        ),
        "read_url_content" => ("WebFetch", &[("Url", "url")]),
        "search_web" => ("WebSearch", &[]),
        _ => (name, &[]),
    };
    let mut input = params.cloned();
    if let Some(object) = input.as_mut().and_then(Value::as_object_mut) {
        for &(native, normalized) in aliases {
            if let Some(value) = object.get(native).cloned() {
                object.insert(normalized.into(), value);
            }
        }
    }
    (tool.into(), input)
}

pub(crate) fn invocation_sample_id(conversation: &str, step: i64) -> String {
    format!("antigravity:{conversation}:step:{step}")
}

/// The plan card for a plan-mode turn: agy's plan artifact (the file it asks
/// feedback on), else the turn's last text.
fn plan_card(parts: &[WirePart], assistant_id: &str) -> Option<WirePart> {
    let artifact = parts.iter().rev().find_map(|part| {
        let input = part.state.as_ref()?.input.as_ref()?;
        (input.pointer("/ArtifactMetadata/RequestFeedback") == Some(&Value::Bool(true)))
            .then(|| input["Content"].as_str())
            .flatten()
            .filter(|plan| !plan.trim().is_empty())
    });
    let plan = match artifact {
        Some(plan) => plan,
        None => {
            let last_text = parts.iter().rev().find_map(|part| {
                (part.kind == "text")
                    .then_some(part.text.as_deref())
                    .flatten()
                    .filter(|text| !text.trim().is_empty())
            })?;
            if !super::should_synthesize_plan(true, false, false, last_text) {
                return None;
            }
            last_text
        }
    };
    Some(WirePart::prompt(
        format!("plan-synth-{assistant_id}"),
        WirePrompt {
            kind: "plan".into(),
            plan: Some(plan.to_string()),
            synthesized: true,
            ..Default::default()
        },
    ))
}
