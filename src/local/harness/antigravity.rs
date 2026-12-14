use crate::store::StoreExt;
pub use orx_agents::harness::antigravity::*;

use std::path::{Path, PathBuf};

use async_trait::async_trait;

use serde_json::json;

use super::detect::HarnessInfo;

use super::options::{HarnessOptions, PermissionMode, REASONING_DEFAULT_ID};

use super::{
    CompactCtx, CompactOutcome, Harness, ResumeAction, TurnFailure, TurnOutcome, TurnResult,
};

use crate::error::{anyhow, Context, Result};

use crate::local::acp::{host::Event, Definition};

use crate::local::chat::{ResumeCtx, TurnCtx};

use crate::local::harness::api::{PromptAnswer, WirePart, WirePrompt};

use crate::local::opencode::ensure_playbook;

#[async_trait]
impl Harness for Antigravity {
    fn id(&self) -> &str {
        self.spec().id
    }

    fn name(&self) -> &str {
        self.spec().name
    }

    fn supports_chat(&self) -> bool {
        self.spec().caps.chat
    }

    fn supports_steering(&self) -> bool {
        self.spec().caps.steering
    }

    fn supports_resume(&self) -> bool {
        self.spec().caps.resume
    }

    fn supports_compaction(&self) -> bool {
        self.spec().caps.compaction
    }

    fn one_shot_honours_model(&self) -> bool {
        self.spec().caps.one_shot_honours_model
    }

    fn runs_without_tools(&self) -> bool {
        self.spec().caps.runs_without_tools
    }

    fn options(&self) -> HarnessOptions {
        self.spec().options.clone()
    }

    fn skill_shim(&self) -> Option<&'static str> {
        self.spec().skills.shim
    }

    fn session_skills_dir(&self) -> Option<&'static str> {
        self.spec().skills.session_dir
    }

    async fn detect(&self) -> Option<HarnessInfo> {
        self.detect_at(false).await
    }

    async fn detect_snapshot(&self) -> Option<HarnessInfo> {
        self.detect_at(true).await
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
}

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
        let _ = std::fs::remove_file(&log);
    }
    let logged = std::fs::metadata(&log).map_or(0, |metadata| metadata.len());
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
        orx_system::clock::now_ms()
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
